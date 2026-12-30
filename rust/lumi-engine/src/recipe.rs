use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use spektrafilm_core::params::RuntimeParams;
use spektrafilm_math::image::ImageBuf;
use spektrafilm_math::precision::{from_f32, to_f32};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LumiRecipe {
    #[serde(default = "default_film")]
    pub film_stock: String,
    #[serde(default = "default_paper")]
    pub paper_stock: String,
    /// Exposure compensation in EV (-2.0 to +2.0)
    #[serde(default)]
    pub exposure_ev: f32,
    /// White balance warmth (-1.0 cool to +1.0 warm)
    #[serde(default)]
    pub wb_temp: f32,
    /// Tint (-1.0 green to +1.0 magenta)
    #[serde(default)]
    pub wb_tint: f32,
    /// Highlights (-1.0 soft/recovered to +1.0 crisp/bright)
    #[serde(default)]
    pub highlights: f32,
    /// Skin tone warmth & luminance (-1.0 to +1.0)
    #[serde(default)]
    pub skin_tone: f32,
    /// Halation intensity (0.0 off, 1.0 natural, 2.0 cinema strong)
    #[serde(default = "default_halation")]
    pub halation_strength: f32,
    /// Grain intensity (0.0 off, 0.5 fine, 1.0 standard 35mm, 1.5 coarse)
    #[serde(default = "default_grain")]
    pub grain_strength: f32,
    /// Show developed negative directly (orange mask for C-41 negatives)
    #[serde(default)]
    pub scan_negative: bool,
    /// Matrix auto-exposure metering to anchor midtones cleanly (default ON, matching spektrafilm)
    #[serde(default = "default_auto_exposure")]
    pub auto_exposure: bool,
    /// White balance mode: "auto" (AWB), "daylight" (5500K), "cloudy" (6500K), "tungsten" (3200K)
    #[serde(default = "default_wb_mode")]
    pub wb_mode: String,
    /// Optional center crop zoom ratio (>= 1.0) for non-RAW / fallback captures
    #[serde(default = "default_zoom_one")]
    pub crop_zoom: f32,
}

fn default_wb_mode() -> String {
    "auto".to_string()
}
fn default_zoom_one() -> f32 {
    1.0
}

fn default_film() -> String {
    "kodak_portra_400".to_string()
}
fn default_paper() -> String {
    // Official target_print of kodak_portra_400: soft, airy portrait shadows & pastel highlights
    "kodak_portra_endura".to_string()
}
fn default_halation() -> f32 {
    0.75
}
fn default_grain() -> f32 {
    0.65
}
fn default_auto_exposure() -> bool {
    true
}

