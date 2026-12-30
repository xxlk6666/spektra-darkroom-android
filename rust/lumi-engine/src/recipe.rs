//! Spectral Film Recipe & Master Darkroom Calibration (v0.6.0):
//!
//! 1. Full Wide-Gamut **ProPhoto RGB (D50)** input -> **Display P3 (D65)** wide-gamut output
//!    with embedded ICC v2.4 profile (25% larger color volume than sRGB, matching iPhone Lumi 400!)
//! 2. Halo-free Scene-Adaptive Optical Dodge & Burn (bilateral log2 illumination compression)
//! 3. Real physical photographic paper contrast morph (`PrintCurvesMorph`) & positive slide scan support
//! 4. Medium Format (`55mm` fine-grain) vs Classic 35mm (`35mm`) emulsion geometry selector
//! 5. 17 real measured Kodak & Fujifilm stocks (including Ektar 100, IMAX Vision3 50D,
//!    Portra 800+1 Push, Velvia 100, Provia 100F, and Eastman Double-X 5222!).

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use spektrafilm_core::params::RuntimeParams;
use spektrafilm_math::image::ImageBuf;
use spektrafilm_math::precision::{from_f32, to_f32};

use crate::raw_pipeline::PROPHOTO_TO_LINEAR_SRGB;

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
    /// Grain intensity (0.0 off, 0.5 fine, 1.0 standard, 1.5 coarse)
    #[serde(default = "default_grain")]
    pub grain_strength: f32,
    /// Show developed negative directly (orange mask for C-41 negatives)
    #[serde(default)]
    pub scan_negative: bool,
    /// Matrix auto-exposure metering to anchor midtones cleanly (default ON)
    #[serde(default = "default_true")]
    pub auto_exposure: bool,
    /// White balance mode: "auto" (AWB), "daylight" (5500K), "cloudy" (6500K), "tungsten" (3200K)
    #[serde(default = "default_wb_mode")]
    pub wb_mode: String,
    /// Optional center crop zoom ratio (>= 1.0) for non-RAW / fallback captures
    #[serde(default = "default_zoom_one")]
    pub crop_zoom: f32,
    /// Medium Format 6x4.5/6x7 optical emulsion scale (`55mm`, finer grain & micro-acutance) vs 35mm
    #[serde(default = "default_true")]
    pub medium_format: bool,
    /// Output wide-gamut Display P3 (with embedded ICC v2.4 profile) vs legacy sRGB
    #[serde(default = "default_true")]
    pub display_p3: bool,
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
    "kodak_portra_endura".to_string()
}
fn default_halation() -> f32 {
    0.75
}
fn default_grain() -> f32 {
    0.60
}
fn default_true() -> bool {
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
            auto_exposure: true,
            wb_mode: default_wb_mode(),
            crop_zoom: default_zoom_one(),
            medium_format: true,
            display_p3: true,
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
            default_grain: 0.58,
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
            default_grain: 0.62,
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
            default_grain: 0.38,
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
            default_grain: 0.78,
            is_bw: false,
        },
        FilmPreset {
            id: "portra_800_p1".into(),
            display_name: "Portra 800+1".into(),
            subtitle: "迫冲一档 · 电影感夜景人像".into(),
            iso_label: "1600".into(),
            film_stock: "kodak_portra_800_push1".into(),
            paper_stock: "kodak_portra_endura".into(),
            accent_hex: "#D6773E".into(),
            default_halation: 1.15,
            default_grain: 0.88,
            is_bw: false,
        },
        FilmPreset {
            id: "ektar_100".into(),
            display_name: "Ektar 100".into(),
            subtitle: "极细微粒 · 浓郁风光负片".into(),
            iso_label: "100".into(),
            film_stock: "kodak_ektar_100".into(),
            paper_stock: "kodak_endura_premier".into(),
            accent_hex: "#E05A47".into(),
            default_halation: 0.55,
            default_grain: 0.30,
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
            default_grain: 0.62,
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
            default_grain: 0.78,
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
            default_grain: 0.52,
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
            default_grain: 0.72,
            is_bw: false,
        },
        FilmPreset {
            id: "velvia_100".into(),
            display_name: "Velvia 100".into(),
            subtitle: "传奇风景反转片 · 极致艳丽".into(),
            iso_label: "100".into(),
            film_stock: "fujifilm_velvia_100".into(),
            paper_stock: "fujifilm_velvia_100".into(),
            accent_hex: "#D94A70".into(),
            default_halation: 0.45,
            default_grain: 0.32,
            is_bw: false,
        },
        FilmPreset {
            id: "provia_100f".into(),
            display_name: "Provia 100F".into(),
            subtitle: "中画幅纪实反转片 · 真实通透".into(),
            iso_label: "100F".into(),
            film_stock: "fujifilm_provia_100f".into(),
            paper_stock: "fujifilm_provia_100f".into(),
            accent_hex: "#5B9AD6".into(),
            default_halation: 0.40,
            default_grain: 0.30,
            is_bw: false,
        },
        FilmPreset {
            id: "vision3_50d".into(),
            display_name: "Vision3 50D".into(),
            subtitle: "IMAX 日光电影卷 · 极致解析力".into(),
            iso_label: "50D".into(),
            film_stock: "kodak_vision3_50d".into(),
            paper_stock: "kodak_2383".into(),
            accent_hex: "#E3B86B".into(),
            default_halation: 0.95,
            default_grain: 0.28,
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
            default_grain: 0.52,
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
            default_grain: 0.72,
            is_bw: false,
        },
        FilmPreset {
            id: "doublex_5222".into(),
            display_name: "Double-X".into(),
            subtitle: "好莱坞 5222 黑白电影卷 · 2302".into(),
            iso_label: "250".into(),
            film_stock: "kodak_doublex".into(),
            paper_stock: "kodak_2302".into(),
            accent_hex: "#C9C6BE".into(),
            default_halation: 0.55,
            default_grain: 0.70,
            is_bw: true,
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
            default_grain: 0.82,
            is_bw: true,
        },
    ]
}

