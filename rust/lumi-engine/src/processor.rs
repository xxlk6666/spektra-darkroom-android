use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use image::ImageEncoder;
use rayon::prelude::*;
use spektrafilm_core::pipeline::Pipeline;
use spektrafilm_core::profile;
use spektrafilm_gpu::ComputeBackend;
use spektrafilm_math::image::ImageBuf;
use spektrafilm_math::precision::{from_f32, to_f32};

use crate::burst_merge::{BurstSession, merge_burst_superres_rgb, save_merged_f16_rgb};
use crate::icc_p3::{convert_linear_rec2020_to_encoded_display_p3, display_p3_icc_profile};
use crate::raw_pipeline::{
    RawCaptureMeta, develop_camera2_raw, develop_camera_rgb_to_prophoto, downscale_if_needed,
    load_file_to_linear_prophoto, srgb_to_linear_f32,
};
use crate::recipe::{
    LumiRecipe, apply_optical_hdr_dodge_burn, apply_pre_film_adjustments, to_runtime_params,
};

#[derive(Clone, PartialEq, Eq)]
struct PipelineKey {
    film_stock: String,
    paper_stock: String,
    scan_negative: bool,
    y_shift_q: i32,
    m_shift_q: i32,
    lut_mode: bool,
    display_p3: bool,
}

struct CachedPipeline {
    key: PipelineKey,
    pipeline: Pipeline,
}

struct CachedLinear {
    cache_key: String,
    image: ImageBuf,
    used_native_wb_lock: bool,
}

struct EngineContext {
    data_dir: PathBuf,
    backend: Box<dyn ComputeBackend>,
    backend_info: String,
    pipeline_cache: Mutex<Option<CachedPipeline>>,
    lut_pipeline_cache: Mutex<Option<CachedPipeline>>,
    linear_cache: Mutex<Option<CachedLinear>>,
}

static ENGINE: OnceLock<Mutex<Option<EngineContext>>> = OnceLock::new();
static BURST: OnceLock<Mutex<Option<BurstSession>>> = OnceLock::new();

fn engine_slot() -> &'static Mutex<Option<EngineContext>> {
    ENGINE.get_or_init(|| Mutex::new(None))
}

fn burst_slot() -> &'static Mutex<Option<BurstSession>> {
    BURST.get_or_init(|| Mutex::new(None))
}