impl Default for LumiRecipe {
    fn default() -> Self {
        Self {
            film_stock: default_film(),
            paper_stock: default_paper(),
            exposure_ev: 0.0,
            wb_temp: 0.0,
            wb_tint: 0.0,
            highlights: 0.0,
            skin_tone: 0.0,
            halation_strength: default_halation(),
            grain_strength: default_grain(),
            scan_negative: false,
            auto_exposure: default_auto_exposure(),
            wb_mode: default_wb_mode(),
            crop_zoom: default_zoom_one(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilmPreset {
    pub id: String,
    pub display_name: String,
    pub subtitle: String,
    pub iso_label: String,
    pub film_stock: String,
    pub paper_stock: String,
    pub accent_hex: String,
    pub default_halation: f32,
    pub default_grain: f32,
    pub is_bw: bool,
}

pub fn curated_presets() -> Vec<FilmPreset> {
    vec![
        FilmPreset {
            id: "lumi_400".into(),
            display_name: "Lumi 400".into(),
            subtitle: "Portra 400 · 柔和通透人像相纸".into(),
            iso_label: "400".into(),
            film_stock: "kodak_portra_400".into(),
            paper_stock: "kodak_portra_endura".into(),
            accent_hex: "#E8A24A".into(),
            default_halation: 0.75,
            default_grain: 0.65,
            is_bw: false,
        },
        FilmPreset {
            id: "lumi_400_vivid".into(),
            display_name: "Portra 400 浓郁".into(),
            subtitle: "Portra 400 · Endura 高反差相纸".into(),
            iso_label: "400+".into(),
            film_stock: "kodak_portra_400".into(),
            paper_stock: "kodak_endura_premier".into(),
            accent_hex: "#DF8B3C".into(),
            default_halation: 0.85,
            default_grain: 0.70,
            is_bw: false,
        },
        FilmPreset {
            id: "portra_160".into(),
            display_name: "Portra 160".into(),
            subtitle: "奶油肤色 · 细腻低颗粒".into(),
            iso_label: "160".into(),
            film_stock: "kodak_portra_160".into(),
            paper_stock: "kodak_portra_endura".into(),
            accent_hex: "#E6B88A".into(),
            default_halation: 0.55,
            default_grain: 0.45,
            is_bw: false,
        },
        FilmPreset {
            id: "portra_800".into(),
            display_name: "Portra 800".into(),
            subtitle: "暗光高感 · 温暖醇厚".into(),
            iso_label: "800".into(),
            film_stock: "kodak_portra_800".into(),
            paper_stock: "kodak_portra_endura".into(),
            accent_hex: "#D98448".into(),
            default_halation: 1.00,
            default_grain: 0.85,
            is_bw: false,
        },
        FilmPreset {
            id: "gold_200".into(),
            display_name: "Gold 200".into(),
            subtitle: "暖金怀旧 · 日落胶片".into(),
            iso_label: "200".into(),
            film_stock: "kodak_gold_200".into(),
            paper_stock: "kodak_portra_endura".into(),
            accent_hex: "#F2B63D".into(),
            default_halation: 0.75,
            default_grain: 0.70,
            is_bw: false,
        },
        FilmPreset {
            id: "ultramax_400".into(),
            display_name: "Ultramax 400".into(),
            subtitle: "明快街头 · 经典消费卷".into(),
            iso_label: "400".into(),
            film_stock: "kodak_ultramax_400".into(),
            paper_stock: "kodak_endura_premier".into(),
            accent_hex: "#E36D4B".into(),
            default_halation: 0.85,
            default_grain: 0.85,
            is_bw: false,
        },
        FilmPreset {
            id: "fuji_400h".into(),
            display_name: "Pro 400H".into(),
            subtitle: "日系清透 · 富士水晶相纸".into(),
            iso_label: "400".into(),
            film_stock: "fujifilm_pro_400h".into(),
            paper_stock: "fujifilm_crystal_archive_typeii".into(),
            accent_hex: "#6DB89B".into(),
            default_halation: 0.65,
            default_grain: 0.60,
            is_bw: false,
        },
        FilmPreset {
            id: "fuji_xtra400".into(),
            display_name: "Superia 400".into(),
            subtitle: "经典富士 · 青绿层次".into(),
            iso_label: "400".into(),
            film_stock: "fujifilm_xtra_400".into(),
            paper_stock: "fujifilm_crystal_archive_typeii".into(),
            accent_hex: "#58A67D".into(),
            default_halation: 0.75,
            default_grain: 0.80,
            is_bw: false,
        },
        FilmPreset {
            id: "vision3_250d".into(),
            display_name: "Vision3 250D".into(),
            subtitle: "日光电影卷 · 2383 拷贝".into(),
            iso_label: "250D".into(),
            film_stock: "kodak_vision3_250d".into(),
            paper_stock: "kodak_2383".into(),
            accent_hex: "#C9965B".into(),
            default_halation: 1.20,
            default_grain: 0.60,
            is_bw: false,
        },
        FilmPreset {
            id: "vision3_500t".into(),
            display_name: "Vision3 500T".into(),
            subtitle: "钨丝夜景电影 · 2383 拷贝".into(),
            iso_label: "500T".into(),
            film_stock: "kodak_vision3_500t".into(),
            paper_stock: "kodak_2383".into(),
            accent_hex: "#6D9BC3".into(),
            default_halation: 1.40,
            default_grain: 0.80,
            is_bw: false,
        },
        FilmPreset {
            id: "trix_400".into(),
            display_name: "Tri-X 400".into(),
            subtitle: "经典银盐黑白 · 2302".into(),
            iso_label: "400".into(),
            film_stock: "kodak_trix".into(),
            paper_stock: "kodak_2302".into(),
            accent_hex: "#B8B5AD".into(),
            default_halation: 0.45,
            default_grain: 0.90,
            is_bw: true,
        },
    ]
}

/// Apply smooth scene-referred linear sRGB pre-film adjustments (white balance bias,
/// highlight protection shoulder, and portrait skin tone warmth/luminance) BEFORE
/// spectral film exposure so everything behaves organically through the film emulsion.
pub fn apply_pre_film_adjustments(img: &mut ImageBuf, recipe: &LumiRecipe, raw_wb_already_locked: bool) {
    let wb_temp = recipe.wb_temp.clamp(-1.0, 1.0);
    let wb_tint = recipe.wb_tint.clamp(-1.0, 1.0);
    let highlights = recipe.highlights.clamp(-1.0, 1.0);
    let skin = recipe.skin_tone.clamp(-1.0, 1.0);

    // If an external DNG / JPEG was decoded with AWB (not our native DNG Kelvin lock),
    // apply an authentic optical color-temperature filter shift for locked WB presets!
    let preset_temp_bias = if raw_wb_already_locked {
        0.0f32
    } else {
        match recipe.wb_mode.as_str() {
            "daylight" => 0.18,  // Retain warm golden indoor/sunset tone like 5500K daylight film
            "cloudy" => 0.36,    // Cozy warm 6500K balance
            "tungsten" => -0.58, // Cool 3200K tungsten film look (pairs with Vision3 500T)
            _ => 0.0,
        }
    };
    let eff_temp = (wb_temp + preset_temp_bias).clamp(-1.5, 1.5);

    let need_wb = eff_temp.abs() > 1e-4 || wb_tint.abs() > 1e-4;
    let need_hi = highlights.abs() > 1e-4;
    let need_skin = skin.abs() > 1e-4;
    if !need_wb && !need_hi && !need_skin {
        return;
    }

    let r_wb = 2.0_f32.powf(eff_temp * 0.24 + wb_tint * 0.08);
    let g_wb = 2.0_f32.powf(-wb_tint * 0.14);
    let b_wb = 2.0_f32.powf(-eff_temp * 0.26 + wb_tint * 0.08);
    let wb_lum = 0.2126 * r_wb + 0.7152 * g_wb + 0.0722 * b_wb;
    let wb_scale = [r_wb / wb_lum, g_wb / wb_lum, b_wb / wb_lum];

    img.data.par_chunks_exact_mut(3).for_each(|px| {
        let mut r = to_f32(px[0]).max(0.0);
        let mut g = to_f32(px[1]).max(0.0);
        let mut b = to_f32(px[2]).max(0.0);

        if need_wb {
            r *= wb_scale[0];
            g *= wb_scale[1];
            b *= wb_scale[2];
        }

        if need_skin {
            let sum = r + g + b + 1e-6;
            let rn = r / sum;
            let gn = g / sum;
            let dr = (rn - 0.50) / 0.13;
            let dg = (gn - 0.33) / 0.08;
            let chroma_w = (-0.5 * (dr * dr + dg * dg)).exp();
            let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            let lum_w = (lum / (lum + 0.03)) * (1.0 / (1.0 + (lum / 1.4).powi(2)));
            let w = chroma_w * lum_w;
            if w > 1e-4 {
                let lum_boost = 1.0 + skin * 0.14 * w;
                let r_shift = 1.0 + skin * 0.045 * w;
                let g_shift = 1.0 - skin * 0.020 * w;
                let b_shift = 1.0 - skin * 0.030 * w;
                r *= lum_boost * r_shift;
                g *= lum_boost * g_shift;
                b *= lum_boost * b_shift;
            }
        }

        if need_hi {
            let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            let knee = 0.32_f32;
            if lum > knee {
                let over = lum - knee;
                let new_lum = if highlights < 0.0 {
                    let k = -highlights * 1.45;
                    knee + over / (1.0 + k * over)
                } else {
                    let lift = 1.0 + highlights * 0.38 * (over / (over + 0.45));
                    knee + over * lift
                };
                let ratio = new_lum / lum;
                r *= ratio;
                g *= ratio;
                b *= ratio;
            }
        }

        px[0] = from_f32(r.max(0.0));
        px[1] = from_f32(g.max(0.0));
        px[2] = from_f32(b.max(0.0));
    });
}

/// Convert `LumiRecipe` into calibrated `spektrafilm_core::params::RuntimeParams`.
///
/// Key Lumi 400 darkroom calibration:
/// - For color/B&W negative films printed to paper: exposes the negative generously
///   (`+0.65 EV` latitude push with `print_exposure_compensation = true`) so shadows lift
///   organically out of the film toe and highlights roll off into a creamy analog shoulder,
///   while the user's Exposure dial controls the darkroom enlarger print exposure!
/// - Uses 5x5 raised-cosine `matrix` metering when `auto_exposure = true` so bright corner
///   windows never crush indoor subjects into pitch darkness.
pub fn to_runtime_params(
    recipe: &LumiRecipe,
    is_positive_film: bool,
    is_lut_mode: bool,
) -> RuntimeParams {
    let mut p = RuntimeParams::default();

    p.io.input_color_space = "sRGB".into();
    p.io.input_cctf_decoding = false;
    p.io.output_color_space = "sRGB".into();
    p.io.output_cctf_encoding = true;
    p.io.scan_film = recipe.scan_negative;

    p.camera.auto_exposure = !is_lut_mode && recipe.auto_exposure;
    p.camera.auto_exposure_method = "matrix".into();

    let ev = recipe.exposure_ev.clamp(-2.5, 2.5);
    if !is_positive_film && !recipe.scan_negative {
        // Classic overexposed negative (+0.65 EV) -> auto-compensated enlarger print
        // gives open, airy shadows & silky highlight roll-off (Lumi 400 / Portra 400 signature).
        p.camera.exposure_compensation_ev = if is_lut_mode { 0.35 } else { 0.65 };
        p.enlarger.print_exposure_compensation = true;
        p.enlarger.normalize_print_exposure = true;
        // On negative print paper, less print exposure time = brighter print.
        // Add subtle +0.18 EV airy Lumi-400 lift at neutral 0.0 so indoor rooms feel luminous.
        let airy_bias = if is_lut_mode { 0.10 } else { 0.18 };
        p.enlarger.print_exposure = 2.0_f32.powf(-(ev + airy_bias));
    } else {
        // Slide / positive film or direct negative scan: direct camera EV control
        p.camera.exposure_compensation_ev = ev;
        p.enlarger.print_exposure_compensation = false;
        p.enlarger.normalize_print_exposure = true;
        p.enlarger.print_exposure = 1.0;
    }

    // Authentic RA-4 dichroic color head filtration:
    // -Y filter -> warmer/yellower print; -M filter -> more magenta print.
    p.enlarger.y_filter_shift = (-recipe.wb_temp.clamp(-1.0, 1.0) * 20.0).clamp(-35.0, 35.0);
    p.enlarger.m_filter_shift = (-recipe.wb_tint.clamp(-1.0, 1.0) * 16.0).clamp(-30.0, 30.0);

    // Slightly gentler print paper gamma (0.94 at neutral) keeps shadows open & luminous
    p.print_render.density_curve_gamma =
        (0.94 + recipe.highlights.clamp(-1.0, 1.0) * 0.14).clamp(0.78, 1.20);

    // Gentle analog scanner micro-contrast (avoid harsh digital oversharpening)
    p.scanner.unsharp_mask = if is_lut_mode { [0.0, 0.0] } else { [0.5, 0.20] };

    if is_lut_mode {
        p.film_render.grain.active = false;
        p.film_render.halation.active = false;
        p.film_render.dir_couplers.active = false;
        p.film_render.glare.active = false;
        p.print_render.glare.active = false;
    } else {
        let hal = recipe.halation_strength.clamp(0.0, 2.5);
        p.film_render.halation.active = hal > 0.02;
        p.film_render.halation.halation_amount = (hal as f64) * 1.1;
        p.film_render.halation.scatter_amount = (hal as f64).min(1.0) * 0.85;

        let gr = recipe.grain_strength.clamp(0.0, 2.0);
        p.film_render.grain.active = gr > 0.02;
        p.film_render.grain.agx_particle_area_um2 = 0.05 + (gr as f64) * 0.20;
        p.film_render.grain.blur = 0.65;

        p.film_render.dir_couplers.active = true;
        p.film_render.glare.active = false;
        p.print_render.glare.active = true;
        p.print_render.glare.percent = 0.012;
    }

    p
}