/// Halo-Free Scene-Adaptive Optical Darkroom Dodge & Burn (on linear ProPhoto RGB BEFORE film).
pub fn apply_optical_hdr_dodge_burn(img: &mut ImageBuf) {
    let w = img.width as usize;
    let h = img.height as usize;
    if w < 48 || h < 48 {
        return;
    }

    let step = ((w.max(h) as f32 / 128.0).ceil() as usize).max(1);
    let mut samples = Vec::with_capacity(((w / step) + 1) * ((h / step) + 1));
    let mut y = 0usize;
    while y < h {
        let mut x = 0usize;
        while x < w {
            let idx = (y * w + x) * 3;
            let r = to_f32(img.data[idx]).max(0.0);
            let g = to_f32(img.data[idx + 1]).max(0.0);
            let b = to_f32(img.data[idx + 2]).max(0.0);
            let lum = 0.28804 * r + 0.71187 * g + 0.00009 * b;
            if lum > 1e-5 && lum.is_finite() {
                samples.push(lum);
            }
            x += step;
        }
        y += step;
    }
    if samples.len() < 64 {
        return;
    }
    samples.sort_by(|a, b| a.total_cmp(b));
    let n = samples.len();
    let p10 = samples[n / 10].max(1e-4);
    let p50 = samples[n / 2].max(1e-4);
    let p98 = samples[(n * 98) / 100].max(p50);

    let dr_stops = (p98 / p10).log2();
    let hdr_excess = ((p98 - 1.15) / 2.2).clamp(0.0, 1.0);
    let dr_excess = ((dr_stops - 6.5) / 3.8).clamp(0.0, 1.0);
    let activity = dr_excess.max(hdr_excess);
    if activity <= 0.02 {
        return;
    }

    let scale = 128.0 / w.max(h) as f32;
    let gw = ((w as f32 * scale).round() as usize).clamp(16, 128);
    let gh = ((h as f32 * scale).round() as usize).clamp(16, 128);
    let mut log_grid = vec![0.0f32; gw * gh];
    let rx = w as f32 / gw as f32;
    let ry = h as f32 / gh as f32;

    for gy in 0..gh {
        let sy0 = ((gy as f32 * ry) as usize).min(h - 1);
        let sy1 = (((gy + 1) as f32 * ry).ceil() as usize).clamp(sy0 + 1, h);
        for gx in 0..gw {
            let sx0 = ((gx as f32 * rx) as usize).min(w - 1);
            let sx1 = (((gx + 1) as f32 * rx).ceil() as usize).clamp(sx0 + 1, w);
            let mut sum = 0.0f32;
            let mut cnt = 0.0f32;
            let sy_step = ((sy1 - sy0) / 4).max(1);
            let sx_step = ((sx1 - sx0) / 4).max(1);
            let mut sy = sy0;
            while sy < sy1 {
                let mut sx = sx0;
                while sx < sx1 {
                    let i = (sy * w + sx) * 3;
                    let lum = (0.28804 * to_f32(img.data[i]).max(0.0)
                        + 0.71187 * to_f32(img.data[i + 1]).max(0.0)
                        + 0.00009 * to_f32(img.data[i + 2]).max(0.0))
                        .max(1e-4);
                    sum += lum.log2();
                    cnt += 1.0;
                    sx += sx_step;
                }
                sy += sy_step;
            }
            log_grid[gy * gw + gx] = sum / cnt.max(1.0);
        }
    }

    let radius: isize = 8;
    let sigma_s = 4.5f32;
    let sigma_r = 1.65f32;
    let inv_2ss = 1.0 / (2.0 * sigma_s * sigma_s);
    let inv_2sr = 1.0 / (2.0 * sigma_r * sigma_r);

    let mut base_h = vec![0.0f32; gw * gh];
    for gy in 0..gh {
        let row = gy * gw;
        for gx in 0..gw {
            let c = log_grid[row + gx];
            let mut wsum = 0.0f32;
            let mut acc = 0.0f32;
            for dx in -radius..=radius {
                let nx = (gx as isize + dx).clamp(0, (gw - 1) as isize) as usize;
                let v = log_grid[row + nx];
                let dr = v - c;
                let wt = (-((dx * dx) as f32) * inv_2ss - dr * dr * inv_2sr).exp();
                wsum += wt;
                acc += v * wt;
            }
            base_h[row + gx] = acc / wsum.max(1e-6);
        }
    }

    let mut base_field = vec![0.0f32; gw * gh];
    for gy in 0..gh {
        for gx in 0..gw {
            let c = base_h[gy * gw + gx];
            let mut wsum = 0.0f32;
            let mut acc = 0.0f32;
            for dy in -radius..=radius {
                let ny = (gy as isize + dy).clamp(0, (gh - 1) as isize) as usize;
                let v = base_h[ny * gw + gx];
                let dr = v - c;
                let wt = (-((dy * dy) as f32) * inv_2ss - dr * dr * inv_2sr).exp();
                wsum += wt;
                acc += v * wt;
            }
            base_field[gy * gw + gx] = acc / wsum.max(1e-6);
        }
    }

    let log_mean = samples.iter().map(|v| v.max(1e-4).log2()).sum::<f32>() / n as f32;
    let mid_log = 0.5 * (log_mean + 0.5 * (p10.log2() + p98.log2()));
    let shadow_strength = 0.36 * activity;
    let highlight_strength = 0.42 * activity;

    let gain_grid: Vec<f32> = base_field
        .iter()
        .map(|&b_log| {
            let rel = b_log - mid_log;
            let mut ev_shift = 0.0f32;
            if rel < -0.75 {
                let depth = (-0.75 - rel).min(4.2);
                ev_shift += (depth * shadow_strength).min(1.05);
            }
            if rel > 0.9 || b_log > -0.15 {
                let over_rel = (rel - 0.9).max(0.0);
                let over_abs = (b_log + 0.15).max(0.0);
                let over = over_rel.max(over_abs * 1.15).min(4.5);
                ev_shift -= (over * highlight_strength).min(1.65);
            }
            2.0_f32.powf(ev_shift)
        })
        .collect();

    let gx_scale = (gw - 1) as f32 / (w - 1).max(1) as f32;
    let gy_scale = (gh - 1) as f32 / (h - 1).max(1) as f32;

    img.data
        .par_chunks_exact_mut(w * 3)
        .enumerate()
        .for_each(|(py, row)| {
            let fy_full = py as f32 * gy_scale;
            let y0 = (fy_full.floor() as usize).min(gh - 2);
            let fy = (fy_full - y0 as f32).clamp(0.0, 1.0);
            let r0 = y0 * gw;
            let r1 = (y0 + 1) * gw;

            for px in 0..w {
                let fx_full = px as f32 * gx_scale;
                let x0 = (fx_full.floor() as usize).min(gw - 2);
                let fx = (fx_full - x0 as f32).clamp(0.0, 1.0);

                let g00 = gain_grid[r0 + x0];
                let g10 = gain_grid[r0 + x0 + 1];
                let g01 = gain_grid[r1 + x0];
                let g11 = gain_grid[r1 + x0 + 1];
                let top = g00 + (g10 - g00) * fx;
                let bot = g01 + (g11 - g01) * fx;
                let gain = top + (bot - top) * fy;

                let o = px * 3;
                row[o] = from_f32((to_f32(row[o]) * gain).max(0.0));
                row[o + 1] = from_f32((to_f32(row[o + 1]) * gain).max(0.0));
                row[o + 2] = from_f32((to_f32(row[o + 2]) * gain).max(0.0));
            }
        });
}