pub fn burst_begin(
    width: u32,
    height: u32,
    cfa_pattern: u32,
    white_level: f32,
) -> Result<(), String> {
    let mut guard = burst_slot().lock().map_err(|_| "burst lock poisoned")?;
    *guard = Some(BurstSession::new(
        width as usize,
        height as usize,
        cfa_pattern,
        white_level,
    ));
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn burst_add_frame(
    raw_bytes: &[u8],
    row_stride: u32,
    exposure_ns: i64,
    iso: i32,
    post_raw_boost: f32,
    black_level: [f32; 4],
    noise_s: f32,
    noise_o: f32,
    is_bracket: bool,
) -> Result<usize, String> {
    let mut guard = burst_slot().lock().map_err(|_| "burst lock poisoned")?;
    let session = guard.as_mut().ok_or("burst session not started")?;
    session.push_raw_bytes(
        raw_bytes,
        row_stride as usize,
        exposure_ns,
        iso,
        post_raw_boost,
        black_level,
        noise_s,
        noise_o,
        is_bracket,
    )
}

pub fn burst_abort() {
    if let Ok(mut guard) = burst_slot().lock() {
        *guard = None;
    }
}

/// Merge all streamed frames via **Wronski (SIGGRAPH 2019) Multi-Frame Super-Resolution Demosaicing
/// + 2x Super Res Zoom + Multi-Bracket Linear HDR**, archive as **`LUMIF16R`** half-float Camera-RGB,
/// and develop through `spektrafilm-rs` in ProPhoto RGB -> Display P3!
#[allow(clippy::too_many_arguments)]
pub fn burst_finish_and_develop(
    meta: &RawCaptureMeta,
    recipe: &LumiRecipe,
    out_lraw_path: &Path,
    out_jpeg_path: &Path,
    out_thumb_path: &Path,
    out_neg_thumb_path: &Path,
) -> Result<(u32, u32, usize, usize), String> {
    let session = {
        let mut guard = burst_slot().lock().map_err(|_| "burst lock poisoned")?;
        guard.take().ok_or("no active burst session")?
    };

    let merged = merge_burst_superres_rgb(&session, Some(meta), meta.digital_zoom)?;
    let n_normal = merged.merged_normal_count;
    let n_bracket = merged.merged_bracket_count;
    let is_hdr = n_bracket > 0 || n_normal >= 3;

    // Archive full-color linear HDR Camera-RGB (`LUMIF16R`): permanently preserves Wronski
    // Multi-Frame Super-Res Foveon RGB + 2x Super Res Zoom + 6.0x HDR + non-destructive Kelvin WB!
    save_merged_f16_rgb(out_lraw_path, &merged.camera_rgb)?;

    let mut eff_meta = meta.clone();
    eff_meta.width = merged.width as u32;
    eff_meta.height = merged.height as u32;
    eff_meta.merged_frames = n_normal as u32;
    eff_meta.hdr_headroom = merged.max_hdr_scale.max(if n_bracket > 0 { 4.0 } else { 1.0 });
    eff_meta.super_res_scale = merged.super_res_scale;

    // Persist enriched burst metadata alongside `.lraw` for Darkroom re-develop!
    if let Some(dir) = out_lraw_path.parent() {
        let sidecar = dir.join("capture.meta.json");
        if let Ok(json_str) = serde_json::to_string(&eff_meta) {
            let _ = std::fs::write(&sidecar, json_str);
        }
    }

    let has_cm = eff_meta.color_matrix1.len() >= 9;
    let linear_full = develop_camera_rgb_to_prophoto(
        merged.camera_rgb,
        &eff_meta,
        &recipe.wb_mode,
        is_hdr,
        false,
    )?;

    let (w, h) = develop_linear_and_save_bundle(
        linear_full,
        recipe,
        has_cm,
        out_jpeg_path,
        out_thumb_path,
        out_neg_thumb_path,
    )?;
    Ok((w, h, n_normal, n_bracket))
}

/// Initialize the spectral film engine with the extracted `spektrafilm` data directory.
pub fn init_engine(data_dir: &Path) -> Result<String, String> {
    if !data_dir.join("profiles").exists() {
        return Err(format!(
            "spektrafilm profiles directory missing at {}",
            data_dir.display()
        ));
    }

    let (backend, backend_info): (Box<dyn ComputeBackend>, String) =
        match std::panic::catch_unwind(spektrafilm_gpu::select_backend) {
            Ok(b) => {
                let info = format!(
                    "{} ({})",
                    b.name(),
                    if b.is_gpu() {
                        "GPU 加速 · SuperRes + Display P3"
                    } else {
                        "CPU 多核 · SuperRes + Display P3"
                    }
                );
                (b, info)
            }
            Err(_) => (
                Box::new(spektrafilm_gpu::cpu_backend::CpuBackend),
                "cpu (安全降级模式)".to_string(),
            ),
        };

    let ctx = EngineContext {
        data_dir: data_dir.to_path_buf(),
        backend,
        backend_info: backend_info.clone(),
        pipeline_cache: Mutex::new(None),
        lut_pipeline_cache: Mutex::new(None),
        linear_cache: Mutex::new(None),
    };

    let mut guard = engine_slot().lock().map_err(|_| "engine lock poisoned")?;
    *guard = Some(ctx);
    Ok(backend_info)
}

pub fn get_backend_info() -> String {
    let Ok(guard) = engine_slot().lock() else {
        return "未初始化".to_string();
    };
    match guard.as_ref() {
        Some(ctx) => ctx.backend_info.clone(),
        None => "未初始化".to_string(),
    }
}

fn build_or_get_pipeline(
    ctx: &EngineContext,
    recipe: &LumiRecipe,
    is_lut_mode: bool,
) -> Result<Pipeline, String> {
    let cache_mutex = if is_lut_mode {
        &ctx.lut_pipeline_cache
    } else {
        &ctx.pipeline_cache
    };

    if let Ok(guard) = cache_mutex.lock() {
        if let Some(cached) = guard.as_ref() {
            let is_pos = cached.pipeline.film.is_positive();
            let params = to_runtime_params(recipe, is_pos, is_lut_mode);
            let key = PipelineKey {
                film_stock: recipe.film_stock.clone(),
                paper_stock: recipe.paper_stock.clone(),
                scan_negative: recipe.scan_negative || is_pos,
                y_shift_q: (params.enlarger.y_filter_shift * 10.0).round() as i32,
                m_shift_q: (params.enlarger.m_filter_shift * 10.0).round() as i32,
                lut_mode: is_lut_mode,
                display_p3: !is_lut_mode && recipe.display_p3,
            };
            if cached.key == key {
                return Ok(cached.pipeline.clone().with_params(params));
            }
        }
    }

    let film = profile::load_profile_by_name(&ctx.data_dir, &recipe.film_stock)
        .map_err(|e| format!("load film {}: {e}", recipe.film_stock))?;
    let is_pos = film.is_positive();
    let params = to_runtime_params(recipe, is_pos, is_lut_mode);
    let key = PipelineKey {
        film_stock: recipe.film_stock.clone(),
        paper_stock: recipe.paper_stock.clone(),
        scan_negative: recipe.scan_negative || is_pos,
        y_shift_q: (params.enlarger.y_filter_shift * 10.0).round() as i32,
        m_shift_q: (params.enlarger.m_filter_shift * 10.0).round() as i32,
        lut_mode: is_lut_mode,
        display_p3: !is_lut_mode && recipe.display_p3,
    };

    let print_name = if recipe.scan_negative || is_pos {
        recipe.film_stock.clone()
    } else if !recipe.paper_stock.is_empty() {
        recipe.paper_stock.clone()
    } else {
        film.info
            .target_print
            .clone()
            .unwrap_or_else(|| "kodak_portra_endura".to_string())
    };
    let print = profile::load_profile_by_name(&ctx.data_dir, &print_name)
        .map_err(|e| format!("load paper {print_name}: {e}"))?;

    let pipeline = Pipeline::new_with_spectral(film, print, params, &ctx.data_dir)?;

    if let Ok(mut guard) = cache_mutex.lock() {
        *guard = Some(CachedPipeline {
            key,
            pipeline: pipeline.clone(),
        });
    }

    Ok(pipeline)
}

fn run_pipeline_safe(
    ctx: &EngineContext,
    pipeline: &Pipeline,
    img: ImageBuf,
    convert_rec2020_to_p3: bool,
) -> ImageBuf {
    let img_backup = if ctx.backend.is_gpu() {
        Some(img.clone())
    } else {
        None
    };

    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        pipeline.process(img, ctx.backend.as_ref())
    }));

    let mut out = match res {
        Ok(out) => out,
        Err(_) => {
            let cpu = spektrafilm_gpu::cpu_backend::CpuBackend;
            pipeline.process(img_backup.expect("backup present when GPU active"), &cpu)
        }
    };

    if convert_rec2020_to_p3 {
        convert_linear_rec2020_to_encoded_display_p3(&mut out);
    }
    out
}

