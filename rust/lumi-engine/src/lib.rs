pub mod processor;
pub mod raw_pipeline;
pub mod recipe;

use std::path::Path;

use jni::JNIEnv;
use jni::objects::{JByteArray, JClass, JString};
use jni::sys::{jbyteArray, jint, jstring};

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
    }
}