/// Apply smooth scene-referred pre-film adjustments (white balance bias, highlight protection
/// shoulder, and portrait skin tone warmth/luminance) BEFORE spectral film exposure.
pub fn apply_pre_film_adjustments(
    img: &mut ImageBuf,
    recipe: &LumiRecipe,
    raw_wb_already_locked: bool,
    is_prophoto: bool,
) {
    let wb_temp = recipe.wb_temp.clamp(-1.0, 1.0);
    let wb_tint = recipe.wb_tint.clamp(-1.0, 1.0);
    let highlights = recipe.highlights.clamp(-1.0, 1.0);
    let skin = recipe.skin_tone.clamp(-1.0, 1.0);

    let preset_temp_bias = if raw_wb_already_locked {
        0.0f32
    } else {
        match recipe.wb_mode.as_str() {
            "daylight" => 0.18,
            "cloudy" => 0.36,
            "tungsten" => -0.58,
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

    let lum_w = if is_prophoto {
        [0.28804f32, 0.71187f32, 0.00009f32]
    } else {
        [0.2126f32, 0.7152f32, 0.0722f32]
    };

    let r_wb = 2.0_f32.powf(eff_temp * 0.24 + wb_tint * 0.08);
    let g_wb = 2.0_f32.powf(-wb_tint * 0.14);
    let b_wb = 2.0_f32.powf(-eff_temp * 0.26 + wb_tint * 0.08);
    let wb_lum = (lum_w[0] * r_wb + lum_w[1] * g_wb + lum_w[2] * b_wb).max(1e-4);
    let wb_scale = [r_wb / wb_lum, g_wb / wb_lum, b_wb / wb_lum];

    let m_to_srgb = PROPHOTO_TO_LINEAR_SRGB;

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
            let (sr, sg, sb) = if is_prophoto {
                (
                    (m_to_srgb[0][0] * r + m_to_srgb[0][1] * g + m_to_srgb[0][2] * b).max(0.0),
                    (m_to_srgb[1][0] * r + m_to_srgb[1][1] * g + m_to_srgb[1][2] * b).max(0.0),
                    (m_to_srgb[2][0] * r + m_to_srgb[2][1] * g + m_to_srgb[2][2] * b).max(0.0),
                )
            } else {
                (r, g, b)
            };
            let sum = sr + sg + sb + 1e-6;
            let rn = sr / sum;
            let gn = sg / sum;
            let dr = (rn - 0.50) / 0.13;
            let dg = (gn - 0.33) / 0.08;
            let chroma_w = (-0.5 * (dr * dr + dg * dg)).exp();
            let lum = lum_w[0] * r + lum_w[1] * g + lum_w[2] * b;
            let lum_w_mask = (lum / (lum + 0.03)) * (1.0 / (1.0 + (lum / 1.4).powi(2)));
            let w = chroma_w * lum_w_mask;
            if w > 1e-4 {
                let lum_boost = 1.0 + skin * 0.14 * w;
                let r_shift = 1.0 + skin * 0.042 * w;
                let g_shift = 1.0 - skin * 0.016 * w;
                let b_shift = 1.0 - skin * 0.028 * w;
                r *= lum_boost * r_shift;
                g *= lum_boost * g_shift;
                b *= lum_boost * b_shift;
            }
        }

        if need_hi {
            let lum = lum_w[0] * r + lum_w[1] * g + lum_w[2] * b;
            let knee = 0.34_f32;
            if lum > knee {
                let over = lum - knee;
                let new_lum = if highlights < 0.0 {
                    let k = -highlights * 1.40;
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
pub fn to_runtime_params(
    recipe: &LumiRecipe,
    is_positive_film: bool,
    is_lut_mode: bool,
) -> RuntimeParams {
    let mut p = RuntimeParams::default();

    p.io.input_color_space = if is_lut_mode {
        "sRGB".into()
    } else {
        "ProPhoto RGB".into()
    };
    p.io.input_cctf_decoding = false;

    // Display P3 wide-gamut path: scan developed print/slide into unclipped linear Rec. 2020,
    // then `icc_p3::convert_linear_rec2020_to_encoded_display_p3` maps smoothly to Display P3!
    let use_p3 = !is_lut_mode && recipe.display_p3;
    if use_p3 {
        p.io.output_color_space = "Rec. 2020".into();
        p.io.output_cctf_encoding = false;
        p.io.output_gamut_compress.algorithm = "off".into();
    } else {
        p.io.output_color_space = "sRGB".into();
        p.io.output_cctf_encoding = true;
    }

    // Positive slide films (Velvia 100 / Provia 100F) are ALWAYS scanned directly as transparencies!
    p.io.scan_film = recipe.scan_negative || is_positive_film;

    p.camera.auto_exposure = !is_lut_mode && recipe.auto_exposure;
    p.camera.auto_exposure_method = "matrix".into();
    // Medium Format 6x4.5 / 6x7 (`55mm`) gives silky fine dye clouds & micro-resolution vs classic `35mm`!
    p.camera.film_format_mm = if recipe.medium_format { 55.0 } else { 35.0 };

    let ev = recipe.exposure_ev.clamp(-2.5, 2.5);
    let hi = recipe.highlights.clamp(-1.0, 1.0);

    if !is_positive_film && !recipe.scan_negative {
        p.camera.exposure_compensation_ev = if is_lut_mode { 0.35 } else { 0.65 };
        p.enlarger.print_exposure_compensation = true;
        p.enlarger.normalize_print_exposure = true;
        let airy_bias = if is_lut_mode { 0.10 } else { 0.18 };
        p.enlarger.print_exposure = 2.0_f32.powf(-(ev + airy_bias));

        let m = &mut p.print_render.density_curves_morph;
        m.active = true;
        m.gamma_factor = (0.96 + (hi as f64) * 0.14).clamp(0.76, 1.22);
        m.gamma_factor_fast = 0.94;
        m.gamma_factor_slow = (0.92 + (hi as f64) * 0.24).clamp(0.65, 1.26);
        m.developer_exhaustion = (0.07 - (hi as f64) * 0.14).clamp(0.0, 0.30);
    } else if is_positive_film {
        // Authentic reversal slide transparency (Velvia 100 / Provia 100F)
        p.camera.exposure_compensation_ev = ev + if is_lut_mode { 0.08 } else { 0.15 };
        p.enlarger.print_exposure_compensation = false;
        p.enlarger.normalize_print_exposure = true;
        p.enlarger.print_exposure = 1.0;
        p.scanner.white_correction = true;
        p.scanner.black_correction = false;
    } else {
        // Direct orange-base negative scan preview
        p.camera.exposure_compensation_ev = ev;
        p.enlarger.print_exposure_compensation = false;
        p.enlarger.normalize_print_exposure = true;
        p.enlarger.print_exposure = 1.0;
    }

    p.enlarger.y_filter_shift = (-recipe.wb_temp.clamp(-1.0, 1.0) * 20.0).clamp(-35.0, 35.0);
    p.enlarger.m_filter_shift = (-recipe.wb_tint.clamp(-1.0, 1.0) * 16.0).clamp(-30.0, 30.0);
    p.print_render.density_curve_gamma = (0.95 + hi * 0.14).clamp(0.78, 1.20);

    p.scanner.unsharp_mask = if is_lut_mode {
        [0.0, 0.0]
    } else {
        [0.42, 0.14]
    };

    if is_lut_mode {
        p.film_render.grain.active = false;
        p.film_render.halation.active = false;
        p.film_render.dir_couplers.active = false;
        p.film_render.glare.active = false;
        p.print_render.glare.active = false;
    } else {
        let hal = recipe.halation_strength.clamp(0.0, 2.5);
        p.film_render.halation.active = hal > 0.02;
        p.film_render.halation.halation_amount = (hal as f64) * 1.05;
        p.film_render.halation.scatter_amount = (hal as f64).min(1.0) * 0.78;

        let gr = recipe.grain_strength.clamp(0.0, 2.0);
        p.film_render.grain.active = gr > 0.02;
        p.film_render.grain.n_sub_layers = 2;
        p.film_render.grain.agx_particle_area_um2 = 0.042 + (gr as f64) * 0.18;
        p.film_render.grain.blur = 0.62;

        p.film_render.dir_couplers.active = true;
        p.film_render.glare.active = false;
        p.print_render.glare.active = true;
        p.print_render.glare.percent = 0.010;
    }

    p
}