/// Generate a high-precision RGBA8 3D LUT (e.g. `25x25x25`) for 60fps OpenGL ES live viewfinder.
pub fn generate_preview_lut(recipe: &LumiRecipe, size: u32) -> Result<Vec<u8>, String> {
    let s = size.clamp(9, 33) as usize;
    let guard = engine_slot().lock().map_err(|_| "engine lock poisoned")?;
    let ctx = guard.as_ref().ok_or("engine not initialized")?;

    let pipeline = build_or_get_pipeline(ctx, recipe, true)?;

    let mut data = vec![from_f32(0.0); s * s * s * 3];
    let denom = (s - 1) as f32;
    for bi in 0..s {
        for gi in 0..s {
            for ri in 0..s {
                let idx = ((bi * s + gi) * s + ri) * 3;
                let r_srgb = ri as f32 / denom;
                let g_srgb = gi as f32 / denom;
                let b_srgb = bi as f32 / denom;
                data[idx] = from_f32(srgb_to_linear_f32(r_srgb).max(1e-5));
                data[idx + 1] = from_f32(srgb_to_linear_f32(g_srgb).max(1e-5));
                data[idx + 2] = from_f32(srgb_to_linear_f32(b_srgb).max(1e-5));
            }
        }
    }

    let mut lut_img = ImageBuf::from_data((s * s) as u32, s as u32, data);
    apply_pre_film_adjustments(&mut lut_img, recipe, true, false);

    let cpu = spektrafilm_gpu::cpu_backend::CpuBackend;
    let out = pipeline.process(lut_img, &cpu);

    let mut rgba = Vec::with_capacity(s * s * s * 4);
    for px in out.data.chunks_exact(3) {
        rgba.push((to_f32(px[0]).clamp(0.0, 1.0) * 255.0).round() as u8);
        rgba.push((to_f32(px[1]).clamp(0.0, 1.0) * 255.0).round() as u8);
        rgba.push((to_f32(px[2]).clamp(0.0, 1.0) * 255.0).round() as u8);
        rgba.push(255u8);
    }
    Ok(rgba)
}

