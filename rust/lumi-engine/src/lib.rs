pub mod burst_merge;
pub mod icc_p3;
pub mod processor;
pub mod raw_pipeline;
pub mod recipe;

use std::path::Path;

use jni::JNIEnv;
use jni::objects::{JByteArray, JClass, JFloatArray, JString};
use jni::sys::{jboolean, jbyteArray, jfloat, jint, jlong, jstring};

use crate::raw_pipeline::RawCaptureMeta;
use crate::recipe::{LumiRecipe, curated_presets};

fn init_logging_once() {
    #[cfg(target_os = "android")]
    {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            android_logger::init_once(
                android_logger::Config::default()
                    .with_max_level(log::LevelFilter::Info)
                    .with_tag("LumiEngine"),
            );
        });
    }
}

fn get_str(env: &mut JNIEnv, s: &JString) -> Result<String, String> {
    env.get_string(s)
        .map(|js| js.into())
        .map_err(|e| format!("JNI get_string failed: {e}"))
}

fn to_jstring(env: &mut JNIEnv, s: &str) -> jstring {
    env.new_string(s)
        .map(|js| js.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

fn to_jbytearray(env: &mut JNIEnv, bytes: &[u8]) -> jbyteArray {
    env.byte_array_from_slice(bytes)
        .map(|arr| arr.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_lumi400_camera_engine_LumiEngine_nativeInit<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    data_dir: JString<'local>,
) -> jstring {
    init_logging_once();
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let dir = get_str(&mut env, &data_dir)?;
        processor::init_engine(Path::new(&dir))
    }));
    match res {
        Ok(Ok(info)) => to_jstring(&mut env, &format!("OK:{info}")),
        Ok(Err(err)) => to_jstring(&mut env, &format!("ERR:{err}")),
        Err(_) => to_jstring(&mut env, "ERR:nativeInit panicked"),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_lumi400_camera_engine_LumiEngine_nativeGetBackendInfo<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
) -> jstring {
    let info = processor::get_backend_info();
    to_jstring(&mut env, &info)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_lumi400_camera_engine_LumiEngine_nativeGetPresetsJson<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
) -> jstring {
    let json = serde_json::to_string(&curated_presets()).unwrap_or_else(|_| "[]".to_string());
    to_jstring(&mut env, &json)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_lumi400_camera_engine_LumiEngine_nativeGeneratePreviewLut<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    recipe_json: JString<'local>,
    lut_size: jint,
) -> jbyteArray {
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let rj = get_str(&mut env, &recipe_json)?;
        let recipe: LumiRecipe =
            serde_json::from_str(&rj).map_err(|e| format!("parse recipe: {e}"))?;
        processor::generate_preview_lut(&recipe, lut_size.max(9) as u32)
    }));
    match res {
        Ok(Ok(bytes)) => to_jbytearray(&mut env, &bytes),
        _ => std::ptr::null_mut(),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_lumi400_camera_engine_LumiEngine_nativeDevelopRawCapture<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    raw_bytes: JByteArray<'local>,
    meta_json: JString<'local>,
    recipe_json: JString<'local>,
    out_jpeg_path: JString<'local>,
    out_thumb_path: JString<'local>,
    out_neg_thumb_path: JString<'local>,
) -> jstring {
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let bytes = env
            .convert_byte_array(&raw_bytes)
            .map_err(|e| format!("convert raw bytes: {e}"))?;
        let mj = get_str(&mut env, &meta_json)?;
        let rj = get_str(&mut env, &recipe_json)?;
        let out_jpg = get_str(&mut env, &out_jpeg_path)?;
        let out_th = get_str(&mut env, &out_thumb_path)?;
        let out_neg = get_str(&mut env, &out_neg_thumb_path)?;

        let meta: RawCaptureMeta =
            serde_json::from_str(&mj).map_err(|e| format!("parse meta: {e}"))?;
        let recipe: LumiRecipe =
            serde_json::from_str(&rj).map_err(|e| format!("parse recipe: {e}"))?;

        let (w, h) = processor::develop_raw_capture(
            &bytes,
            &meta,
            &recipe,
            Path::new(&out_jpg),
            Path::new(&out_th),
            Path::new(&out_neg),
        )?;
        Ok::<String, String>(format!("OK:{w}x{h}"))
    }));
    match res {
        Ok(Ok(ok)) => to_jstring(&mut env, &ok),
        Ok(Err(err)) => to_jstring(&mut env, &format!("ERR:{err}")),
        Err(_) => to_jstring(&mut env, "ERR:nativeDevelopRawCapture panicked"),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_lumi400_camera_engine_LumiEngine_nativeDevelopFileToBundle<
    'local,
>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    input_path: JString<'local>,
    meta_path: JString<'local>,
    recipe_json: JString<'local>,
    out_jpeg_path: JString<'local>,
    out_thumb_path: JString<'local>,
    out_neg_thumb_path: JString<'local>,
) -> jstring {
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let inp = get_str(&mut env, &input_path)?;
        let mp = get_str(&mut env, &meta_path).unwrap_or_default();
        let rj = get_str(&mut env, &recipe_json)?;
        let out_jpg = get_str(&mut env, &out_jpeg_path)?;
        let out_th = get_str(&mut env, &out_thumb_path)?;
        let out_neg = get_str(&mut env, &out_neg_thumb_path)?;

        let recipe: LumiRecipe =
            serde_json::from_str(&rj).map_err(|e| format!("parse recipe: {e}"))?;
        let meta_opt = if mp.is_empty() {
            None
        } else {
            Some(Path::new(&mp))
        };

        let (w, h) = processor::develop_file_to_bundle(
            Path::new(&inp),
            meta_opt,
            &recipe,
            Path::new(&out_jpg),
            Path::new(&out_th),
            Path::new(&out_neg),
        )?;
        Ok::<String, String>(format!("OK:{w}x{h}"))
    }));
    match res {
        Ok(Ok(ok)) => to_jstring(&mut env, &ok),
        Ok(Err(err)) => to_jstring(&mut env, &format!("ERR:{err}")),
        Err(_) => to_jstring(&mut env, "ERR:nativeDevelopFileToBundle panicked"),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_lumi400_camera_engine_LumiEngine_nativeDevelopFilePreview<
    'local,
>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    input_path: JString<'local>,
    meta_path: JString<'local>,
    recipe_json: JString<'local>,
    max_dim: jint,
) -> jbyteArray {
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let inp = get_str(&mut env, &input_path)?;
        let mp = get_str(&mut env, &meta_path).unwrap_or_default();
        let rj = get_str(&mut env, &recipe_json)?;

        let recipe: LumiRecipe =
            serde_json::from_str(&rj).map_err(|e| format!("parse recipe: {e}"))?;
        let meta_opt = if mp.is_empty() {
            None
        } else {
            Some(Path::new(&mp))
        };

        processor::develop_file_preview(
            Path::new(&inp),
            meta_opt,
            &recipe,
            max_dim.clamp(256, 2048) as u32,
        )
    }));
    match res {
        Ok(Ok(bytes)) => to_jbytearray(&mut env, &bytes),
        _ => std::ptr::null_mut(),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_lumi400_camera_engine_LumiEngine_nativeDevelopFileExport<
    'local,
>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    input_path: JString<'local>,
    meta_path: JString<'local>,
    recipe_json: JString<'local>,
    output_path: JString<'local>,
    format: JString<'local>,
) -> jstring {
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let inp = get_str(&mut env, &input_path)?;
        let mp = get_str(&mut env, &meta_path).unwrap_or_default();
        let rj = get_str(&mut env, &recipe_json)?;
        let out_p = get_str(&mut env, &output_path)?;
        let fmt = get_str(&mut env, &format)?;

        let recipe: LumiRecipe =
            serde_json::from_str(&rj).map_err(|e| format!("parse recipe: {e}"))?;
        let meta_opt = if mp.is_empty() {
            None
        } else {
            Some(Path::new(&mp))
        };

        let (w, h) = processor::develop_file_export(
            Path::new(&inp),
            meta_opt,
            &recipe,
            Path::new(&out_p),
            &fmt,
        )?;
        Ok::<String, String>(format!("OK:{w}x{h}"))
    }));
    match res {
        Ok(Ok(ok)) => to_jstring(&mut env, &ok),
        Ok(Err(err)) => to_jstring(&mut env, &format!("ERR:{err}")),
        Err(_) => to_jstring(&mut env, "ERR:nativeDevelopFileExport panicked"),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_lumi400_camera_engine_LumiEngine_nativeBurstBegin<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    width: jint,
    height: jint,
    cfa_pattern: jint,
    white_level: jfloat,
) -> jstring {
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        processor::burst_begin(
            width.max(8) as u32,
            height.max(8) as u32,
            cfa_pattern.max(0) as u32,
            white_level,
        )
    }));
    match res {
        Ok(Ok(())) => to_jstring(&mut env, "OK"),
        Ok(Err(err)) => to_jstring(&mut env, &format!("ERR:{err}")),
        Err(_) => to_jstring(&mut env, "ERR:nativeBurstBegin panicked"),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_lumi400_camera_engine_LumiEngine_nativeBurstAddFrame<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    raw_bytes: JByteArray<'local>,
    row_stride: jint,
    exposure_ns: jlong,
    iso: jint,
    post_raw_boost: jfloat,
    black_level: JFloatArray<'local>,
    noise_s: jfloat,
    noise_o: jfloat,
    is_bracket: jboolean,
) -> jint {
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let bytes = env
            .convert_byte_array(&raw_bytes)
            .map_err(|e| format!("convert burst raw: {e}"))?;
        let mut bl = [64.0f32; 4];
        let _ = env.get_float_array_region(&black_level, 0, &mut bl);
        processor::burst_add_frame(
            &bytes,
            row_stride.max(0) as u32,
            exposure_ns,
            iso,
            post_raw_boost,
            bl,
            noise_s,
            noise_o,
            is_bracket != 0,
        )
    }));
    match res {
        Ok(Ok(count)) => count as jint,
        _ => -1,
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_lumi400_camera_engine_LumiEngine_nativeBurstAbort<'local>(
    _env: JNIEnv<'local>,
    _class: JClass<'local>,
) {
    processor::burst_abort();
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_lumi400_camera_engine_LumiEngine_nativeBurstFinishAndDevelop<
    'local,
>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    meta_json: JString<'local>,
    recipe_json: JString<'local>,
    out_lraw_path: JString<'local>,
    out_jpeg_path: JString<'local>,
    out_thumb_path: JString<'local>,
    out_neg_thumb_path: JString<'local>,
) -> jstring {
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mj = get_str(&mut env, &meta_json)?;
        let rj = get_str(&mut env, &recipe_json)?;
        let out_lraw = get_str(&mut env, &out_lraw_path)?;
        let out_jpg = get_str(&mut env, &out_jpeg_path)?;
        let out_th = get_str(&mut env, &out_thumb_path)?;
        let out_neg = get_str(&mut env, &out_neg_thumb_path)?;

        let meta: RawCaptureMeta =
            serde_json::from_str(&mj).map_err(|e| format!("parse burst meta: {e}"))?;
        let recipe: LumiRecipe =
            serde_json::from_str(&rj).map_err(|e| format!("parse burst recipe: {e}"))?;

        let (w, h, n_norm, n_br) = processor::burst_finish_and_develop(
            &meta,
            &recipe,
            Path::new(&out_lraw),
            Path::new(&out_jpg),
            Path::new(&out_th),
            Path::new(&out_neg),
        )?;
        Ok::<String, String>(format!("OK:{w}x{h}:{n_norm}+{n_br}"))
    }));
    match res {
        Ok(Ok(ok)) => to_jstring(&mut env, &ok),
        Ok(Err(err)) => to_jstring(&mut env, &format!("ERR:{err}")),
        Err(_) => to_jstring(&mut env, "ERR:nativeBurstFinishAndDevelop panicked"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn spektrafilm_data_dir() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../third_party/spektrafilm-rs/data")
            .canonicalize()
            .expect("spektrafilm data dir exists")
    }

    #[test]
    fn verify_dial_directions_and_lut() {
        let dir = spektrafilm_data_dir();
        let info = processor::init_engine(&dir).expect("init_engine");
        println!("Test backend: {info}");

        // Sample mid-gray index (8,8,8) in a 17x17x17 LUT
        let mid_idx = ((8 * 17 + 8) * 17 + 8) * 4;

        let base = LumiRecipe::default();
        let lut_base = processor::generate_preview_lut(&base, 17).expect("base lut");
        assert_eq!(lut_base.len(), 17 * 17 * 17 * 4);
        let base_rgb = [lut_base[mid_idx], lut_base[mid_idx + 1], lut_base[mid_idx + 2]];

        // +EV must brighten
        let mut bright = base.clone();
        bright.exposure_ev = 1.0;
        let lut_bright = processor::generate_preview_lut(&bright, 17).expect("bright lut");
        let bright_rgb = [lut_bright[mid_idx], lut_bright[mid_idx + 1], lut_bright[mid_idx + 2]];
        let base_lum = base_rgb[0] as f32 + base_rgb[1] as f32 + base_rgb[2] as f32;
        let bright_lum = bright_rgb[0] as f32 + bright_rgb[1] as f32 + bright_rgb[2] as f32;
        assert!(
            bright_lum > base_lum + 30.0,
            "+EV should brighten: base={base_rgb:?} bright={bright_rgb:?}"
        );

        // +WB must warm (increase R - B)
        let mut warm = base.clone();
        warm.wb_temp = 0.8;
        let lut_warm = processor::generate_preview_lut(&warm, 17).expect("warm lut");
        let warm_rgb = [lut_warm[mid_idx], lut_warm[mid_idx + 1], lut_warm[mid_idx + 2]];
        let base_rb = base_rgb[0] as i32 - base_rgb[2] as i32;
        let warm_rb = warm_rgb[0] as i32 - warm_rgb[2] as i32;
        assert!(
            warm_rb > base_rb + 15,
            "+WB should warm (R-B up): base={base_rgb:?} warm={warm_rgb:?}"
        );

        // +Tint must add magenta (decrease G relative to average of R and B)
        let mut mag = base.clone();
        mag.wb_tint = 0.8;
        let lut_mag = processor::generate_preview_lut(&mag, 17).expect("mag lut");
        let mag_rgb = [lut_mag[mid_idx], lut_mag[mid_idx + 1], lut_mag[mid_idx + 2]];
        let base_g_rel = base_rgb[1] as f32 - 0.5 * (base_rgb[0] as f32 + base_rgb[2] as f32);
        let mag_g_rel = mag_rgb[1] as f32 - 0.5 * (mag_rgb[0] as f32 + mag_rgb[2] as f32);
        assert!(
            mag_g_rel < base_g_rel - 8.0,
            "+Tint should shift magenta: base={base_rgb:?} mag={mag_rgb:?}"
        );

        // Verify midgray brightness on Portra 400 + Portra Endura is airy (not dark/crushed!)
        println!(
            "Midgray RGB: base={base_rgb:?} bright={bright_rgb:?} warm={warm_rgb:?} mag={mag_rgb:?}"
        );
        assert!(
            base_rgb[0] >= 115 && base_rgb[1] >= 110 && base_rgb[2] >= 105,
            "Neutral midgray should be airy and well-exposed: got {base_rgb:?}"
        );

        // Verify exact 2x center crop
        let img = spektrafilm_math::image::ImageBuf::new(400, 300);
        let cropped = raw_pipeline::crop_center_ratio(img, 2.0);
        assert_eq!((cropped.width, cropped.height), (200, 150));

        // Verify 25x25x25 high-density viewfinder LUT & PrintCurvesMorph Highlights dial response!
        let lut25 = processor::generate_preview_lut(&base, 25).expect("25^3 lut");
        assert_eq!(lut25.len(), 25 * 25 * 25 * 4);

        let mut hi_soft = base.clone();
        hi_soft.highlights = -0.9;
        let mut hi_crisp = base.clone();
        hi_crisp.highlights = 0.9;
        let lut_soft = processor::generate_preview_lut(&hi_soft, 17).expect("soft hi lut");
        let lut_crisp = processor::generate_preview_lut(&hi_crisp, 17).expect("crisp hi lut");
        // Sample upper highlight node (14,14,14) in 17^3 LUT
        let hi_idx = ((14 * 17 + 14) * 17 + 14) * 4;
        let soft_l = lut_soft[hi_idx] as i32 + lut_soft[hi_idx + 1] as i32 + lut_soft[hi_idx + 2] as i32;
        let crisp_l = lut_crisp[hi_idx] as i32 + lut_crisp[hi_idx + 1] as i32 + lut_crisp[hi_idx + 2] as i32;
        println!("PrintCurvesMorph Highlights response at node 14: soft={soft_l}, crisp={crisp_l}");
        assert!(
            crisp_l > soft_l + 15,
            "Highlights dial must visibly morph highlight shoulder via PrintCurvesMorph: soft={soft_l}, crisp={crisp_l}"
        );
    }

    #[test]
    fn verify_halo_free_optical_dodge_burn_high_dr_and_normal_scene() {
        use spektrafilm_math::precision::{from_f32, to_f32};

        // 1. Normal-contrast scene (DR ~ 3 stops): must remain 100% UNCHANGED!
        let w = 128usize;
        let h = 96usize;
        let mut normal_data = vec![from_f32(0.0); w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let v = if x < w / 2 { 0.12 } else { 0.45 };
                let o = (y * w + x) * 3;
                normal_data[o] = from_f32(v);
                normal_data[o + 1] = from_f32(v);
                normal_data[o + 2] = from_f32(v);
            }
        }
        let mut normal_img = spektrafilm_math::image::ImageBuf::from_data(w as u32, h as u32, normal_data.clone());
        recipe::apply_optical_hdr_dodge_burn(&mut normal_img);
        for (a, b) in normal_img.data.iter().zip(normal_data.iter()) {
            assert!((to_f32(*a) - to_f32(*b)).abs() < 1e-6, "Normal scene must stay untouched");
        }

        // 2. Extreme 10-stop backlit indoor scene: dark room (0.012) + midtone (0.16) + bright ProRAW HDR window (4.5)!
        let mut hdr_data = vec![from_f32(0.0); w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let v = if x < 36 && y < 48 {
                    4.5
                } else if x >= 64 {
                    0.012
                } else {
                    0.16
                };
                let o = (y * w + x) * 3;
                hdr_data[o] = from_f32(v);
                hdr_data[o + 1] = from_f32(v);
                hdr_data[o + 2] = from_f32(v);
            }
        }
        let mut hdr_img = spektrafilm_math::image::ImageBuf::from_data(w as u32, h as u32, hdr_data);
        recipe::apply_optical_hdr_dodge_burn(&mut hdr_img);

        let dark_after = to_f32(hdr_img.data[(60 * w + 100) * 3]);
        let win_after = to_f32(hdr_img.data[(20 * w + 16) * 3]);
        println!("Optical Dodge & Burn on 10-stop HDR scene: dark 0.012 -> {dark_after:.4}, window 4.50 -> {win_after:.3}");
        assert!(dark_after > 0.015 && dark_after < 0.030, "Deep indoor shadow should lift organically");
        assert!(win_after < 3.6 && win_after > 1.2, "Bright HDR window should burn smoothly into film shoulder");
    }

    #[test]
    fn verify_all_17_curated_presets_and_p3_jpeg_icc_export() {
        let dir = spektrafilm_data_dir();
        let _ = processor::init_engine(&dir).expect("init_engine");

        let presets = curated_presets();
        assert_eq!(presets.len(), 17, "Should expose all 17 curated real measured film stocks");
        for p in &presets {
            let mut r = LumiRecipe::default();
            r.film_stock = p.film_stock.clone();
            r.paper_stock = p.paper_stock.clone();
            let lut = processor::generate_preview_lut(&r, 9)
                .unwrap_or_else(|e| panic!("Preset {} ({}) failed: {e}", p.display_name, p.film_stock));
            assert_eq!(lut.len(), 9 * 9 * 9 * 4);
        }

        // Verify Display P3 JPEG export embeds valid ICC_PROFILE APP2 marker!
        let tmp_in = std::env::temp_dir().join("lumi_test_p3_in.png");
        let tmp_out = std::env::temp_dir().join("lumi_test_p3_out.jpg");
        let mut src = image::RgbImage::new(64, 64);
        for (x, y, px) in src.enumerate_pixels_mut() {
            *px = image::Rgb([
                ((x * 4).min(255)) as u8,
                ((y * 4).min(255)) as u8,
                120,
            ]);
        }
        src.save(&tmp_in).expect("save test png");
        let r = LumiRecipe::default(); // display_p3 = true, medium_format = true
        let (w, h) = processor::develop_file_export(&tmp_in, None, &r, &tmp_out, "jpeg").expect("p3 jpeg export");
        assert_eq!((w, h), (64, 64));
        let jpg_bytes = std::fs::read(&tmp_out).expect("read p3 jpeg");
        let _ = std::fs::remove_file(&tmp_in);
        let _ = std::fs::remove_file(&tmp_out);
        assert!(
            jpg_bytes.windows(12).any(|w| w == b"ICC_PROFILE\0"),
            "Display P3 JPEG must contain standard APP2 ICC_PROFILE segment!"
        );
        assert!(
            jpg_bytes.windows(10).any(|w| w == b"Display P3"),
            "Embedded ICC profile must declare Display P3!"
        );
        println!("Verified all 17 film stocks + Display P3 ICC-embedded 4:4:4 JPEG ({} bytes)!", jpg_bytes.len());
    }
}