pub fn develop_raw_capture(
    raw_bytes: &[u8],
    meta: &RawCaptureMeta,
    recipe: &LumiRecipe,
    out_jpeg_path: &Path,
    out_thumb_path: &Path,
    out_neg_thumb_path: &Path,
) -> Result<(u32, u32), String> {
    let has_cm = meta.color_matrix1.len() >= 9;
    let linear_full = develop_camera2_raw(raw_bytes, meta, &recipe.wb_mode, false)?;
    develop_linear_and_save_bundle(
        linear_full,
        recipe,
        has_cm,
        out_jpeg_path,
        out_thumb_path,
        out_neg_thumb_path,
    )
}

pub fn develop_file_to_bundle(
    input_path: &Path,
    meta_path: Option<&Path>,
    recipe: &LumiRecipe,
    out_jpeg_path: &Path,
    out_thumb_path: &Path,
    out_neg_thumb_path: &Path,
) -> Result<(u32, u32), String> {
    let (linear_full, used_native_wb) = load_file_to_linear_prophoto(
        input_path,
        meta_path,
        &recipe.wb_mode,
        recipe.crop_zoom,
        false,
    )?;
    develop_linear_and_save_bundle(
        linear_full,
        recipe,
        used_native_wb,
        out_jpeg_path,
        out_thumb_path,
        out_neg_thumb_path,
    )
}

fn develop_linear_and_save_bundle(
    linear_full: ImageBuf,
    recipe: &LumiRecipe,
    used_native_wb: bool,
    out_jpeg_path: &Path,
    out_thumb_path: &Path,
    out_neg_thumb_path: &Path,
) -> Result<(u32, u32), String> {
    let thumb_linear = downscale_if_needed(linear_full.clone(), 512);

    let mut adjusted_full = linear_full;
    if !recipe.scan_negative {
        apply_optical_hdr_dodge_burn(&mut adjusted_full);
    }
    apply_pre_film_adjustments(&mut adjusted_full, recipe, used_native_wb, true);

    let mut adjusted_neg = thumb_linear;
    apply_pre_film_adjustments(&mut adjusted_neg, recipe, used_native_wb, true);

    let guard = engine_slot().lock().map_err(|_| "engine lock poisoned")?;
    let ctx = guard.as_ref().ok_or("engine not initialized")?;

    // 1. Develop full-resolution ProPhoto -> Display P3 (or sRGB) spectral print
    let pipeline = build_or_get_pipeline(ctx, recipe, false)?;
    let developed = run_pipeline_safe(ctx, &pipeline, adjusted_full, recipe.display_p3);
    let (w, h) = (developed.width, developed.height);

    // Master 98% 4:4:4 JPEG with embedded Display P3 ICC v2.4 profile!
    save_jpeg(&developed, out_jpeg_path, 98, recipe.display_p3)?;

    // 2. Save crisp Lanczos-2 Light Table positive thumbnail (with Display P3 ICC)
    let pos_thumb = downscale_if_needed(developed, 720);
    save_jpeg(&pos_thumb, out_thumb_path, 92, recipe.display_p3)?;

    // 3. Develop authentic orange-base negative thumbnail for Light Table / reveal
    let mut neg_recipe = recipe.clone();
    neg_recipe.scan_negative = true;
    neg_recipe.halation_strength = 0.0;
    neg_recipe.grain_strength = 0.35;
    neg_recipe.display_p3 = false;
    if let Ok(neg_pipeline) = build_or_get_pipeline(ctx, &neg_recipe, false) {
        let neg_img = run_pipeline_safe(ctx, &neg_pipeline, adjusted_neg, false);
        let _ = save_jpeg(&neg_img, out_neg_thumb_path, 88, false);
    }

    Ok((w, h))
}

/// Interactive Darkroom preview (1440px) returning `[w(u32le), h(u32le), RGBA8...]`
/// in Display P3 (when `recipe.display_p3 = true`) or sRGB.
pub fn develop_file_preview(
    input_path: &Path,
    meta_path: Option<&Path>,
    recipe: &LumiRecipe,
    max_dim: u32,
) -> Result<Vec<u8>, String> {
    let cache_key = format!(
        "v6|{}|{}|{}|{}|{:.2}",
        input_path.display(),
        meta_path.map(|p| p.display().to_string()).unwrap_or_default(),
        max_dim,
        recipe.wb_mode,
        recipe.crop_zoom
    );

    let guard = engine_slot().lock().map_err(|_| "engine lock poisoned")?;
    let ctx = guard.as_ref().ok_or("engine not initialized")?;

    let (linear_base, used_native_wb) = {
        let mut lcache = ctx
            .linear_cache
            .lock()
            .map_err(|_| "linear cache lock poisoned")?;
        if let Some(entry) = lcache.as_ref() {
            if entry.cache_key == cache_key {
                (entry.image.clone(), entry.used_native_wb_lock)
            } else {
                let (loaded, native_wb) = load_file_to_linear_prophoto(
                    input_path,
                    meta_path,
                    &recipe.wb_mode,
                    recipe.crop_zoom,
                    false,
                )?;
                let scaled = downscale_if_needed(loaded, max_dim);
                *lcache = Some(CachedLinear {
                    cache_key,
                    image: scaled.clone(),
                    used_native_wb_lock: native_wb,
                });
                (scaled, native_wb)
            }
        } else {
            let (loaded, native_wb) = load_file_to_linear_prophoto(
                input_path,
                meta_path,
                &recipe.wb_mode,
                recipe.crop_zoom,
                false,
            )?;
            let scaled = downscale_if_needed(loaded, max_dim);
            *lcache = Some(CachedLinear {
                cache_key,
                image: scaled.clone(),
                used_native_wb_lock: native_wb,
            });
            (scaled, native_wb)
        }
    };

    let mut adjusted = linear_base;
    if !recipe.scan_negative {
        apply_optical_hdr_dodge_burn(&mut adjusted);
    }
    apply_pre_film_adjustments(&mut adjusted, recipe, used_native_wb, true);

    let pipeline = build_or_get_pipeline(ctx, recipe, false)?;
    let developed = run_pipeline_safe(ctx, &pipeline, adjusted, recipe.display_p3);

    let mut out = Vec::with_capacity(8 + developed.pixel_count() * 4);
    out.extend_from_slice(&developed.width.to_le_bytes());
    out.extend_from_slice(&developed.height.to_le_bytes());
    for px in developed.data.chunks_exact(3) {
        out.push((to_f32(px[0]).clamp(0.0, 1.0) * 255.0).round() as u8);
        out.push((to_f32(px[1]).clamp(0.0, 1.0) * 255.0).round() as u8);
        out.push((to_f32(px[2]).clamp(0.0, 1.0) * 255.0).round() as u8);
        out.push(255u8);
    }
    Ok(out)
}

/// Full-resolution non-destructive export to JPEG (98% 4:4:4 + Display P3 ICC) / PNG / 16-bit TIFF.
pub fn develop_file_export(
    input_path: &Path,
    meta_path: Option<&Path>,
    recipe: &LumiRecipe,
    output_path: &Path,
    format: &str,
) -> Result<(u32, u32), String> {
    let (mut linear, used_native_wb) = load_file_to_linear_prophoto(
        input_path,
        meta_path,
        &recipe.wb_mode,
        recipe.crop_zoom,
        false,
    )?;
    if !recipe.scan_negative {
        apply_optical_hdr_dodge_burn(&mut linear);
    }
    apply_pre_film_adjustments(&mut linear, recipe, used_native_wb, true);

    let guard = engine_slot().lock().map_err(|_| "engine lock poisoned")?;
    let ctx = guard.as_ref().ok_or("engine not initialized")?;

    let pipeline = build_or_get_pipeline(ctx, recipe, false)?;
    let developed = run_pipeline_safe(ctx, &pipeline, linear, recipe.display_p3);
    let (w, h) = (developed.width, developed.height);

    match format.to_ascii_lowercase().as_str() {
        "tiff" | "tif" | "tiff16" => save_tiff16(&developed, output_path)?,
        "png" => save_png(&developed, output_path, recipe.display_p3)?,
        _ => save_jpeg(&developed, output_path, 98, recipe.display_p3)?,
    }
    Ok((w, h))
}

fn save_jpeg(img: &ImageBuf, path: &Path, quality: u8, embed_p3_icc: bool) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let data_u8: Vec<u8> = img
        .data
        .par_iter()
        .map(|&v| (to_f32(v).clamp(0.0, 1.0) * 255.0).round() as u8)
        .collect();
    let file =
        std::fs::File::create(path).map_err(|e| format!("create jpeg {}: {e}", path.display()))?;
    let mut writer = std::io::BufWriter::new(file);
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut writer, quality);
    if embed_p3_icc {
        let _ = encoder.set_icc_profile(display_p3_icc_profile().to_vec());
    }
    encoder
        .write_image(&data_u8, img.width, img.height, image::ExtendedColorType::Rgb8)
        .map_err(|e| format!("encode jpeg: {e}"))
}

fn save_png(img: &ImageBuf, path: &Path, embed_p3_icc: bool) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let data_u8: Vec<u8> = img
        .data
        .par_iter()
        .map(|&v| (to_f32(v).clamp(0.0, 1.0) * 255.0).round() as u8)
        .collect();
    let file =
        std::fs::File::create(path).map_err(|e| format!("create png {}: {e}", path.display()))?;
    let mut writer = std::io::BufWriter::new(file);
    let mut encoder = image::codecs::png::PngEncoder::new(&mut writer);
    if embed_p3_icc {
        let _ = encoder.set_icc_profile(display_p3_icc_profile().to_vec());
    }
    encoder
        .write_image(&data_u8, img.width, img.height, image::ExtendedColorType::Rgb8)
        .map_err(|e| format!("encode png: {e}"))
}

fn save_tiff16(img: &ImageBuf, path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let data_u16: Vec<u16> = img
        .data
        .par_iter()
        .map(|&v| (to_f32(v).clamp(0.0, 1.0) * 65535.0).round() as u16)
        .collect();
    let buf: image::ImageBuffer<image::Rgb<u16>, Vec<u16>> =
        image::ImageBuffer::from_raw(img.width, img.height, data_u16)
            .ok_or("tiff buffer size mismatch")?;
    buf.save(path).map_err(|e| format!("save tiff16: {e}"))
}
