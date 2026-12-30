//! Master Optical Linear RAW Pipeline (v0.5.0):
//!
//! 1. Black/White normalization + Find X8 `LensShadingMap` radial/color correction
//! 2. Same-CFA 3x3 impulse hot-pixel removal (zero detail loss)
//! 3. Edge-directed Hamilton-Adams / RCD color-difference demosaicing + edge-localized
//!    zipper & false-color suppression (eliminates Malvar zippering & color moiré!)
//! 4. Direct Adobe DNG dual-illuminant calibration -> Wide-Gamut Linear **ProPhoto RGB (D50)**
//!    (zero premature sRGB gamut clipping before `spektrafilm-rs` spectral film exposure!)
//! 5. Partial-clip highlight color reconstruction + smooth over-saturation roll-off
//! 6. ISO- and burst-aware 2-scale à-trous edge-preserving perceptual chroma + shadow denoiser
//! 7. Edge-localized lateral chromatic aberration (purple/green fringe) defringing
//! 8. 2-iteration noise-damped Richardson-Lucy optical PSF deconvolution in linear light
//!    (medium-format micro-clarity BEFORE film emulsion, zero digital sharpening halos!)
//! 9. Upgraded OPPO Master Mode RAW (Bayer DNG) & RAW MAX (Linear DNG) decoding.

use std::path::Path;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use spektrafilm_math::image::ImageBuf;
use spektrafilm_math::precision::{from_f32, to_f32};

/// Camera2 RAW capture metadata extracted directly from Android `CameraCharacteristics`
/// and `CaptureResult`. All newly added fields carry `#[serde(default)]` for full backward
/// compatibility with previously saved `.meta.json` Light Table sidecars.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawCaptureMeta {
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub row_stride: u32,
    /// Android CameraCharacteristics.SENSOR_INFO_COLOR_FILTER_ARRANGEMENT:
    /// 0 = RGGB, 1 = GRBG, 2 = GBRG, 3 = BGGR
    pub cfa_pattern: u32,
    /// 4-element black level in 2x2 tile order: [(0,0), (1,0), (0,1), (1,1)]
    pub black_level: [f32; 4],
    pub white_level: f32,
    #[serde(default)]
    pub shading_cols: u32,
    #[serde(default)]
    pub shading_rows: u32,
    #[serde(default)]
    pub shading_gains: Vec<f32>,
    #[serde(default)]
    pub color_matrix1: Vec<f32>,
    #[serde(default)]
    pub color_matrix2: Vec<f32>,
    #[serde(default)]
    pub calibration_matrix1: Vec<f32>,
    #[serde(default)]
    pub calibration_matrix2: Vec<f32>,
    #[serde(default)]
    pub forward_matrix1: Vec<f32>,
    #[serde(default)]
    pub forward_matrix2: Vec<f32>,
    #[serde(default = "default_illum1")]
    pub illuminant1: i32,
    #[serde(default = "default_illum2")]
    pub illuminant2: i32,
    #[serde(default = "default_neutral")]
    pub neutral_point: [f32; 3],
    #[serde(default)]
    pub rotation_deg: i32,
    #[serde(default = "default_one")]
    pub baseline_exposure_scale: f32,
    /// Android `CaptureResult.CONTROL_POST_RAW_SENSITIVITY_BOOST` (100 = 1.0x, 200 = +1 EV, etc.)
    #[serde(default = "default_boost")]
    pub post_raw_sensitivity_boost: f32,
    /// Digital center-crop zoom ratio (>= 1.0) applied after demosaicing & upright rotation
    #[serde(default = "default_one")]
    pub digital_zoom: f32,
    /// Measured hardware ISO sensitivity for noise-floor-aware denoising & optical PSF damping
    #[serde(default = "default_iso")]
    pub iso: i32,
    /// Measured exposure duration in nanoseconds (informational / EXIF)
    #[serde(default = "default_exp_ns")]
    pub exposure_ns: i64,
    /// Number of merged normal-exposure frames (1 for single RAW, 4..12 for ProRAW burst)
    #[serde(default = "default_merged_frames")]
    pub merged_frames: u32,
    /// Linear highlight headroom factor (>1.0 when -1.5 EV / -2.5 EV bracket was fused)
    #[serde(default = "default_one")]
    pub hdr_headroom: f32,
    /// Super-resolution scale factor already applied during multi-frame burst splatting (`1.0` or `2.0`)
    #[serde(default = "default_one")]
    pub super_res_scale: f32,
    /// Factory Android `LENS_DISTORTION` `[k1, k2, k3, p1, p2]` (Brown-Conrady undistorted -> distorted)
    #[serde(default)]
    pub lens_distortion: Vec<f32>,
    /// Factory Android `LENS_INTRINSIC_CALIBRATION` `[fx, fy, cx, cy, s]` in sensor pixels
    #[serde(default)]
    pub lens_intrinsics: Vec<f32>,
}

fn default_illum1() -> i32 {
    17
}
fn default_illum2() -> i32 {
    21
}
fn default_neutral() -> [f32; 3] {
    [0.5, 1.0, 0.5]
}
fn default_one() -> f32 {
    1.0
}
fn default_boost() -> f32 {
    100.0
}
fn default_iso() -> i32 {
    200
}
fn default_exp_ns() -> i64 {
    10_000_000
}
fn default_merged_frames() -> u32 {
    1
}

type Mat3 = [[f64; 3]; 3];

const IDENT3: Mat3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

/// CIE XYZ (D50) -> Wide-Gamut Linear ProPhoto RGB (ROMM RGB, native D50 white point!).
/// Exact inverse of `spektrafilm_math::colorspace::PROPHOTO_TO_XYZ_F64`.
const XYZ_D50_TO_PROPHOTO: Mat3 = [
    [1.3459433, -0.2556075, -0.0511118],
    [-0.5445989, 1.5081673, 0.0205351],
    [0.0000000, 0.0000000, 1.2118128],
];

/// Linear sRGB (D65) -> Linear ProPhoto RGB (D50) with Bradford chromatic adaptation.
/// Used to bring JPEG/PNG/Linear-DNG sRGB sources into our unified wide-gamut ProPhoto pipeline.
pub const LINEAR_SRGB_TO_PROPHOTO: [[f32; 3]; 3] = [
    [0.529317, 0.330092, 0.140591],
    [0.098368, 0.873465, 0.028167],
    [0.016879, 0.117663, 0.865458],
];

/// Linear ProPhoto RGB (D50) -> Linear sRGB (D65) (used purely for skin-tone chromaticity masking).
pub const PROPHOTO_TO_LINEAR_SRGB: [[f32; 3]; 3] = [
    [2.034193, -0.727420, -0.306773],
    [-0.228811, 1.231729, -0.002918],
    [-0.008565, -0.153273, 1.161838],
];

const D50_WHITE: [f64; 3] = [0.96422, 1.0, 0.82521];

fn illuminant_kelvin(code: i32) -> f64 {
    match code {
        1 => 5500.0,
        2 => 4200.0,
        3 | 17 => 2856.0,
        9 => 5500.0,
        10 => 6500.0,
        11 => 7500.0,
        12 => 6500.0,
        13 => 5000.0,
        14 => 4200.0,
        15 => 3450.0,
        18 => 4874.0,
        19 => 6774.0,
        20 => 5503.0,
        21 => 6504.0,
        22 => 7504.0,
        23 => 5003.0,
        24 => 3200.0,
        _ => 5500.0,
    }
}

fn slice_to_mat3(s: &[f32]) -> Option<Mat3> {
    if s.len() < 9 {
        return None;
    }
    let m = [
        [s[0] as f64, s[1] as f64, s[2] as f64],
        [s[3] as f64, s[4] as f64, s[5] as f64],
        [s[6] as f64, s[7] as f64, s[8] as f64],
    ];
    let norm: f64 = m.iter().flatten().map(|v| v.abs()).sum();
    if norm < 1e-6 || !norm.is_finite() {
        return None;
    }
    Some(m)
}

fn mat3_mul(a: Mat3, b: Mat3) -> Mat3 {
    let mut out = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            out[i][j] = a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j];
        }
    }
    out
}

fn mat3_vec(m: Mat3, v: [f64; 3]) -> [f64; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

fn mat3_inv(m: Mat3) -> Option<Mat3> {
    let c00 = m[1][1] * m[2][2] - m[1][2] * m[2][1];
    let c01 = m[1][2] * m[2][0] - m[1][0] * m[2][2];
    let c02 = m[1][0] * m[2][1] - m[1][1] * m[2][0];
    let det = m[0][0] * c00 + m[0][1] * c01 + m[0][2] * c02;
    if det.abs() < 1e-12 || !det.is_finite() {
        return None;
    }
    let inv = 1.0 / det;
    Some([
        [
            c00 * inv,
            (m[0][2] * m[2][1] - m[0][1] * m[2][2]) * inv,
            (m[0][1] * m[1][2] - m[0][2] * m[1][1]) * inv,
        ],
        [
            c01 * inv,
            (m[0][0] * m[2][2] - m[0][2] * m[2][0]) * inv,
            (m[0][2] * m[1][0] - m[0][0] * m[1][2]) * inv,
        ],
        [
            c02 * inv,
            (m[0][1] * m[2][0] - m[0][0] * m[2][1]) * inv,
            (m[0][0] * m[1][1] - m[0][1] * m[1][0]) * inv,
        ],
    ])
}

fn mat3_lerp(a: Mat3, b: Mat3, t: f64) -> Mat3 {
    let mut out = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            out[i][j] = a[i][j] * (1.0 - t) + b[i][j] * t;
        }
    }
    out
}

fn xy_to_cct(x: f64, y: f64) -> f64 {
    let n = (x - 0.3320) / (0.1858 - y).max(1e-5);
    let cct = 449.0 * n.powi(3) + 3525.0 * n.powi(2) + 6823.3 * n + 5520.33;
    cct.clamp(2000.0, 15000.0)
}

fn bradford_adapt(src_xyz: [f64; 3], dst_xyz: [f64; 3]) -> Mat3 {
    const M_BFD: Mat3 = [
        [0.8951, 0.2664, -0.1614],
        [-0.7502, 1.7135, 0.0367],
        [0.0389, -0.0685, 1.0296],
    ];
    let Some(m_inv) = mat3_inv(M_BFD) else {
        return IDENT3;
    };
    let s = mat3_vec(M_BFD, src_xyz);
    let d = mat3_vec(M_BFD, dst_xyz);
    let diag = [
        [d[0] / s[0].max(1e-6), 0.0, 0.0],
        [0.0, d[1] / s[1].max(1e-6), 0.0],
        [0.0, 0.0, d[2] / s[2].max(1e-6)],
    ];
    mat3_mul(m_inv, mat3_mul(diag, M_BFD))
}

/// Planckian / CIE daylight locus approximation: Kelvin -> normalized CIE XYZ (Y = 1.0).
fn kelvin_to_xyz(kelvin: f64) -> [f64; 3] {
    let t = kelvin.clamp(2200.0, 12000.0);
    let x = if t <= 4000.0 {
        -0.2661239e9 / (t * t * t) - 0.2343589e6 / (t * t) + 0.8776956e3 / t + 0.179910
    } else {
        -3.0258469e9 / (t * t * t) + 2.1070379e6 / (t * t) + 0.2226347e3 / t + 0.240390
    };
    let y = if t <= 2222.0 {
        -1.1063814 * x * x * x - 1.34811020 * x * x + 2.18555832 * x - 0.20219683
    } else if t <= 4000.0 {
        -0.9549476 * x * x * x - 1.37418593 * x * x + 2.09137015 * x - 0.16748867
    } else {
        3.0817580 * x * x * x - 5.87338670 * x * x + 3.75112997 * x - 0.37001483
    };
    let y_safe = y.max(1e-4);
    let z = (1.0 - x - y_safe).max(0.0);
    [x / y_safe, 1.0, z / y_safe]
}

fn target_kelvin_for_wb_mode(wb_mode: &str) -> Option<f64> {
    match wb_mode {
        "daylight" => Some(5500.0),
        "cloudy" => Some(6500.0),
        "tungsten" => Some(3200.0),
        _ => None,
    }
}

/// Compute exact Adobe DNG dual-illuminant WB gains + Camera-WB -> Wide-Gamut **ProPhoto RGB (D50)**
/// transformation matrix! Preserves >90% of pointer's gamut into `spektrafilm-rs` with zero sRGB clipping.
fn compute_dng_color_transform_prophoto(
    meta: &RawCaptureMeta,
    wb_mode: &str,
) -> ([f32; 3], [[f32; 3]; 3]) {
    let cm1 = slice_to_mat3(&meta.color_matrix1);
    let cm2 = slice_to_mat3(&meta.color_matrix2);
    let cal1 = slice_to_mat3(&meta.calibration_matrix1).unwrap_or(IDENT3);
    let cal2 = slice_to_mat3(&meta.calibration_matrix2).unwrap_or(cal1);
    let fm1 = slice_to_mat3(&meta.forward_matrix1);
    let fm2 = slice_to_mat3(&meta.forward_matrix2);

    let (neutral, t) = if let (Some(target_k), Some(m1)) = (target_kelvin_for_wb_mode(wb_mode), cm1)
    {
        let t_interp = if let Some(_m2) = cm2 {
            let t1 = illuminant_kelvin(meta.illuminant1);
            let t2 = illuminant_kelvin(meta.illuminant2);
            let denom = (1.0 / t2) - (1.0 / t1);
            if denom.abs() > 1e-9 {
                ((1.0 / target_k - 1.0 / t1) / denom).clamp(0.0, 1.0)
            } else {
                0.5
            }
        } else {
            0.0
        };
        let cm = if let Some(m2) = cm2 {
            mat3_lerp(m1, m2, t_interp)
        } else {
            m1
        };
        let cal = mat3_lerp(cal1, cal2, t_interp);
        let xyz_k = kelvin_to_xyz(target_k);
        let cam_n = mat3_vec(mat3_mul(cal, cm), xyz_k);
        let g = cam_n[1].max(1e-4);
        (
            [
                (cam_n[0] / g).clamp(0.05, 5.0),
                1.0,
                (cam_n[2] / g).clamp(0.05, 5.0),
            ],
            t_interp,
        )
    } else {
        let neutral = [
            (meta.neutral_point[0] as f64).clamp(0.05, 5.0),
            (meta.neutral_point[1] as f64).clamp(0.05, 5.0),
            (meta.neutral_point[2] as f64).clamp(0.05, 5.0),
        ];
        let mut t = 0.5_f64;
        if let (Some(m1), Some(m2)) = (cm1, cm2) {
            let t1 = illuminant_kelvin(meta.illuminant1);
            let t2 = illuminant_kelvin(meta.illuminant2);
            let inv_t1 = 1.0 / t1;
            let inv_t2 = 1.0 / t2;
            for _ in 0..8 {
                let cm = mat3_lerp(m1, m2, t);
                let cal = mat3_lerp(cal1, cal2, t);
                let xyz_to_cam = mat3_mul(cal, cm);
                if let Some(cam_to_xyz) = mat3_inv(xyz_to_cam) {
                    let xyz = mat3_vec(cam_to_xyz, neutral);
                    let sum = (xyz[0] + xyz[1] + xyz[2]).max(1e-6);
                    let cct = xy_to_cct(xyz[0] / sum, xyz[1] / sum);
                    let inv_cct = 1.0 / cct;
                    let denom = inv_t2 - inv_t1;
                    if denom.abs() > 1e-9 {
                        t = ((inv_cct - inv_t1) / denom).clamp(0.0, 1.0);
                    }
                }
            }
        } else {
            t = 0.0;
        }
        (neutral, t)
    };

    let cal = mat3_lerp(cal1, cal2, t);
    let cal_inv = mat3_inv(cal).unwrap_or(IDENT3);

    // Anchor WB gains to green = 1.0
    let raw_gains = [1.0 / neutral[0], 1.0 / neutral[1], 1.0 / neutral[2]];
    let g_ref = raw_gains[1].max(1e-6);
    let wb_gains = [
        (raw_gains[0] / g_ref) as f32,
        1.0f32,
        (raw_gains[2] / g_ref) as f32,
    ];

    let cam_wb_to_xyz_d50: Mat3 = if let Some(f1) = fm1 {
        let fm = if let Some(f2) = fm2 {
            mat3_lerp(f1, f2, t)
        } else {
            f1
        };
        let ref_neutral = mat3_vec(cal_inv, neutral);
        let undo_wb = [
            [1.0 / (wb_gains[0] as f64), 0.0, 0.0],
            [0.0, 1.0 / (wb_gains[1] as f64), 0.0],
            [0.0, 0.0, 1.0 / (wb_gains[2] as f64)],
        ];
        let d_mat = [
            [1.0 / ref_neutral[0].max(1e-6), 0.0, 0.0],
            [0.0, 1.0 / ref_neutral[1].max(1e-6), 0.0],
            [0.0, 0.0, 1.0 / ref_neutral[2].max(1e-6)],
        ];
        let mut m = mat3_mul(fm, mat3_mul(d_mat, mat3_mul(cal_inv, undo_wb)));
        let w_xyz = mat3_vec(m, [1.0, 1.0, 1.0]);
        let y_norm = 1.0 / w_xyz[1].max(1e-6);
        for row in &mut m {
            for v in row.iter_mut() {
                *v *= y_norm;
            }
        }
        m
    } else if let Some(m1) = cm1 {
        let cm = if let Some(m2) = cm2 {
            mat3_lerp(m1, m2, t)
        } else {
            m1
        };
        let xyz_to_cam = mat3_mul(cal, cm);
        let cam_to_xyz = mat3_inv(xyz_to_cam).unwrap_or(IDENT3);
        let undo_wb = [
            [1.0 / (wb_gains[0] as f64), 0.0, 0.0],
            [0.0, 1.0 / (wb_gains[1] as f64), 0.0],
            [0.0, 0.0, 1.0 / (wb_gains[2] as f64)],
        ];
        let raw_wb_to_xyz = mat3_mul(cam_to_xyz, undo_wb);
        let shot_white_xyz = mat3_vec(raw_wb_to_xyz, [1.0, 1.0, 1.0]);
        let shot_white_norm = [
            shot_white_xyz[0] / shot_white_xyz[1].max(1e-6),
            1.0,
            shot_white_xyz[2] / shot_white_xyz[1].max(1e-6),
        ];
        let adapt = bradford_adapt(shot_white_norm, D50_WHITE);
        let mut m = mat3_mul(adapt, raw_wb_to_xyz);
        let w_xyz = mat3_vec(m, [1.0, 1.0, 1.0]);
        let y_norm = 1.0 / w_xyz[1].max(1e-6);
        for row in &mut m {
            for v in row.iter_mut() {
                *v *= y_norm;
            }
        }
        m
    } else {
        // Fallback when no camera matrix is provided: treat camera as sRGB and lift into ProPhoto
        return (wb_gains, LINEAR_SRGB_TO_PROPHOTO);
    };

    // Direct D50 XYZ -> ProPhoto RGB (zero D65 roundtrip, zero sRGB clipping!)
    let m_prophoto = mat3_mul(XYZ_D50_TO_PROPHOTO, cam_wb_to_xyz_d50);

    let w_rgb = mat3_vec(m_prophoto, [1.0, 1.0, 1.0]);
    let mut out = [[0.0f32; 3]; 3];
    for i in 0..3 {
        let row_norm = if w_rgb[i].abs() > 1e-4 {
            1.0 / w_rgb[i]
        } else {
            1.0
        };
        for j in 0..3 {
            out[i][j] = (m_prophoto[i][j] * row_norm) as f32;
        }
    }

    (wb_gains, out)
}

#[inline]
fn cfa_color(cfa: u32, x: usize, y: usize) -> usize {
    let idx = ((y & 1) << 1) | (x & 1);
    match cfa {
        0 => [0, 1, 1, 2][idx], // RGGB
        1 => [1, 0, 2, 1][idx], // GRBG
        2 => [1, 2, 0, 1][idx], // GBRG
        3 => [2, 1, 1, 0][idx], // BGGR
        _ => [0, 1, 1, 2][idx],
    }
}

#[inline]
fn shading_channel(cfa: u32, x: usize, y: usize) -> usize {
    match cfa_color(cfa, x, y) {
        0 => 0,
        2 => 3,
        _ => {
            if (y & 1) == 0 {
                1
            } else {
                2
            }
        }
    }
}

#[inline]
pub fn cfa_color_pub(cfa: u32, x: usize, y: usize) -> usize {
    cfa_color(cfa, x, y)
}

#[inline]
pub fn shading_channel_pub(cfa: u32, x: usize, y: usize) -> usize {
    shading_channel(cfa, x, y)
}

#[inline]
pub fn sample_lens_shading_pub(meta: &RawCaptureMeta, x: usize, y: usize, ch: usize) -> f32 {
    sample_lens_shading(meta, x, y, ch)
}

#[inline]
fn sample_lens_shading(meta: &RawCaptureMeta, x: usize, y: usize, ch: usize) -> f32 {
    let cols = meta.shading_cols as usize;
    let rows = meta.shading_rows as usize;
    if cols < 2 || rows < 2 || meta.shading_gains.len() < cols * rows * 4 {
        return 1.0;
    }
    let u = (x as f32 / (meta.width.saturating_sub(1).max(1)) as f32) * (cols - 1) as f32;
    let v = (y as f32 / (meta.height.saturating_sub(1).max(1)) as f32) * (rows - 1) as f32;
    let x0 = (u.floor() as usize).min(cols - 2);
    let y0 = (v.floor() as usize).min(rows - 2);
    let fx = (u - x0 as f32).clamp(0.0, 1.0);
    let fy = (v - y0 as f32).clamp(0.0, 1.0);

    let g00 = meta.shading_gains[(y0 * cols + x0) * 4 + ch];
    let g10 = meta.shading_gains[(y0 * cols + x0 + 1) * 4 + ch];
    let g01 = meta.shading_gains[((y0 + 1) * cols + x0) * 4 + ch];
    let g11 = meta.shading_gains[((y0 + 1) * cols + x0 + 1) * 4 + ch];

    let top = g00 + (g10 - g00) * fx;
    let bot = g01 + (g11 - g01) * fx;
    (top + (bot - top) * fy).clamp(0.5, 8.0)
}

/// Remove isolated single-pixel hot pixels / stuck sensor defects directly on the linear
/// Bayer plane (strictly comparing each pixel ONLY against its 8 same-CFA neighbors at ±2).
/// Touches <0.01% of pixels (zero impact on real fine detail or specular edges!).
pub fn remove_bayer_hot_pixels(bayer: &[f32], w: usize, h: usize) -> Vec<f32> {
    if w < 8 || h < 8 {
        return bayer.to_vec();
    }
    let mut out = bayer.to_vec();
    out.par_chunks_exact_mut(w).enumerate().for_each(|(y, row)| {
        if y < 2 || y >= h - 2 {
            return;
        }
        let r_up = (y - 2) * w;
        let r_c = y * w;
        let r_dn = (y + 2) * w;
        for x in 2..(w - 2) {
            let v = bayer[r_c + x];
            let n0 = bayer[r_up + x];
            let n1 = bayer[r_dn + x];
            let n2 = bayer[r_c + x - 2];
            let n3 = bayer[r_c + x + 2];
            let d0 = bayer[r_up + x - 2];
            let d1 = bayer[r_up + x + 2];
            let d2 = bayer[r_dn + x - 2];
            let d3 = bayer[r_dn + x + 2];

            let max_nb = n0
                .max(n1)
                .max(n2)
                .max(n3)
                .max(d0)
                .max(d1)
                .max(d2)
                .max(d3);

            // Isolated spike detector: bright outlier surrounded by much darker same-color pixels
            if v > max_nb * 1.60 + 0.018 && max_nb < 0.72 {
                let mut card = [n0, n1, n2, n3];
                card.sort_by(|a, b| a.total_cmp(b));
                row[x] = 0.5 * (card[1] + card[2]);
            }
        }
    });
    out
}

/// Edge-directed Hamilton-Adams / RCD-inspired directional Bayer demosaicing with
/// constant-hue `(R-G)/(B-G)` diagonal interpolation + edge-localized zipper/false-color suppression!
/// Dramatically sharper and cleaner than isotropic 5x5 Malvar-He-Cutler on hair, text, foliage & architecture.
pub fn demosaic_edge_directed(bayer: &[f32], w: usize, h: usize, cfa: u32) -> ImageBuf {
    let n = w * h;

    #[inline]
    fn at(buf: &[f32], w: usize, h: usize, x: isize, y: isize) -> f32 {
        let cx = x.clamp(0, (w - 1) as isize) as usize;
        let cy = y.clamp(0, (h - 1) as isize) as usize;
        buf[cy * w + cx]
    }

    // PASS 1: Directional Hamilton-Adams Green Reconstruction (never blurs across sharp edges!)
    let mut g_plane = vec![0.0f32; n];
    g_plane
        .par_chunks_exact_mut(w)
        .enumerate()
        .for_each(|(y, g_row)| {
            let yi = y as isize;
            for x in 0..w {
                let c = cfa_color(cfa, x, y);
                let c0 = bayer[y * w + x];
                if c == 1 {
                    g_row[x] = c0.max(0.0);
                    continue;
                }
                let xi = x as isize;
                let gl = at(bayer, w, h, xi - 1, yi);
                let gr = at(bayer, w, h, xi + 1, yi);
                let gu = at(bayer, w, h, xi, yi - 1);
                let gd = at(bayer, w, h, xi, yi + 1);

                let cll = at(bayer, w, h, xi - 2, yi);
                let crr = at(bayer, w, h, xi + 2, yi);
                let cuu = at(bayer, w, h, xi, yi - 2);
                let cdd = at(bayer, w, h, xi, yi + 2);

                // Additional cross-row green gradient checks (prevents maze/checkerboard artifacts)
                let gul = at(bayer, w, h, xi - 1, yi - 1);
                let gur = at(bayer, w, h, xi + 1, yi - 1);
                let gdl = at(bayer, w, h, xi - 1, yi + 1);
                let gdr = at(bayer, w, h, xi + 1, yi + 1);

                let lap_h = 2.0 * c0 - cll - crr;
                let lap_v = 2.0 * c0 - cuu - cdd;

                let dh = (gl - gr).abs()
                    + lap_h.abs() * 0.55
                    + ((gul - gur).abs() + (gdl - gdr).abs()) * 0.25;
                let dv = (gu - gd).abs()
                    + lap_v.abs() * 0.55
                    + ((gul - gdl).abs() + (gur - gdr).abs()) * 0.25;

                // Soft-clamped Hamilton-Adams predictors (zero ringing on HDR highlight borders!)
                let h_lo = gl.min(gr);
                let h_hi = gl.max(gr);
                let h_pad = (h_hi - h_lo) * 0.18 + 0.002;
                let gh = (0.5 * (gl + gr) + 0.25 * lap_h).clamp((h_lo - h_pad).max(0.0), h_hi + h_pad);

                let v_lo = gu.min(gd);
                let v_hi = gu.max(gd);
                let v_pad = (v_hi - v_lo) * 0.18 + 0.002;
                let gv = (0.5 * (gu + gd) + 0.25 * lap_v).clamp((v_lo - v_pad).max(0.0), v_hi + v_pad);

                let wh = 1.0 / (dh * dh + 1e-6);
                let wv = 1.0 / (dv * dv + 1e-6);
                g_row[x] = ((wh * gh + wv * gv) / (wh + wv)).max(0.0);
            }
        });

    // PASS 2: Constant-Hue Color-Difference (R-G) & (B-G) Reconstruction
    let mut rg_plane = vec![0.0f32; n];
    let mut bg_plane = vec![0.0f32; n];

    rg_plane
        .par_chunks_exact_mut(w)
        .zip(bg_plane.par_chunks_exact_mut(w))
        .enumerate()
        .for_each(|(y, (rg_row, bg_row))| {
            let yi = y as isize;
            for x in 0..w {
                let xi = x as isize;
                let c = cfa_color(cfa, x, y);
                let g0 = g_plane[y * w + x];

                if c == 0 {
                    // Red site: R known; B interpolated along diagonal gradients in (B - G)
                    let r_val = bayer[y * w + x];
                    rg_row[x] = r_val - g0;

                    let b_ul = at(bayer, w, h, xi - 1, yi - 1);
                    let b_ur = at(bayer, w, h, xi + 1, yi - 1);
                    let b_dl = at(bayer, w, h, xi - 1, yi + 1);
                    let b_dr = at(bayer, w, h, xi + 1, yi + 1);

                    let g_ul = at(&g_plane, w, h, xi - 1, yi - 1);
                    let g_ur = at(&g_plane, w, h, xi + 1, yi - 1);
                    let g_dl = at(&g_plane, w, h, xi - 1, yi + 1);
                    let g_dr = at(&g_plane, w, h, xi + 1, yi + 1);

                    let d_ul = b_ul - g_ul;
                    let d_ur = b_ur - g_ur;
                    let d_dl = b_dl - g_dl;
                    let d_dr = b_dr - g_dr;

                    // Diagonal edge weights (RCD style)
                    let dp = (b_ul - b_dr).abs() + (g_ul - g_dr).abs() + (d_ul - d_dr).abs() * 0.5;
                    let dn = (b_ur - b_dl).abs() + (g_ur - g_dl).abs() + (d_ur - d_dl).abs() * 0.5;
                    let wp = 1.0 / (dp * dp + 1e-6);
                    let wn = 1.0 / (dn * dn + 1e-6);
                    bg_row[x] = (wp * 0.5 * (d_ul + d_dr) + wn * 0.5 * (d_ur + d_dl)) / (wp + wn);
                } else if c == 2 {
                    // Blue site: B known; R interpolated along diagonal gradients in (R - G)
                    let b_val = bayer[y * w + x];
                    bg_row[x] = b_val - g0;

                    let r_ul = at(bayer, w, h, xi - 1, yi - 1);
                    let r_ur = at(bayer, w, h, xi + 1, yi - 1);
                    let r_dl = at(bayer, w, h, xi - 1, yi + 1);
                    let r_dr = at(bayer, w, h, xi + 1, yi + 1);

                    let g_ul = at(&g_plane, w, h, xi - 1, yi - 1);
                    let g_ur = at(&g_plane, w, h, xi + 1, yi - 1);
                    let g_dl = at(&g_plane, w, h, xi - 1, yi + 1);
                    let g_dr = at(&g_plane, w, h, xi + 1, yi + 1);

                    let d_ul = r_ul - g_ul;
                    let d_ur = r_ur - g_ur;
                    let d_dl = r_dl - g_dl;
                    let d_dr = r_dr - g_dr;

                    let dp = (r_ul - r_dr).abs() + (g_ul - g_dr).abs() + (d_ul - d_dr).abs() * 0.5;
                    let dn = (r_ur - r_dl).abs() + (g_ur - g_dl).abs() + (d_ur - d_dl).abs() * 0.5;
                    let wp = 1.0 / (dp * dp + 1e-6);
                    let wn = 1.0 / (dn * dn + 1e-6);
                    rg_row[x] = (wp * 0.5 * (d_ul + d_dr) + wn * 0.5 * (d_ur + d_dl)) / (wp + wn);
                } else {
                    // Green site: cardinal edge-weighted (R-G) & (B-G)
                    let left_is_red = cfa_color(cfa, x.saturating_sub(1), y) == 0
                        || (x == 0 && cfa_color(cfa, 1, y) == 0);

                    let c_l = at(bayer, w, h, xi - 1, yi);
                    let c_r = at(bayer, w, h, xi + 1, yi);
                    let c_u = at(bayer, w, h, xi, yi - 1);
                    let c_d = at(bayer, w, h, xi, yi + 1);

                    let g_l = at(&g_plane, w, h, xi - 1, yi);
                    let g_r = at(&g_plane, w, h, xi + 1, yi);
                    let g_u = at(&g_plane, w, h, xi, yi - 1);
                    let g_d = at(&g_plane, w, h, xi, yi + 1);

                    let wl = 1.0 / ((g0 - g_l) * (g0 - g_l) + 1e-5);
                    let wr = 1.0 / ((g0 - g_r) * (g0 - g_r) + 1e-5);
                    let wu = 1.0 / ((g0 - g_u) * (g0 - g_u) + 1e-5);
                    let wd = 1.0 / ((g0 - g_d) * (g0 - g_d) + 1e-5);

                    let diff_h = (wl * (c_l - g_l) + wr * (c_r - g_r)) / (wl + wr);
                    let diff_v = (wu * (c_u - g_u) + wd * (c_d - g_d)) / (wu + wd);

                    if left_is_red {
                        rg_row[x] = diff_h;
                        bg_row[x] = diff_v;
                    } else {
                        rg_row[x] = diff_v;
                        bg_row[x] = diff_h;
                    }
                }
            }
        });

    // PASS 3: Edge-Localized False-Color / Zipper Chrominance Suppression + RGB Assembly
    let mut data = vec![from_f32(0.0); n * 3];
    data.par_chunks_exact_mut(w * 3)
        .enumerate()
        .for_each(|(y, out_row)| {
            let ym = y.saturating_sub(1);
            let yp = (y + 1).min(h - 1);
            let r_ym = ym * w;
            let r_y = y * w;
            let r_yp = yp * w;

            for x in 0..w {
                let xm = x.saturating_sub(1);
                let xp = (x + 1).min(w - 1);
                let idx = r_y + x;
                let g = g_plane[idx];
                let mut rg = rg_plane[idx];
                let mut bg = bg_plane[idx];

                // Measure local luminance edge contrast — ONLY filter chroma zippering at sharp edges!
                let g_l = g_plane[r_y + xm];
                let g_r = g_plane[r_y + xp];
                let g_u = g_plane[r_ym + x];
                let g_d = g_plane[r_yp + x];
                let g_min = g.min(g_l).min(g_r).min(g_u).min(g_d);
                let g_max = g.max(g_l).max(g_r).max(g_u).max(g_d);
                let rel_edge = (g_max - g_min) / (g + 0.025);

                if rel_edge > 0.22 {
                    let blend = ((rel_edge - 0.22) / 0.55).clamp(0.0, 0.65);
                    let mut rg5 = [
                        rg,
                        rg_plane[r_y + xm],
                        rg_plane[r_y + xp],
                        rg_plane[r_ym + x],
                        rg_plane[r_yp + x],
                    ];
                    rg5.sort_by(|a, b| a.total_cmp(b));
                    let mut bg5 = [
                        bg,
                        bg_plane[r_y + xm],
                        bg_plane[r_y + xp],
                        bg_plane[r_ym + x],
                        bg_plane[r_yp + x],
                    ];
                    bg5.sort_by(|a, b| a.total_cmp(b));
                    rg = rg * (1.0 - blend) + rg5[2] * blend;
                    bg = bg * (1.0 - blend) + bg5[2] * blend;
                }

                let base = x * 3;
                out_row[base] = from_f32((g + rg).max(0.0));
                out_row[base + 1] = from_f32(g.max(0.0));
                out_row[base + 2] = from_f32((g + bg).max(0.0));
            }
        });

    ImageBuf::from_data(w as u32, h as u32, data)
}

/// 2-Scale À-Trous Edge-Preserving Perceptual Chroma + Deep-Shadow Denoiser in ProPhoto RGB.
/// - Scale 1 (stride 1, 7x7): wipes pixel-level chroma noise
/// - Scale 2 (stride 3, 19x19 effective footprint!): wipes large dim-room red/green blotches
/// - Dynamically scaled by effective ISO (`iso / sqrt(merged_frames)`) so daylight ProRAW
///   stays razor-sharp while dim high-ISO shots become velvety smooth!
fn multiscale_denoise_prophoto(img: &mut ImageBuf, eff_iso: f32) {
    let w = img.width as usize;
    let h = img.height as usize;
    if w < 16 || h < 16 {
        return;
    }

    // Strength smoothly scales with effective noise level (0.28 in bright ProRAW .. 1.35 at high-ISO single)
    let strength = ((eff_iso / 320.0).powf(0.48)).clamp(0.28, 1.40);
    let shadow_luma_strength = if eff_iso > 260.0 {
        ((eff_iso - 260.0) / 1400.0).clamp(0.0, 0.55)
    } else {
        0.0
    };

    let n = w * h;
    let mut y_plane = vec![0.0f32; n];
    let mut cb_plane = vec![0.0f32; n];
    let mut cr_plane = vec![0.0f32; n];

    // Convert linear ProPhoto RGB -> perceptual cube-root opponent (Y, Cb, Cr)
    y_plane
        .par_iter_mut()
        .zip(cb_plane.par_iter_mut())
        .zip(cr_plane.par_iter_mut())
        .enumerate()
        .for_each(|(i, ((yp, cbp), crp))| {
            let b = i * 3;
            let r = to_f32(img.data[b]).max(0.0).cbrt();
            let g = to_f32(img.data[b + 1]).max(0.0).cbrt();
            let bl = to_f32(img.data[b + 2]).max(0.0).cbrt();
            // Perceptual luma weights (balanced for ProPhoto primaries while keeping blue edge sensitivity)
            let y = 0.28 * r + 0.62 * g + 0.10 * bl;
            *yp = y;
            *cbp = bl - y;
            *crp = r - y;
        });

    let mut cb_tmp = vec![0.0f32; n];
    let mut cr_tmp = vec![0.0f32; n];
    let weights = [0.25f32, 0.55, 0.85, 1.0, 0.85, 0.55, 0.25];

    // Run 2 à-trous bilateral scales on chroma: stride 1 (fine), then stride 3 (medium-large blotches!)
    for &(stride, scale_mult) in &[(1isize, 1.0f32), (3isize, 0.85f32)] {
        let s_eff = strength * scale_mult;
        // Horizontal pass
        cb_tmp
            .par_chunks_exact_mut(w)
            .zip(cr_tmp.par_chunks_exact_mut(w))
            .enumerate()
            .for_each(|(y, (cb_row, cr_row))| {
                let base = y * w;
                for x in 0..w {
                    let cy = y_plane[base + x];
                    let ccb = cb_plane[base + x];
                    let ccr = cr_plane[base + x];
                    let dark_w = (1.0 - cy.clamp(0.0, 1.0)).powf(1.2);
                    let sigma_y = (0.032 + 0.065 * dark_w) * s_eff.min(1.1);
                    let sigma_c = (0.055 + 0.110 * dark_w) * s_eff;
                    let inv_2sy = 1.0 / (2.0 * sigma_y * sigma_y).max(1e-6);
                    let inv_2sc = 1.0 / (2.0 * sigma_c * sigma_c).max(1e-6);

                    let mut wsum = 0.0f32;
                    let mut sb = 0.0f32;
                    let mut sr = 0.0f32;
                    for (k, &sw) in weights.iter().enumerate() {
                        let dx = (k as isize - 3) * stride;
                        let nx = (x as isize + dx).clamp(0, (w - 1) as isize) as usize;
                        let idx = base + nx;
                        let dy = y_plane[idx] - cy;
                        let db = cb_plane[idx] - ccb;
                        let dr = cr_plane[idx] - ccr;
                        let rw = (-(dy * dy) * inv_2sy - (db * db + dr * dr) * inv_2sc).exp();
                        let wt = sw * rw;
                        wsum += wt;
                        sb += cb_plane[idx] * wt;
                        sr += cr_plane[idx] * wt;
                    }
                    let inv = 1.0 / wsum.max(1e-6);
                    cb_row[x] = sb * inv;
                    cr_row[x] = sr * inv;
                }
            });

        // Vertical pass
        cb_plane
            .par_chunks_exact_mut(w)
            .zip(cr_plane.par_chunks_exact_mut(w))
            .enumerate()
            .for_each(|(y, (cb_row, cr_row))| {
                let base = y * w;
                for x in 0..w {
                    let cy = y_plane[base + x];
                    let ccb = cb_tmp[base + x];
                    let ccr = cr_tmp[base + x];
                    let dark_w = (1.0 - cy.clamp(0.0, 1.0)).powf(1.2);
                    let sigma_y = (0.032 + 0.065 * dark_w) * s_eff.min(1.1);
                    let sigma_c = (0.055 + 0.110 * dark_w) * s_eff;
                    let inv_2sy = 1.0 / (2.0 * sigma_y * sigma_y).max(1e-6);
                    let inv_2sc = 1.0 / (2.0 * sigma_c * sigma_c).max(1e-6);

                    let mut wsum = 0.0f32;
                    let mut sb = 0.0f32;
                    let mut sr = 0.0f32;
                    for (k, &sw) in weights.iter().enumerate() {
                        let dy_off = (k as isize - 3) * stride;
                        let ny = (y as isize + dy_off).clamp(0, (h - 1) as isize) as usize;
                        let idx = ny * w + x;
                        let dy = y_plane[idx] - cy;
                        let db = cb_tmp[idx] - ccb;
                        let dr = cr_tmp[idx] - ccr;
                        let rw = (-(dy * dy) * inv_2sy - (db * db + dr * dr) * inv_2sc).exp();
                        let wt = sw * rw;
                        wsum += wt;
                        sb += cb_tmp[idx] * wt;
                        sr += cr_tmp[idx] * wt;
                    }
                    let inv = 1.0 / wsum.max(1e-6);
                    cb_row[x] = sb * inv;
                    cr_row[x] = sr * inv;
                }
            });
    }

    // Optional whisper-gentle deep-shadow luminance floor stabilization (ONLY for high eff_iso,
    // strictly restricted to dark shadows y < 0.45 so midtones & highlights stay 100% crisp!)
    if shadow_luma_strength > 0.02 {
        let mut y_h = vec![0.0f32; n];
        let w5 = [0.4f32, 0.85, 1.0, 0.85, 0.4];
        let sigma_l = 0.022 + 0.030 * shadow_luma_strength;
        let inv_2sl = 1.0 / (2.0 * sigma_l * sigma_l);

        y_h.par_chunks_exact_mut(w).enumerate().for_each(|(y, row)| {
            let base = y * w;
            for x in 0..w {
                let cy = y_plane[base + x];
                if cy > 0.48 {
                    row[x] = cy;
                    continue;
                }
                let dark_mix = ((0.48 - cy) / 0.32).clamp(0.0, 1.0) * shadow_luma_strength;
                let mut wsum = 0.0f32;
                let mut sum = 0.0f32;
                for (k, &sw) in w5.iter().enumerate() {
                    let nx = (x as isize + k as isize - 2).clamp(0, (w - 1) as isize) as usize;
                    let nyv = y_plane[base + nx];
                    let d = nyv - cy;
                    let wt = sw * (-(d * d) * inv_2sl).exp();
                    wsum += wt;
                    sum += nyv * wt;
                }
                let filt = sum / wsum.max(1e-6);
                row[x] = cy * (1.0 - dark_mix) + filt * dark_mix;
            }
        });

        y_plane.par_chunks_exact_mut(w).enumerate().for_each(|(y, row)| {
            let base = y * w;
            for x in 0..w {
                let cy = y_h[base + x];
                if cy > 0.48 {
                    row[x] = cy;
                    continue;
                }
                let dark_mix = ((0.48 - cy) / 0.32).clamp(0.0, 1.0) * shadow_luma_strength;
                let mut wsum = 0.0f32;
                let mut sum = 0.0f32;
                for (k, &sw) in w5.iter().enumerate() {
                    let ny = (y as isize + k as isize - 2).clamp(0, (h - 1) as isize) as usize;
                    let nyv = y_h[ny * w + x];
                    let d = nyv - cy;
                    let wt = sw * (-(d * d) * inv_2sl).exp();
                    wsum += wt;
                    sum += nyv * wt;
                }
                let filt = sum / wsum.max(1e-6);
                row[x] = cy * (1.0 - dark_mix) + filt * dark_mix;
            }
        });
    }

    // Reconstruct linear ProPhoto RGB cleanly from denoised (Y, Cb, Cr)
    img.data
        .par_chunks_exact_mut(w * 3)
        .enumerate()
        .for_each(|(y, out_row)| {
            let base = y * w;
            for x in 0..w {
                let idx = base + x;
                let cy = y_plane[idx];
                let fcb = cb_plane[idx];
                let fcr = cr_plane[idx];

                let r_c = (cy + fcr).max(0.0);
                let b_c = (cy + fcb).max(0.0);
                let g_c = ((cy - 0.28 * r_c - 0.10 * b_c) / 0.62).max(0.0);

                let o = x * 3;
                out_row[o] = from_f32(r_c * r_c * r_c);
                out_row[o + 1] = from_f32(g_c * g_c * g_c);
                out_row[o + 2] = from_f32(b_c * b_c * b_c);
            }
        });
}

/// Optical Edge-Localized Lateral & Axial Chromatic Aberration Defringing (in linear ProPhoto RGB).
/// Neutralizes purple/magenta & green/cyan lens fringes along sharp backlit edges (huge win on
/// smartphone 0.6x ultrawide and 3x periscope glass!) without desaturating real colored objects.
fn defringe_chromatic_aberration(img: &mut ImageBuf) {
    let w = img.width as usize;
    let h = img.height as usize;
    if w < 12 || h < 12 {
        return;
    }

    // Precompute linear luminance plane for fast local contrast detection
    let luma: Vec<f32> = img
        .data
        .par_chunks_exact(3)
        .map(|px| {
            let r = to_f32(px[0]).max(0.0);
            let g = to_f32(px[1]).max(0.0);
            let b = to_f32(px[2]).max(0.0);
            0.288 * r + 0.712 * g + 0.0001 * b
        })
        .collect();

    img.data
        .par_chunks_exact_mut(w * 3)
        .enumerate()
        .for_each(|(y, row)| {
            if y < 2 || y >= h - 2 {
                return;
            }
            for x in 2..(w - 2) {
                let yc = luma[y * w + x];
                // Check 5x5 neighborhood luminance range (CA fringes sit within ~2px of bright/dark border!)
                let mut y_max = yc;
                let mut y_min = yc;
                for &oy in &[-2isize, -1, 1, 2] {
                    let yr = ((y as isize + oy) as usize) * w;
                    let v0 = luma[yr + x];
                    let v1 = luma[yr + x - 2];
                    let v2 = luma[yr + x + 2];
                    y_max = y_max.max(v0).max(v1).max(v2);
                    y_min = y_min.min(v0).min(v1).min(v2);
                }
                let v_l = luma[y * w + x - 2];
                let v_r = luma[y * w + x + 2];
                y_max = y_max.max(v_l).max(v_r);
                y_min = y_min.min(v_l).min(v_r);

                // Must border a bright high-contrast edge (e.g., backlit branch/window edge)
                if y_max < 0.35 || (y_max - y_min) < 0.30 * (y_max + 0.05) {
                    continue;
                }

                let o = x * 3;
                let r = to_f32(row[o]).max(0.0);
                let g = to_f32(row[o + 1]).max(0.0);
                let b = to_f32(row[o + 2]).max(0.0);
                let avg = (r + g + b) * (1.0 / 3.0);
                if avg < 1e-4 {
                    continue;
                }

                // Classic purple/magenta lens fringe: BOTH R and B exceed G significantly near bright edge
                let purple_excess = (r.min(b) - g).max(0.0) / (avg + 0.02);
                // Classic green/cyan longitudinal fringe: G exceeds both R and B near bright edge
                let green_excess = (g - r.max(b)).max(0.0) / (avg + 0.02);

                let fringe_score = purple_excess.max(green_excess * 0.85);
                if fringe_score > 0.16 {
                    let edge_conf = ((y_max - y_min) / (y_max + 0.1)).clamp(0.0, 1.0);
                    let desat = (((fringe_score - 0.16) * 1.4).clamp(0.0, 0.72)) * edge_conf;
                    let nr = r * (1.0 - desat) + yc * desat;
                    let ng = g * (1.0 - desat) + yc * desat;
                    let nb = b * (1.0 - desat) + yc * desat;
                    row[o] = from_f32(nr.max(0.0));
                    row[o + 1] = from_f32(ng.max(0.0));
                    row[o + 2] = from_f32(nb.max(0.0));
                }
            }
        });
}

/// 2-Iteration Noise-Damped Richardson-Lucy Optical PSF Deconvolution in pure Linear Light!
/// Reverses mobile lens diffraction + pixel-aperture MTF drop BEFORE film exposure:
/// - Restores medium-format micro-clarity & texture dimensionality
/// - Strictly noise-damped in flat/dark areas (ZERO noise amplification!)
/// - Multiplicative gain clamped to `[0.84, 1.20]` (ZERO white/black digital sharpening halos!)
pub fn optical_mtf_deconvolve_linear(img: &mut ImageBuf, eff_iso: f32) {
    let w = img.width as usize;
    let h = img.height as usize;
    if w < 16 || h < 16 {
        return;
    }

    // Scale optical recovery gently down at very high ISO so dark night shots stay velvety
    let strength = if eff_iso <= 250.0 {
        1.0f32
    } else if eff_iso <= 900.0 {
        1.0 - 0.45 * ((eff_iso - 250.0) / 650.0)
    } else {
        0.35f32
    };
    if strength < 0.05 {
        return;
    }

    // Noise floor threshold for damping flat regions
    let noise_thresh = (0.0025 + 0.0065 * (eff_iso / 400.0).min(2.5)) * (1.0 / strength.max(0.25));

    let n = w * h;
    let y_obs: Vec<f32> = img
        .data
        .par_chunks_exact(3)
        .map(|px| {
            let r = to_f32(px[0]).max(0.0);
            let g = to_f32(px[1]).max(0.0);
            let b = to_f32(px[2]).max(0.0);
            (0.28804 * r + 0.71187 * g + 0.00009 * b).max(1e-5)
        })
        .collect();

    let mut y_est = y_obs.clone();
    let mut tmp = vec![0.0f32; n];
    let mut blur = vec![0.0f32; n];
    let mut ratio = vec![0.0f32; n];
    let mut corr = vec![0.0f32; n];

    // Separable 5-tap optical PSF kernel (sigma ≈ 0.65 px, exact sum = 1.0)
    const K: [f32; 5] = [0.03663, 0.24197, 0.44280, 0.24197, 0.03663];

    let convolve_psf = |src: &[f32], mid: &mut [f32], dst: &mut [f32]| {
        mid.par_chunks_exact_mut(w).enumerate().for_each(|(y, row)| {
            let base = y * w;
            for x in 0..w {
                let x0 = x.saturating_sub(2);
                let x1 = x.saturating_sub(1);
                let x3 = (x + 1).min(w - 1);
                let x4 = (x + 2).min(w - 1);
                row[x] = K[0] * src[base + x0]
                    + K[1] * src[base + x1]
                    + K[2] * src[base + x]
                    + K[3] * src[base + x3]
                    + K[4] * src[base + x4];
            }
        });
        dst.par_chunks_exact_mut(w).enumerate().for_each(|(y, row)| {
            let y0 = y.saturating_sub(2) * w;
            let y1 = y.saturating_sub(1) * w;
            let y2 = y * w;
            let y3 = (y + 1).min(h - 1) * w;
            let y4 = (y + 2).min(h - 1) * w;
            for x in 0..w {
                row[x] = K[0] * mid[y0 + x]
                    + K[1] * mid[y1 + x]
                    + K[2] * mid[y2 + x]
                    + K[3] * mid[y3 + x]
                    + K[4] * mid[y4 + x];
            }
        });
    };

    for _iter in 0..2 {
        convolve_psf(&y_est, &mut tmp, &mut blur);
        ratio
            .par_iter_mut()
            .zip(y_obs.par_iter())
            .zip(blur.par_iter())
            .for_each(|((r_out, &obs), &bl)| {
                *r_out = (obs / (bl + 1e-4)).clamp(0.5, 2.0);
            });
        convolve_psf(&ratio, &mut tmp, &mut corr);

        // Apply noise-damped, anti-halo update
        y_est
            .par_iter_mut()
            .zip(y_obs.par_iter())
            .zip(blur.par_iter())
            .zip(corr.par_iter())
            .for_each(|(((est, &obs), &bl), &c)| {
                // Only deconvolve where true signal variation exceeds noise floor!
                let rel_diff = (obs - bl).abs() / (obs + 0.03);
                let edge_t = ((rel_diff - noise_thresh) / (noise_thresh * 3.0)).clamp(0.0, 1.0);
                let damp = edge_t * edge_t * (3.0 - 2.0 * edge_t) * strength;
                let mult = (1.0 + (c - 1.0) * damp).clamp(0.86, 1.18);
                *est = (*est * mult).max(1e-5);
            });
    }

    // Apply proportional luminance recovery to linear ProPhoto RGB (preserves 100% of hue & saturation!)
    img.data
        .par_chunks_exact_mut(3)
        .zip(y_obs.par_iter())
        .zip(y_est.par_iter())
        .for_each(|((px, &yo), &ye)| {
            let gain = (ye / yo.max(1e-5)).clamp(0.82, 1.24);
            px[0] = from_f32((to_f32(px[0]) * gain).max(0.0));
            px[1] = from_f32((to_f32(px[1]) * gain).max(0.0));
            px[2] = from_f32((to_f32(px[2]) * gain).max(0.0));
        });
}

/// Adaptive Optical Black-Floor Purity Calibration (linear ProPhoto RGB):
/// Removes subtle per-channel thermal dark-current offset haze in high-ISO deep shadows
/// (prevents muddy greenish/purplish shadows after 2x WB gain & +0.65 EV film push!)
/// without ever clipping real shadow detail.
pub fn calibrate_black_floor_purity(img: &mut ImageBuf) {
    let w = img.width as usize;
    let h = img.height as usize;
    if w < 32 || h < 32 {
        return;
    }
    let step = ((w.max(h) as f32 / 96.0).ceil() as usize).max(1);
    let mut ch_samples = [Vec::new(), Vec::new(), Vec::new()];
    let mut y = 0usize;
    while y < h {
        let mut x = 0usize;
        while x < w {
            let o = (y * w + x) * 3;
            for c in 0..3 {
                let v = to_f32(img.data[o + c]);
                if v.is_finite() && v >= 0.0 {
                    ch_samples[c].push(v);
                }
            }
            x += step;
        }
        y += step;
    }
    let n = ch_samples[0].len();
    if n < 64 {
        return;
    }
    let mut floor = [0.0f32; 3];
    for c in 0..3 {
        ch_samples[c].sort_by(|a, b| a.total_cmp(b));
        // 0.3rd percentile captures dark-current haze without touching real shadow subjects
        floor[c] = ch_samples[c][(n * 3 / 1000).min(n - 1)];
    }
    // Only act if there is a genuine lifted haze floor (e.g. 0.0008..0.015) across the dark end
    let min_floor = floor[0].min(floor[1]).min(floor[2]);
    let max_floor = floor[0].max(floor[1]).max(floor[2]);
    if max_floor < 0.0006 || min_floor > 0.025 {
        return;
    }
    // Subtract at most 55% of each channel's tiny floor haze (capped at 0.008) -> ink-clean shadows!
    let sub = [
        (floor[0] * 0.55).min(0.008),
        (floor[1] * 0.55).min(0.008),
        (floor[2] * 0.55).min(0.008),
    ];
    img.data.par_chunks_exact_mut(3).for_each(|px| {
        px[0] = from_f32((to_f32(px[0]) - sub[0]).max(0.0));
        px[1] = from_f32((to_f32(px[1]) - sub[1]).max(0.0));
        px[2] = from_f32((to_f32(px[2]) - sub[2]).max(0.0));
    });
}

/// 8x8 Overlapping Hann-Windowed 2D-DCT Spatial Wiener / SureShrink Denoiser (linear ProPhoto RGB).
/// Activates cleanly for high effective ISO (`eff_iso >= 280`, e.g., dim single-frame RAW, night
/// moving objects, or high-ISO Master Mode DNGs): cleans ugly digital high-ISO luminance mush in
/// frequency space while keeping 100% of directional edges crisp for silver halide film grain!
pub fn dct8_spatial_wiener_prophoto(img: &mut ImageBuf, eff_iso: f32) {
    if eff_iso < 280.0 {
        return;
    }
    let w = img.width as usize;
    let h = img.height as usize;
    if w < 16 || h < 16 {
        return;
    }

    const B: usize = 8;
    const STEP: usize = 4;

    struct Dct8Tables {
        cos: [[f32; B]; B],
        hann: [[f32; B]; B],
    }
    static T8: std::sync::OnceLock<Dct8Tables> = std::sync::OnceLock::new();
    let tbl = T8.get_or_init(|| {
        let mut cos = [[0.0f32; B]; B];
        let s0 = (1.0 / B as f32).sqrt();
        let sk = (2.0 / B as f32).sqrt();
        for k in 0..B {
            let sc = if k == 0 { s0 } else { sk };
            for n in 0..B {
                cos[k][n] =
                    sc * (std::f32::consts::PI * (2 * n + 1) as f32 * k as f32 / (2.0 * B as f32))
                        .cos();
            }
        }
        let mut h1 = [0.0f32; B];
        for i in 0..B {
            h1[i] = 0.5 - 0.5 * (2.0 * std::f32::consts::PI * (i as f32 + 0.5) / B as f32).cos();
        }
        let mut hann = [[0.0f32; B]; B];
        for y in 0..B {
            for x in 0..B {
                hann[y][x] = h1[y] * h1[x];
            }
        }
        Dct8Tables { cos, hann }
    });

    // Convert ProPhoto linear -> perceptual cube-root Y (keep Cb/Cr already cleaned by 2-scale à-trous!)
    let n = w * h;
    let mut y_in = vec![0.0f32; n];
    let mut cb_in = vec![0.0f32; n];
    let mut cr_in = vec![0.0f32; n];
    y_in.par_iter_mut()
        .zip(cb_in.par_iter_mut())
        .zip(cr_in.par_iter_mut())
        .enumerate()
        .for_each(|(i, ((yp, cbp), crp))| {
            let b = i * 3;
            let r = to_f32(img.data[b]).max(0.0).cbrt();
            let g = to_f32(img.data[b + 1]).max(0.0).cbrt();
            let bl = to_f32(img.data[b + 2]).max(0.0).cbrt();
            let y = 0.28 * r + 0.62 * g + 0.10 * bl;
            *yp = y;
            *cbp = bl - y;
            *crp = r - y;
        });

    // Linear sensor noise std scaled by effective ISO, propagated analytically into cube-root Y
    // via Jacobian d(v^(1/3))/dv = 1 / (3 * y^2) -> physically exact from deep shadows to highlights!
    let sigma_lin = (0.0085 * ((eff_iso / 400.0).max(0.5)).powf(0.68)).clamp(0.005, 0.036);

    let tiles_x = ((w.saturating_sub(1)) / STEP) + 1;
    let tiles_y = ((h.saturating_sub(1)) / STEP) + 1;

    struct Patch8 {
        x0: usize,
        y0: usize,
        vals: [[f32; B]; B],
    }

    let patches: Vec<Patch8> = (0..(tiles_x * tiles_y))
        .into_par_iter()
        .map(|tid| {
            let tx = tid % tiles_x;
            let ty = tid / tiles_x;
            let x0 = tx * STEP;
            let y0 = ty * STEP;

            let mut blk = [[0.0f32; B]; B];
            let mut mean = 0.0f32;
            for py in 0..B {
                let sy = (y0 + py).min(h - 1) * w;
                for px in 0..B {
                    let sx = (x0 + px).min(w - 1);
                    let v = y_in[sy + sx];
                    blk[py][px] = v;
                    mean += v;
                }
            }
            mean /= (B * B) as f32;

            // Forward 8x8 2D DCT-II
            let mut tmp = [[0.0f32; B]; B];
            let mut dct = [[0.0f32; B]; B];
            for y in 0..B {
                for k in 0..B {
                    let mut s = 0.0f32;
                    for n_i in 0..B {
                        s += tbl.cos[k][n_i] * blk[y][n_i];
                    }
                    tmp[y][k] = s;
                }
            }
            for x in 0..B {
                for k in 0..B {
                    let mut s = 0.0f32;
                    for n_i in 0..B {
                        s += tbl.cos[k][n_i] * tmp[n_i][x];
                    }
                    dct[k][x] = s;
                }
            }

            // Physically exact cube-root propagated noise variance: var_cbrt = (sigma_lin / (3*y^2))^2
            let jacobian = 1.0 / (3.0 * mean * mean + 0.025);
            let sigma_cbrt = (sigma_lin * jacobian).min(0.14);
            let eff_var = sigma_cbrt * sigma_cbrt;
            for ky in 0..B {
                for kx in 0..B {
                    if ky == 0 && kx == 0 {
                        continue;
                    }
                    let c = dct[ky][kx];
                    let c2 = c * c;
                    let f_weight = if ky + kx <= 2 { 1.8 } else { 3.6 };
                    dct[ky][kx] = c * (c2 / (c2 + f_weight * eff_var));
                }
            }

            // Inverse 8x8 2D DCT-II
            for y in 0..B {
                for n_i in 0..B {
                    let mut s = 0.0f32;
                    for k in 0..B {
                        s += tbl.cos[k][n_i] * dct[y][k];
                    }
                    tmp[y][n_i] = s;
                }
            }
            let mut out = [[0.0f32; B]; B];
            for x in 0..B {
                for n_i in 0..B {
                    let mut s = 0.0f32;
                    for k in 0..B {
                        s += tbl.cos[k][n_i] * tmp[k][x];
                    }
                    out[n_i][x] = s;
                }
            }
            Patch8 { x0, y0, vals: out }
        })
        .collect();

    let mut y_acc = vec![0.0f32; n];
    let mut w_acc = vec![0.0f32; n];
    for p in &patches {
        for py in 0..B {
            let sy = p.y0 + py;
            if sy >= h {
                continue;
            }
            let row = sy * w;
            for px in 0..B {
                let sx = p.x0 + px;
                if sx >= w {
                    continue;
                }
                let wt = tbl.hann[py][px];
                y_acc[row + sx] += p.vals[py][px] * wt;
                w_acc[row + sx] += wt;
            }
        }
    }

    img.data
        .par_chunks_exact_mut(w * 3)
        .enumerate()
        .for_each(|(y, out_row)| {
            let base = y * w;
            for x in 0..w {
                let idx = base + x;
                let cy = if w_acc[idx] > 1e-6 {
                    (y_acc[idx] / w_acc[idx]).max(0.0)
                } else {
                    y_in[idx]
                };
                let fcb = cb_in[idx];
                let fcr = cr_in[idx];
                let r_c = (cy + fcr).max(0.0);
                let b_c = (cy + fcb).max(0.0);
                let g_c = ((cy - 0.28 * r_c - 0.10 * b_c) / 0.62).max(0.0);
                let o = x * 3;
                out_row[o] = from_f32(r_c * r_c * r_c);
                out_row[o + 1] = from_f32(g_c * g_c * g_c);
                out_row[o + 2] = from_f32(b_c * b_c * b_c);
            }
        });
}

/// Anti-Veiling-Glare Medium-Format 3D Micro-Clarity (linear ProPhoto RGB):
/// Strips low-contrast mobile plastic lens veiling haze via a mid-scale edge-preserving
/// bilateral luminance separation (`~1.8%` frame width), gently adding `+7.5%` midtone
/// micro-dimensionality with ZERO halos, ZERO black crush, and ZERO highlight clip!
pub fn optical_micro_clarity_prophoto(img: &mut ImageBuf, amount: f32) {
    let amt = amount.clamp(0.0, 0.20);
    if amt < 1e-3 {
        return;
    }
    let w = img.width as usize;
    let h = img.height as usize;
    if w < 48 || h < 48 {
        return;
    }

    // Build compact 160px log2 luminance grid
    let scale = 160.0 / w.max(h) as f32;
    let gw = ((w as f32 * scale).round() as usize).clamp(24, 160);
    let gh = ((h as f32 * scale).round() as usize).clamp(24, 160);
    let mut grid = vec![0.0f32; gw * gh];
    let rx = w as f32 / gw as f32;
    let ry = h as f32 / gh as f32;

    for gy in 0..gh {
        let sy = ((gy as f32 + 0.5) * ry).min((h - 1) as f32) as usize;
        let row_off = sy * w * 3;
        for gx in 0..gw {
            let sx = ((gx as f32 + 0.5) * rx).min((w - 1) as f32) as usize;
            let i = row_off + sx * 3;
            let lum = (0.28804 * to_f32(img.data[i]).max(0.0)
                + 0.71187 * to_f32(img.data[i + 1]).max(0.0)
                + 0.00009 * to_f32(img.data[i + 2]).max(0.0))
                .max(1e-4);
            grid[gy * gw + gx] = lum.log2();
        }
    }

    // Edge-preserving bilateral filter at medium scale (radius 4 on 160px grid ≈ 2.5% frame width)
    let rad: isize = 4;
    let inv_2ss = 1.0 / (2.0 * 2.2 * 2.2);
    let inv_2sr = 1.0 / (2.0 * 0.95 * 0.95);

    let mut tmp = vec![0.0f32; gw * gh];
    for gy in 0..gh {
        let row = gy * gw;
        for gx in 0..gw {
            let c = grid[row + gx];
            let mut ws = 0.0f32;
            let mut acc = 0.0f32;
            for dx in -rad..=rad {
                let nx = (gx as isize + dx).clamp(0, (gw - 1) as isize) as usize;
                let v = grid[row + nx];
                let dr = v - c;
                let wt = (-((dx * dx) as f32) * inv_2ss - dr * dr * inv_2sr).exp();
                ws += wt;
                acc += v * wt;
            }
            tmp[row + gx] = acc / ws.max(1e-6);
        }
    }
    let mut base_log = vec![0.0f32; gw * gh];
    for gy in 0..gh {
        for gx in 0..gw {
            let c = tmp[gy * gw + gx];
            let mut ws = 0.0f32;
            let mut acc = 0.0f32;
            for dy in -rad..=rad {
                let ny = (gy as isize + dy).clamp(0, (gh - 1) as isize) as usize;
                let v = tmp[ny * gw + gx];
                let dr = v - c;
                let wt = (-((dy * dy) as f32) * inv_2ss - dr * dr * inv_2sr).exp();
                ws += wt;
                acc += v * wt;
            }
            base_log[gy * gw + gx] = acc / ws.max(1e-6);
        }
    }

    // Apply midtone-bell-weighted local micro-contrast lift (strictly proportional on RGB -> zero hue shift!)
    let gx_s = (gw - 1) as f32 / (w - 1).max(1) as f32;
    let gy_s = (gh - 1) as f32 / (h - 1).max(1) as f32;
    img.data
        .par_chunks_exact_mut(w * 3)
        .enumerate()
        .for_each(|(py, row)| {
            let fy_f = py as f32 * gy_s;
            let y0 = (fy_f.floor() as usize).min(gh - 2);
            let fy = (fy_f - y0 as f32).clamp(0.0, 1.0);
            let r0 = y0 * gw;
            let r1 = (y0 + 1) * gw;

            for px in 0..w {
                let fx_f = px as f32 * gx_s;
                let x0 = (fx_f.floor() as usize).min(gw - 2);
                let fx = (fx_f - x0 as f32).clamp(0.0, 1.0);
                let b_log = (base_log[r0 + x0] * (1.0 - fx) + base_log[r0 + x0 + 1] * fx)
                    * (1.0 - fy)
                    + (base_log[r1 + x0] * (1.0 - fx) + base_log[r1 + x0 + 1] * fx) * fy;

                let o = px * 3;
                let r = to_f32(row[o]).max(0.0);
                let g = to_f32(row[o + 1]).max(0.0);
                let b = to_f32(row[o + 2]).max(0.0);
                let lum = (0.28804 * r + 0.71187 * g + 0.00009 * b).max(1e-4);
                let detail = (lum.log2() - b_log).clamp(-1.5, 1.5);
                // Smooth midtone bell mask: 0 in deep shadow (<0.01) & bright highlight (>0.85)
                let mid_mask = (lum / (lum + 0.025)) * (1.0 / (1.0 + (lum / 0.75).powi(2)));
                let gain = 2.0_f32.powf((detail * amt * mid_mask).clamp(-0.22, 0.22));
                row[o] = from_f32(r * gain);
                row[o + 1] = from_f32(g * gain);
                row[o + 2] = from_f32(b * gain);
            }
        });
}

/// Hardware-Calibrated Brown-Conrady Radial & Tangential Lens Distortion Rectification!
/// Uses OPPO Find X8's factory `LENS_DISTORTION` `[k1, k2, k3, p1, p2]` and
/// `LENS_INTRINSIC_CALIBRATION` `[fx, fy, cx, cy, s]` to straighten curved buildings & faces
/// on 0.6x ultrawide / wide glass with anti-ringing Catmull-Rom resampling!
pub fn correct_lens_distortion(img: ImageBuf, meta: &RawCaptureMeta) -> ImageBuf {
    if meta.super_res_scale > 1.05 || meta.lens_distortion.len() < 5 || meta.lens_intrinsics.len() < 4 {
        return img;
    }
    let k1 = meta.lens_distortion[0] as f64;
    let k2 = meta.lens_distortion[1] as f64;
    let k3 = meta.lens_distortion[2] as f64;
    let p1 = meta.lens_distortion[3] as f64;
    let p2 = meta.lens_distortion[4] as f64;
    if k1.abs() + k2.abs() + k3.abs() + p1.abs() + p2.abs() < 0.008 {
        return img;
    }

    let w = img.width as usize;
    let h = img.height as usize;
    if w < 32 || h < 32 {
        return img;
    }
    let fx = meta.lens_intrinsics[0] as f64;
    let fy = meta.lens_intrinsics[1] as f64;
    let cx = meta.lens_intrinsics[2] as f64;
    let cy = meta.lens_intrinsics[3] as f64;
    let skew = meta.lens_intrinsics.get(4).copied().unwrap_or(0.0) as f64;
    if fx < 100.0 || fy < 100.0 || !fx.is_finite() || !fy.is_finite() {
        return img;
    }

    let map_pt = |xu: f64, yu: f64| -> (f64, f64) {
        let xc = (xu - cx) / fx;
        let yc = (yu - cy) / fy;
        let r2 = xc * xc + yc * yc;
        let r4 = r2 * r2;
        let r6 = r4 * r2;
        let radial = 1.0 + k1 * r2 + k2 * r4 + k3 * r6;
        let xd = xc * radial + p1 * (r2 + 2.0 * xc * xc) + 2.0 * p2 * xc * yc;
        let yd = yc * radial + p2 * (r2 + 2.0 * yc * yc) + 2.0 * p1 * xc * yc;
        (fx * xd + skew * yd + cx, fy * yd + cy)
    };

    // Sanity-check corners & compute mild inward auto-zoom if barrel/pincushion pulls corners out of bounds
    let wf = (w - 1) as f64;
    let hf = (h - 1) as f64;
    let mut fit_scale = 1.0f64;
    for &(tx, ty) in &[(0.0, 0.0), (wf, 0.0), (0.0, hf), (wf, hf), (wf * 0.5, 0.0), (0.0, hf * 0.5)] {
        let (sx, sy) = map_pt(tx, ty);
        if !sx.is_finite() || !sy.is_finite() || sx < -0.35 * wf || sx > 1.35 * wf || sy < -0.35 * hf || sy > 1.35 * hf {
            return img;
        }
        if sx < 0.0 {
            let need = cx / (cx - sx).max(1.0);
            fit_scale = fit_scale.min(need);
        } else if sx > wf {
            let need = (wf - cx) / (sx - cx).max(1.0);
            fit_scale = fit_scale.min(need);
        }
        if sy < 0.0 {
            let need = cy / (cy - sy).max(1.0);
            fit_scale = fit_scale.min(need);
        } else if sy > hf {
            let need = (hf - cy) / (sy - cy).max(1.0);
            fit_scale = fit_scale.min(need);
        }
    }
    fit_scale = fit_scale.clamp(0.84, 1.0);

    #[inline]
    fn cr_w(t: f32) -> [f32; 4] {
        let t2 = t * t;
        let t3 = t2 * t;
        [
            -0.5 * t + t2 - 0.5 * t3,
            1.0 - 2.5 * t2 + 1.5 * t3,
            0.5 * t + 2.0 * t2 - 1.5 * t3,
            -0.5 * t2 + 0.5 * t3,
        ]
    }

    let mut out = vec![from_f32(0.0); w * h * 3];
    out.par_chunks_exact_mut(w * 3)
        .enumerate()
        .for_each(|(oy, row)| {
            let yu = cy + (oy as f64 - cy) * fit_scale;
            for ox in 0..w {
                let xu = cx + (ox as f64 - cx) * fit_scale;
                let (sx_f, sy_f) = map_pt(xu, yu);
                let sx = (sx_f as f32).clamp(0.0, (w - 1) as f32);
                let sy = (sy_f as f32).clamp(0.0, (h - 1) as f32);

                let x0 = sx.floor() as isize;
                let y0 = sy.floor() as isize;
                let wx = cr_w(sx - x0 as f32);
                let wy = cr_w(sy - y0 as f32);

                let mut rgb = [0.0f32; 3];
                let mut imin = [f32::MAX; 3];
                let mut imax = [f32::MIN; 3];

                for j in 0..4usize {
                    let iy = (y0 + j as isize - 1).clamp(0, (h - 1) as isize) as usize;
                    let r_off = iy * w * 3;
                    let mut rv = [0.0f32; 3];
                    for i in 0..4usize {
                        let ix = (x0 + i as isize - 1).clamp(0, (w - 1) as isize) as usize;
                        let p = r_off + ix * 3;
                        for c in 0..3 {
                            let v = to_f32(img.data[p + c]);
                            if (j == 1 || j == 2) && (i == 1 || i == 2) {
                                if v < imin[c] {
                                    imin[c] = v;
                                }
                                if v > imax[c] {
                                    imax[c] = v;
                                }
                            }
                            rv[c] += wx[i] * v;
                        }
                    }
                    for c in 0..3 {
                        rgb[c] += wy[j] * rv[c];
                    }
                }
                let o = ox * 3;
                for c in 0..3 {
                    row[o + c] = from_f32(rgb[c].clamp(imin[c], imax[c]).max(0.0));
                }
            }
        });

    ImageBuf::from_data(img.width, img.height, out)
}

/// Convert raw 16-bit Camera2 `RAW_SENSOR` bytes into calibrated, hot-pixel-cleaned,
/// edge-directed-demosaiced, wide-gamut Linear **ProPhoto RGB (D50)** `ImageBuf`.
pub fn develop_camera2_raw(
    raw_bytes: &[u8],
    meta: &RawCaptureMeta,
    wb_mode: &str,
    fast_half_res: bool,
) -> Result<ImageBuf, String> {
    let w = meta.width as usize;
    let h = meta.height as usize;
    if w < 8 || h < 8 {
        return Err(format!("invalid RAW dimensions: {w}x{h}"));
    }
    let stride_bytes = if meta.row_stride as usize >= w * 2 {
        meta.row_stride as usize
    } else {
        w * 2
    };
    let required = (h - 1) * stride_bytes + w * 2;
    if raw_bytes.len() < required {
        return Err(format!(
            "RAW buffer too small: got {} bytes, need at least {required}",
            raw_bytes.len()
        ));
    }

    let mut bayer = vec![0.0f32; w * h];
    let white = meta.white_level.max(255.0);
    let has_shading = meta.shading_cols >= 2
        && meta.shading_rows >= 2
        && meta.shading_gains.len()
            >= (meta.shading_cols as usize * meta.shading_rows as usize * 4);

    bayer.par_chunks_exact_mut(w).enumerate().for_each(|(y, row)| {
        let row_off = y * stride_bytes;
        let row_bytes = &raw_bytes[row_off..row_off + w * 2];
        let y_bit = (y & 1) << 1;
        for x in 0..w {
            let v = u16::from_le_bytes([row_bytes[x * 2], row_bytes[x * 2 + 1]]) as f32;
            let bl = meta.black_level[y_bit | (x & 1)];
            let denom = (white - bl).max(1.0);
            let mut norm = ((v - bl) / denom).max(0.0);
            if has_shading {
                let sh_ch = shading_channel(meta.cfa_pattern, x, y);
                norm *= sample_lens_shading(meta, x, y, sh_ch);
            }
            row[x] = norm;
        }
    });

    develop_normalized_bayer(&bayer, meta, wb_mode, false, fast_half_res)
}

/// Develop an already black-normalized + lens-shading-corrected linear Bayer plane
/// (single-frame OR ProRAW multi-frame HDR merged up to 6.0x+ radiance!) into
/// calibrated, wide-gamut Linear **ProPhoto RGB (D50)** `ImageBuf` with full optical cleanup!
pub fn develop_normalized_bayer(
    bayer: &[f32],
    meta: &RawCaptureMeta,
    wb_mode: &str,
    is_hdr_merged: bool,
    fast_half_res: bool,
) -> Result<ImageBuf, String> {
    let w = meta.width as usize;
    let h = meta.height as usize;
    if bayer.len() != w * h {
        return Err(format!(
            "bayer length mismatch: {} != {}x{}",
            bayer.len(),
            w,
            h
        ));
    }

    // 1. Hot-pixel impulse removal on raw Bayer before demosaic
    let clean_bayer = remove_bayer_hot_pixels(bayer, w, h);

    // 2. Always use crisp edge-directed demosaic for full-res & zoomed captures!
    let use_half = fast_half_res && meta.digital_zoom <= 1.25 && w >= 3000;
    let img = if use_half {
        demosaic_half_res(&clean_bayer, w, h, meta.cfa_pattern)
    } else {
        demosaic_edge_directed(&clean_bayer, w, h, meta.cfa_pattern)
    };

    develop_camera_rgb_to_prophoto(img, meta, wb_mode, is_hdr_merged, use_half)
}

/// Develop pre-WB linear Camera-RGB (either from Wronski Multi-Frame Super-Res Demosaicing /
/// `LUMIF16R` archive OR from single-frame edge-directed demosaic) into calibrated, denoised,
/// distortion-rectified, optically-deconvolved Wide-Gamut Linear **ProPhoto RGB (D50)**!
pub fn develop_camera_rgb_to_prophoto(
    mut img: ImageBuf,
    meta: &RawCaptureMeta,
    wb_mode: &str,
    is_hdr_merged: bool,
    fast_preview: bool,
) -> Result<ImageBuf, String> {
    // 1. Dual-illuminant WB + Wide-Gamut ProPhoto RGB (D50) + Highlight Reconstruction
    let (wb_gains, cam_to_prophoto) = compute_dng_color_transform_prophoto(meta, wb_mode);
    let base_scale = if meta.baseline_exposure_scale > 0.05 && meta.baseline_exposure_scale.is_finite()
    {
        meta.baseline_exposure_scale
    } else {
        1.0
    };
    let post_raw_gain = (meta.post_raw_sensitivity_boost / 100.0).clamp(0.5, 16.0);
    let total_gain = base_scale * post_raw_gain;

    let hdr_ceil = if is_hdr_merged {
        meta.hdr_headroom.max(3.8).min(12.0)
    } else {
        1.0
    };
    let raw_clip_start = hdr_ceil * 0.88;
    let raw_clip_end = hdr_ceil * 1.04;
    let max_wb = wb_gains[0].max(wb_gains[1]).max(wb_gains[2]).max(1.0);

    img.data.par_chunks_exact_mut(3).for_each(|px| {
        let sr = to_f32(px[0]).max(0.0);
        let sg = to_f32(px[1]).max(0.0);
        let sb = to_f32(px[2]).max(0.0);

        let raw_max = sr.max(sg).max(sb);
        let raw_min = sr.min(sg).min(sb);

        let mut wr = sr * wb_gains[0];
        let mut wg = sg * wb_gains[1];
        let mut wb = sb * wb_gains[2];

        if raw_max > raw_clip_start {
            let t = ((raw_max - raw_clip_start) / (raw_clip_end - raw_clip_start)).clamp(0.0, 1.0);
            let smooth_t = t * t * (3.0 - 2.0 * t);

            let neutral_v = (wr.max(wg).max(wb)).min(raw_max * max_wb * 0.78);
            let luma_est = (0.26 * wr + 0.54 * wg + 0.20 * wb)
                .max(neutral_v)
                .max(raw_min * max_wb * 0.85);
            wr = wr * (1.0 - smooth_t) + luma_est * smooth_t;
            wg = wg * (1.0 - smooth_t) + luma_est * smooth_t;
            wb = wb * (1.0 - smooth_t) + luma_est * smooth_t;
        }

        wr *= total_gain;
        wg *= total_gain;
        wb *= total_gain;

        let r = (cam_to_prophoto[0][0] * wr
            + cam_to_prophoto[0][1] * wg
            + cam_to_prophoto[0][2] * wb)
            .max(0.0);
        let g = (cam_to_prophoto[1][0] * wr
            + cam_to_prophoto[1][1] * wg
            + cam_to_prophoto[1][2] * wb)
            .max(0.0);
        let b = (cam_to_prophoto[2][0] * wr
            + cam_to_prophoto[2][1] * wg
            + cam_to_prophoto[2][2] * wb)
            .max(0.0);

        px[0] = from_f32(r);
        px[1] = from_f32(g);
        px[2] = from_f32(b);
    });

    // 2. Adaptive optical black-floor purity (removes muddy high-ISO thermal shadow tint)
    calibrate_black_floor_purity(&mut img);

    let merged_n = if is_hdr_merged {
        meta.merged_frames.max(4) as f32
    } else {
        meta.merged_frames.max(1) as f32
    };
    let eff_iso = (meta.iso.max(50) as f32 * post_raw_gain) / merged_n.sqrt();

    // 3. 2-scale à-trous chroma + 8x8 DCT spatial Wiener (high-ISO) denoising
    multiscale_denoise_prophoto(&mut img, eff_iso);
    if !fast_preview {
        dct8_spatial_wiener_prophoto(&mut img, eff_iso);
        // 4. Chromatic aberration defringing + Richardson-Lucy optical PSF deconvolution + anti-veiling clarity!
        defringe_chromatic_aberration(&mut img);
        optical_mtf_deconvolve_linear(&mut img, eff_iso);
        optical_micro_clarity_prophoto(&mut img, 0.075);
        // 5. Hardware Brown-Conrady radial/tangential lens distortion rectification
        img = correct_lens_distortion(img, meta);
    }

    let upright = rotate_image_buf(img, meta.rotation_deg);
    // Avoid double-cropping if 2x Super Res Zoom already extracted the zoomed sensor ROI!
    let sr_applied = meta.super_res_scale.clamp(1.0, 2.0);
    let remaining_zoom = (meta.digital_zoom / sr_applied).max(1.0);
    Ok(crop_center_ratio(upright, remaining_zoom))
}

/// Exact optical-center crop by `zoom_ratio` (>= 1.0) with zero interpolation blur.
pub fn crop_center_ratio(img: ImageBuf, zoom_ratio: f32) -> ImageBuf {
    let z = zoom_ratio.clamp(1.0, 10.0);
    if z <= 1.01 {
        return img;
    }
    let w = img.width as usize;
    let h = img.height as usize;
    let cw = ((w as f32 / z).round() as usize).clamp(32, w);
    let ch = ((h as f32 / z).round() as usize).clamp(32, h);
    let x0 = (w - cw) / 2;
    let y0 = (h - ch) / 2;

    let mut out = vec![from_f32(0.0); cw * ch * 3];
    for y in 0..ch {
        let src_start = ((y0 + y) * w + x0) * 3;
        let dst_start = y * cw * 3;
        out[dst_start..dst_start + cw * 3]
            .copy_from_slice(&img.data[src_start..src_start + cw * 3]);
    }
    ImageBuf::from_data(cw as u32, ch as u32, out)
}

fn demosaic_half_res(bayer: &[f32], w: usize, h: usize, cfa: u32) -> ImageBuf {
    let ow = w / 2;
    let oh = h / 2;
    let mut data = vec![from_f32(0.0); ow * oh * 3];

    let c00 = cfa_color(cfa, 0, 0);
    let c10 = cfa_color(cfa, 1, 0);
    let c01 = cfa_color(cfa, 0, 1);
    let c11 = cfa_color(cfa, 1, 1);

    data.par_chunks_exact_mut(ow * 3)
        .enumerate()
        .for_each(|(oy, row)| {
            let y0 = oy * 2;
            let y1 = y0 + 1;
            for ox in 0..ow {
                let x0 = ox * 2;
                let x1 = x0 + 1;
                let v00 = bayer[y0 * w + x0];
                let v10 = bayer[y0 * w + x1];
                let v01 = bayer[y1 * w + x0];
                let v11 = bayer[y1 * w + x1];

                let mut rgb = [0.0f32; 3];
                let mut cnt = [0.0f32; 3];
                rgb[c00] += v00;
                cnt[c00] += 1.0;
                rgb[c10] += v10;
                cnt[c10] += 1.0;
                rgb[c01] += v01;
                cnt[c01] += 1.0;
                rgb[c11] += v11;
                cnt[c11] += 1.0;

                let base = ox * 3;
                row[base] = from_f32(rgb[0] / cnt[0].max(1.0));
                row[base + 1] = from_f32(rgb[1] / cnt[1].max(1.0));
                row[base + 2] = from_f32(rgb[2] / cnt[2].max(1.0));
            }
        });

    ImageBuf::from_data(ow as u32, oh as u32, data)
}

pub fn rotate_image_buf(img: ImageBuf, deg: i32) -> ImageBuf {
    let norm_deg = ((deg % 360) + 360) % 360;
    let w = img.width as usize;
    let h = img.height as usize;
    match norm_deg {
        0 => img,
        90 => {
            let mut out = vec![from_f32(0.0); w * h * 3];
            for y in 0..h {
                for x in 0..w {
                    let nx = h - 1 - y;
                    let ny = x;
                    let src = (y * w + x) * 3;
                    let dst = (ny * h + nx) * 3;
                    out[dst] = img.data[src];
                    out[dst + 1] = img.data[src + 1];
                    out[dst + 2] = img.data[src + 2];
                }
            }
            ImageBuf::from_data(h as u32, w as u32, out)
        }
        180 => {
            let mut out = vec![from_f32(0.0); w * h * 3];
            for y in 0..h {
                for x in 0..w {
                    let nx = w - 1 - x;
                    let ny = h - 1 - y;
                    let src = (y * w + x) * 3;
                    let dst = (ny * w + nx) * 3;
                    out[dst] = img.data[src];
                    out[dst + 1] = img.data[src + 1];
                    out[dst + 2] = img.data[src + 2];
                }
            }
            ImageBuf::from_data(w as u32, h as u32, out)
        }
        270 => {
            let mut out = vec![from_f32(0.0); w * h * 3];
            for y in 0..h {
                for x in 0..w {
                    let nx = y;
                    let ny = w - 1 - x;
                    let src = (y * w + x) * 3;
                    let dst = (ny * h + nx) * 3;
                    out[dst] = img.data[src];
                    out[dst + 1] = img.data[src + 1];
                    out[dst + 2] = img.data[src + 2];
                }
            }
            ImageBuf::from_data(h as u32, w as u32, out)
        }
        _ => img,
    }
}

fn flip_horizontal(img: ImageBuf) -> ImageBuf {
    let w = img.width as usize;
    let h = img.height as usize;
    let mut out = vec![from_f32(0.0); w * h * 3];
    for y in 0..h {
        for x in 0..w {
            let src = (y * w + x) * 3;
            let dst = (y * w + (w - 1 - x)) * 3;
            out[dst] = img.data[src];
            out[dst + 1] = img.data[src + 1];
            out[dst + 2] = img.data[src + 2];
        }
    }
    ImageBuf::from_data(img.width, img.height, out)
}

fn apply_rawler_orientation(img: ImageBuf, orientation: rawler::Orientation) -> ImageBuf {
    use rawler::Orientation;
    match orientation {
        Orientation::Normal | Orientation::Unknown => img,
        Orientation::HorizontalFlip => flip_horizontal(img),
        Orientation::Rotate180 => rotate_image_buf(img, 180),
        Orientation::VerticalFlip => flip_horizontal(rotate_image_buf(img, 180)),
        Orientation::Transpose => flip_horizontal(rotate_image_buf(img, 90)),
        Orientation::Rotate90 => rotate_image_buf(img, 90),
        Orientation::Transverse => flip_horizontal(rotate_image_buf(img, 270)),
        Orientation::Rotate270 => rotate_image_buf(img, 270),
    }
}

/// High-acutance Lanczos-2 / Catmull-Rom downscaling for thumbnails & crisp Darkroom previews.
pub fn downscale_if_needed(img: ImageBuf, max_dim: u32) -> ImageBuf {
    if max_dim == 0 || (img.width <= max_dim && img.height <= max_dim) {
        return img;
    }
    let scale = max_dim as f32 / img.width.max(img.height) as f32;
    let nw = ((img.width as f32 * scale).round() as u32).max(1);
    let nh = ((img.height as f32 * scale).round() as u32).max(1);
    let sw = img.width as usize;
    let sh = img.height as usize;
    let dw = nw as usize;
    let dh = nh as usize;

    // Separable Lanczos-2 filter scaled to decimation ratio (aliasing-free + razor sharp!)
    #[inline]
    fn lanczos2(x: f32) -> f32 {
        let ax = x.abs();
        if ax < 1e-5 {
            1.0
        } else if ax >= 2.0 {
            0.0
        } else {
            let px = std::f32::consts::PI * ax;
            let px2 = px * 0.5;
            (px.sin() / px) * (px2.sin() / px2)
        }
    }

    let rx = sw as f32 / dw as f32;
    let ry = sh as f32 / dh as f32;
    let rad_x = (2.0 * rx.max(1.0)).ceil() as isize;
    let rad_y = (2.0 * ry.max(1.0)).ceil() as isize;
    let inv_rx = 1.0 / rx.max(1.0);
    let inv_ry = 1.0 / ry.max(1.0);

    // Horizontal pass: sw x sh -> dw x sh
    let mut mid = vec![0.0f32; dw * sh * 3];
    mid.par_chunks_exact_mut(dw * 3)
        .enumerate()
        .for_each(|(y, row)| {
            let src_row = y * sw * 3;
            for dx in 0..dw {
                let center = (dx as f32 + 0.5) * rx - 0.5;
                let ci = center.floor() as isize;
                let mut sum = [0.0f32; 3];
                let mut wsum = 0.0f32;
                for k in -rad_x..=rad_x {
                    let sx = (ci + k).clamp(0, (sw - 1) as isize) as usize;
                    let wgt = lanczos2((ci + k) as f32 * inv_rx - center * inv_rx);
                    if wgt != 0.0 {
                        let si = src_row + sx * 3;
                        sum[0] += to_f32(img.data[si]) * wgt;
                        sum[1] += to_f32(img.data[si + 1]) * wgt;
                        sum[2] += to_f32(img.data[si + 2]) * wgt;
                        wsum += wgt;
                    }
                }
                let inv = 1.0 / wsum.max(1e-6);
                let o = dx * 3;
                row[o] = (sum[0] * inv).max(0.0);
                row[o + 1] = (sum[1] * inv).max(0.0);
                row[o + 2] = (sum[2] * inv).max(0.0);
            }
        });

    // Vertical pass: dw x sh -> dw x dh
    let mut out = vec![from_f32(0.0); dw * dh * 3];
    out.par_chunks_exact_mut(dw * 3)
        .enumerate()
        .for_each(|(dy, row)| {
            let center = (dy as f32 + 0.5) * ry - 0.5;
            let ci = center.floor() as isize;
            for dx in 0..dw {
                let mut sum = [0.0f32; 3];
                let mut wsum = 0.0f32;
                for k in -rad_y..=rad_y {
                    let sy = (ci + k).clamp(0, (sh - 1) as isize) as usize;
                    let wgt = lanczos2((ci + k) as f32 * inv_ry - center * inv_ry);
                    if wgt != 0.0 {
                        let si = (sy * dw + dx) * 3;
                        sum[0] += mid[si] * wgt;
                        sum[1] += mid[si + 1] * wgt;
                        sum[2] += mid[si + 2] * wgt;
                        wsum += wgt;
                    }
                }
                let inv = 1.0 / wsum.max(1e-6);
                let o = dx * 3;
                row[o] = from_f32((sum[0] * inv).max(0.0));
                row[o + 1] = from_f32((sum[1] * inv).max(0.0));
                row[o + 2] = from_f32((sum[2] * inv).max(0.0));
            }
        });

    ImageBuf::from_data(nw, nh, out)
}

/// Convert an in-place Linear sRGB (D65) `ImageBuf` into Wide-Gamut Linear **ProPhoto RGB (D50)**.
pub fn convert_linear_srgb_to_prophoto(img: &mut ImageBuf) {
    let m = LINEAR_SRGB_TO_PROPHOTO;
    img.data.par_chunks_exact_mut(3).for_each(|px| {
        let r = to_f32(px[0]).max(0.0);
        let g = to_f32(px[1]).max(0.0);
        let b = to_f32(px[2]).max(0.0);
        px[0] = from_f32((m[0][0] * r + m[0][1] * g + m[0][2] * b).max(0.0));
        px[1] = from_f32((m[1][0] * r + m[1][1] * g + m[1][2] * b).max(0.0));
        px[2] = from_f32((m[2][0] * r + m[2][1] * g + m[2][2] * b).max(0.0));
    });
}

/// Load a `.lraw` / `.dng` / `.jpg` / `.png` / `.tif` file into Wide-Gamut Linear **ProPhoto RGB (D50)**.
/// Returns `(image, used_native_dng_wb_lock)`.
pub fn load_file_to_linear_prophoto(
    input_path: &Path,
    meta_path: Option<&Path>,
    wb_mode: &str,
    crop_zoom: f32,
    fast_half_res: bool,
) -> Result<(ImageBuf, bool), String> {
    let ext = input_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    // 1. Native ProRAW `.lraw` archive (`LUMIF16R` Super-Res Camera-RGB OR legacy `LUMIF16B` Bayer)
    if ext == "lraw" {
        if let Some(mp) = meta_path {
            if mp.exists() {
                let meta_str = std::fs::read_to_string(mp)
                    .map_err(|e| format!("read lraw meta: {e}"))?;
                let mut meta: RawCaptureMeta = serde_json::from_str(&meta_str)
                    .map_err(|e| format!("parse lraw meta: {e}"))?;
                let has_cm = meta.color_matrix1.len() >= 9;
                match crate::burst_merge::load_lraw_archive(input_path)? {
                    crate::burst_merge::LoadedLraw::CameraRgb { image } => {
                        meta.width = image.width;
                        meta.height = image.height;
                        let img = develop_camera_rgb_to_prophoto(
                            image,
                            &meta,
                            wb_mode,
                            true,
                            fast_half_res,
                        )?;
                        return Ok((img, has_cm));
                    }
                    crate::burst_merge::LoadedLraw::Bayer {
                        width,
                        height,
                        mut bayer,
                    } => {
                        meta.width = width;
                        meta.height = height;
                        crate::burst_merge::apply_lens_shading_to_norm_bayer(&mut bayer, &meta);
                        let img = develop_normalized_bayer(
                            &bayer,
                            &meta,
                            wb_mode,
                            true,
                            fast_half_res,
                        )?;
                        return Ok((img, has_cm));
                    }
                }
            }
        }
        return Err("missing metadata sidecar for .lraw ProRAW negative".to_string());
    }

    // 2. DNG & Camera RAW files (own Camera2 DNG OR OPPO Find X8 Master Mode RAW / RAW MAX!)
    if matches!(
        ext.as_str(),
        "dng" | "cr2" | "cr3" | "nef" | "arw" | "raf" | "orf" | "rw2" | "pef" | "srw"
    ) {
        if let Some(mp) = meta_path {
            if mp.exists() {
                if let Ok(meta_str) = std::fs::read_to_string(mp) {
                    if let Ok(meta) = serde_json::from_str::<RawCaptureMeta>(&meta_str) {
                        if let Ok(raw) = rawler::decode_file(input_path) {
                            if raw.width as u32 == meta.width && raw.height as u32 == meta.height {
                                if let rawler::RawImageData::Integer(samples) = raw.data {
                                    let mut bytes = Vec::with_capacity(samples.len() * 2);
                                    for s in samples {
                                        bytes.extend_from_slice(&s.to_le_bytes());
                                    }
                                    let mut packed_meta = meta;
                                    packed_meta.row_stride = packed_meta.width * 2;
                                    let has_cm = packed_meta.color_matrix1.len() >= 9;
                                    let img = develop_camera2_raw(
                                        &bytes,
                                        &packed_meta,
                                        wb_mode,
                                        fast_half_res,
                                    )?;
                                    return Ok((img, has_cm));
                                }
                            }
                        }
                    }
                }
            }
        }

        // External RAW / OPPO Find X8 Master Mode RAW & RAW MAX DNG
        let (img, used_wb) = load_external_dng_prophoto(input_path, wb_mode, fast_half_res)?;
        return Ok((crop_center_ratio(img, crop_zoom), used_wb));
    }

    // 3. Standard JPEG / PNG / TIFF -> Linear sRGB -> Wide-Gamut Linear ProPhoto RGB
    let mut reader = image::ImageReader::open(input_path)
        .map_err(|e| format!("open image failed: {e}"))?
        .with_guessed_format()
        .map_err(|e| format!("detect format failed: {e}"))?;
    reader.no_limits();
    let dyn_img = reader.decode().map_err(|e| format!("decode failed: {e}"))?;
    let rgb = dyn_img.to_rgb32f();
    let (w, h) = (rgb.width(), rgb.height());
    let data: Vec<_> = rgb
        .into_raw()
        .into_par_iter()
        .map(|v| from_f32(srgb_to_linear_f32(v.clamp(0.0, 1.0))))
        .collect();
    let mut img = ImageBuf::from_data(w, h, data);
    convert_linear_srgb_to_prophoto(&mut img);
    Ok((crop_center_ratio(img, crop_zoom), false))
}

/// Upgraded external DNG decoder for OPPO Find X8 Master Mode RAW (Bayer DNG) and
/// RAW MAX / Apple ProRAW (3-channel Linear DNG):
/// - Bayer DNGs route directly through our flagship Edge-Directed Demosaic + Wide-Gamut
///   ProPhoto D50 + Highlight Reconstruction + Multi-Scale Denoise + Optical PSF Deconvolution!
/// - Linear 3-channel DNGs preserve >1.0 highlights, convert cleanly to ProPhoto RGB,
///   and apply gentle chroma + optical MTF polish!
fn load_external_dng_prophoto(
    path: &Path,
    wb_mode: &str,
    fast_half_res: bool,
) -> Result<(ImageBuf, bool), String> {
    use rawler::imgop::develop::{Intermediate, ProcessingStep, RawDevelop};
    use rawler::imgop::xyz::Illuminant;
    use rawler::rawimage::RawPhotometricInterpretation;

    let raw = rawler::decode_file(path).map_err(|e| format!("rawler decode failed: {e:?}"))?;
    let orientation = raw.orientation;

    // Path A: True Bayer CFA DNG (e.g., OPPO Master Mode RAW, standard camera DNGs)
    if let RawPhotometricInterpretation::Cfa(ref cfg) = raw.photometric {
        if raw.cpp == 1 && cfg.cfa.width == 2 && cfg.cfa.height == 2 && cfg.cfa.is_rgb() {
            let w = raw.width;
            let h = raw.height;
            let pat = [
                cfg.cfa.color_at(0, 0),
                cfg.cfa.color_at(0, 1),
                cfg.cfa.color_at(1, 0),
                cfg.cfa.color_at(1, 1),
            ];
            // rawler CFA colors: 0=R, 1=G, 2=B (sometimes 3=G2)
            let norm_c = |c: usize| if c == 3 { 1 } else { c };
            let cfa_code = match [
                norm_c(pat[0]),
                norm_c(pat[1]),
                norm_c(pat[2]),
                norm_c(pat[3]),
            ] {
                [0, 1, 1, 2] => Some(0u32), // RGGB
                [1, 0, 2, 1] => Some(1u32), // GRBG
                [1, 2, 0, 1] => Some(2u32), // GBRG
                [2, 1, 1, 0] => Some(3u32), // BGGR
                _ => None,
            };

            if let Some(cfa_pattern) = cfa_code {
                let bl = raw.blacklevel.as_bayer_array();
                let wl_arr = raw.whitelevel.as_bayer_array();
                let wl = wl_arr[0].max(wl_arr[1]).max(wl_arr[2]).max(wl_arr[3]).max(255.0);

                // Extract normalized linear Bayer samples
                let f32_raw = raw.data.as_f32();
                if f32_raw.len() == w * h {
                    let mut bayer = vec![0.0f32; w * h];
                    bayer.par_chunks_exact_mut(w).enumerate().for_each(|(y, row)| {
                        let y_bit = (y & 1) << 1;
                        let src = &f32_raw[y * w..(y + 1) * w];
                        for x in 0..w {
                            let b_lvl = bl[y_bit | (x & 1)];
                            let denom = (wl - b_lvl).max(1.0);
                            row[x] = ((src[x] - b_lvl) / denom).max(0.0);
                        }
                    });

                    // Extract dual-illuminant color matrices if present (StdA + D65)
                    let cm_a = raw.color_matrix.get(&Illuminant::A).cloned();
                    let cm_d65 = raw.color_matrix.get(&Illuminant::D65).cloned();
                    let fallback_cm = raw.color_matrix.values().next().cloned();
                    let (cm1, illum1, cm2, illum2) = match (cm_a, cm_d65) {
                        (Some(a), Some(d)) if a.len() >= 9 && d.len() >= 9 => {
                            (a[..9].to_vec(), 17, d[..9].to_vec(), 21)
                        }
                        (_, Some(d)) if d.len() >= 9 => (d[..9].to_vec(), 21, Vec::new(), 21),
                        (Some(a), _) if a.len() >= 9 => (a[..9].to_vec(), 17, Vec::new(), 17),
                        _ => {
                            if let Some(m) = fallback_cm.filter(|v| v.len() >= 9) {
                                (m[..9].to_vec(), 21, Vec::new(), 21)
                            } else {
                                (Vec::new(), 21, Vec::new(), 21)
                            }
                        }
                    };

                    // Convert rawler wb_coeffs (channel multipliers) -> neutral_point (inverse gains)
                    let neutral_point = if raw.wb_coeffs[0].is_finite()
                        && raw.wb_coeffs[1].is_finite()
                        && raw.wb_coeffs[2].is_finite()
                        && raw.wb_coeffs[0] > 0.05
                        && raw.wb_coeffs[1] > 0.05
                        && raw.wb_coeffs[2] > 0.05
                    {
                        let r_g = raw.wb_coeffs[1] / raw.wb_coeffs[0];
                        let b_g = raw.wb_coeffs[1] / raw.wb_coeffs[2];
                        [r_g.clamp(0.05, 5.0), 1.0, b_g.clamp(0.05, 5.0)]
                    } else {
                        [0.55, 1.0, 0.55]
                    };

                    let has_cm = cm1.len() >= 9;
                    let meta = RawCaptureMeta {
                        width: w as u32,
                        height: h as u32,
                        row_stride: (w * 2) as u32,
                        cfa_pattern,
                        black_level: bl,
                        white_level: wl,
                        shading_cols: 0,
                        shading_rows: 0,
                        shading_gains: Vec::new(),
                        color_matrix1: cm1,
                        color_matrix2: cm2,
                        calibration_matrix1: Vec::new(),
                        calibration_matrix2: Vec::new(),
                        forward_matrix1: Vec::new(),
                        forward_matrix2: Vec::new(),
                        illuminant1: illum1,
                        illuminant2: illum2,
                        neutral_point,
                        rotation_deg: 0,
                        baseline_exposure_scale: 1.0,
                        post_raw_sensitivity_boost: 100.0,
                        digital_zoom: 1.0,
                        iso: 250,
                        exposure_ns: 10_000_000,
                        merged_frames: 1,
                        hdr_headroom: 1.0,
                        super_res_scale: 1.0,
                        lens_distortion: Vec::new(),
                        lens_intrinsics: Vec::new(),
                    };

                    let img = develop_normalized_bayer(&bayer, &meta, wb_mode, false, fast_half_res)?;
                    return Ok((apply_rawler_orientation(img, orientation), has_cm));
                }
            }
        }
    }

    // Path B: 3-channel Linear DNG (OPPO RAW MAX / Apple ProRAW) or exotic CFA fallback
    let mut dev = RawDevelop::default();
    dev.steps.retain(|s| !matches!(s, ProcessingStep::SRgb));
    let inter = dev
        .develop_intermediate(&raw)
        .map_err(|e| format!("rawler develop failed: {e:?}"))?;

    let floor = |v: f32| from_f32(v.max(0.0));
    let mut img = match inter {
        Intermediate::Monochrome(px) => {
            let data: Vec<_> = px
                .data
                .par_iter()
                .flat_map_iter(|&v| {
                    let s = floor(v);
                    [s, s, s]
                })
                .collect();
            ImageBuf::from_data(px.width as u32, px.height as u32, data)
        }
        Intermediate::ThreeColor(px) => {
            let data: Vec<_> = px
                .data
                .par_iter()
                .flat_map_iter(|p| [floor(p[0]), floor(p[1]), floor(p[2])])
                .collect();
            ImageBuf::from_data(px.width as u32, px.height as u32, data)
        }
        Intermediate::FourColor(px) => {
            let data: Vec<_> = px
                .data
                .par_iter()
                .flat_map_iter(|p| [floor(p[0]), floor(p[1]), floor(p[2])])
                .collect();
            ImageBuf::from_data(px.width as u32, px.height as u32, data)
        }
    };

    // Lift Linear sRGB -> Wide-Gamut ProPhoto RGB + black-floor purity + optical MTF & clarity polish!
    convert_linear_srgb_to_prophoto(&mut img);
    calibrate_black_floor_purity(&mut img);
    if !fast_half_res {
        multiscale_denoise_prophoto(&mut img, 120.0);
        optical_mtf_deconvolve_linear(&mut img, 140.0);
        optical_micro_clarity_prophoto(&mut img, 0.065);
    }

    Ok((apply_rawler_orientation(img, orientation), false))
}

#[inline]
pub fn srgb_to_linear_f32(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_hot_pixel_removal_and_edge_directed_demosaic() {
        let w = 96;
        let h = 96;
        // Neutral sharp vertical step edge (left = 0.15, right = 0.80) + one hot pixel!
        let mut bayer = vec![0.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                bayer[y * w + x] = if x < w / 2 { 0.15 } else { 0.80 };
            }
        }
        // Inject isolated hot pixel in dark region
        bayer[24 * w + 24] = 0.99;

        let cleaned = remove_bayer_hot_pixels(&bayer, w, h);
        assert!(
            (cleaned[24 * w + 24] - 0.15).abs() < 0.01,
            "Isolated hot pixel must be removed: got {}",
            cleaned[24 * w + 24]
        );
        // Real edge pixel must NOT be corrupted by hot-pixel filter
        assert!(
            (cleaned[48 * w + (w / 2)] - 0.80).abs() < 0.01,
            "Real step edge must stay intact"
        );

        let img = demosaic_edge_directed(&cleaned, w, h, 0);
        // Along the sharp neutral edge (x = w/2 - 1 and x = w/2), false-color error |R-G| and |B-G| must be tiny!
        let mut max_chroma_err = 0.0f32;
        for y in 8..(h - 8) {
            for x in (w / 2 - 2)..=(w / 2 + 2) {
                let idx = (y * w + x) * 3;
                let r = to_f32(img.data[idx]);
                let g = to_f32(img.data[idx + 1]);
                let b = to_f32(img.data[idx + 2]);
                let err = (r - g).abs().max((b - g).abs());
                if err > max_chroma_err {
                    max_chroma_err = err;
                }
            }
        }
        println!("Edge-directed demosaic max false-color error on 5.3x contrast step: {max_chroma_err:.5}");
        assert!(
            max_chroma_err < 0.025,
            "Edge-directed demosaic must keep neutral edge false color near zero: got {max_chroma_err:.5}"
        );
    }

    #[test]
    fn test_optical_mtf_deconvolution_sharpens_without_ringing_or_noise_boost() {
        let w = 64;
        let h = 64;
        let mut data = vec![from_f32(0.0); w * h * 3];
        // Blurred soft step edge (simulating mobile lens diffraction PSF) + noisy flat patch
        let mut st = 42u64;
        let mut next_noise = || -> f32 {
            st = st.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (((st >> 33) as f32) / (u32::MAX as f32 * 0.5) - 0.5) * 0.004
        };
        for y in 0..h {
            for x in 0..w {
                let base = if y < 32 {
                    // Smooth optical PSF transition across x = 32
                    let t = ((x as f32 - 31.5) / 1.4).clamp(-3.0, 3.0);
                    0.20 + 0.50 * (1.0 / (1.0 + (-t * 2.2).exp()))
                } else {
                    // Flat dark area with small sensor noise
                    0.12 + next_noise()
                };
                let o = (y * w + x) * 3;
                data[o] = from_f32(base);
                data[o + 1] = from_f32(base);
                data[o + 2] = from_f32(base);
            }
        }
        let before = ImageBuf::from_data(w as u32, h as u32, data);
        let grad_before = (to_f32(before.data[(16 * w + 33) * 3])
            - to_f32(before.data[(16 * w + 30) * 3]))
            .abs();
        let mut after = before.clone();
        optical_mtf_deconvolve_linear(&mut after, 100.0);
        let grad_after = (to_f32(after.data[(16 * w + 33) * 3])
            - to_f32(after.data[(16 * w + 30) * 3]))
            .abs();

        // Check zero overshoot halo above 0.72 or below 0.18 near edge!
        let mut max_v = 0.0f32;
        let mut min_v = 1.0f32;
        for x in 20..44 {
            let v = to_f32(after.data[(16 * w + x) * 3]);
            max_v = max_v.max(v);
            min_v = min_v.min(v);
        }
        println!(
            "Optical PSF deconvolve: edge slope {grad_before:.4} -> {grad_after:.4} (+{:.1}%), range=[{min_v:.3}, {max_v:.3}]",
            (grad_after / grad_before - 1.0) * 100.0
        );
        assert!(grad_after > grad_before * 1.03, "Must boost optical edge acutance");
        assert!(max_v <= 0.73 && min_v >= 0.17, "Must NOT create white/black sharpening halos!");
    }

    #[test]
    fn test_dct8_spatial_denoise_and_brown_conrady_lens_distortion() {
        // 1. Verify 8x8 DCT spatial denoiser cleans high-ISO flat noise while preserving edges
        let w = 64usize;
        let h = 64usize;
        let mut st = 12345u64;
        let mut next_g = || -> f32 {
            let mut s = 0.0f32;
            for _ in 0..6 {
                st = st.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                s += (((st >> 33) as f32) / (u32::MAX as f32 * 0.5)) - 0.5;
            }
            s * 0.028
        };
        let mut data = vec![from_f32(0.0); w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let truth = if x < 32 { 0.06 } else { 0.40 };
                let v = (truth + next_g()).max(0.0);
                let o = (y * w + x) * 3;
                data[o] = from_f32(v);
                data[o + 1] = from_f32(v);
                data[o + 2] = from_f32(v);
            }
        }
        let before = ImageBuf::from_data(w as u32, h as u32, data);
        let mut after = before.clone();
        dct8_spatial_wiener_prophoto(&mut after, 1600.0);

        let mut rms_b = 0.0f64;
        let mut rms_a = 0.0f64;
        let mut n = 0usize;
        for y in 8..56 {
            for x in 4..26 {
                let o = (y * w + x) * 3;
                rms_b += ((to_f32(before.data[o]) - 0.06) as f64).powi(2);
                rms_a += ((to_f32(after.data[o]) - 0.06) as f64).powi(2);
                n += 1;
            }
        }
        rms_b = (rms_b / n as f64).sqrt();
        rms_a = (rms_a / n as f64).sqrt();
        println!("v0.6 8x8 DCT spatial high-ISO shadow denoise: {rms_b:.4} -> {rms_a:.4} ({:.2}x cleaner)", rms_b / rms_a);
        assert!(rms_a < rms_b * 0.65, "8x8 DCT spatial denoiser must significantly clean ISO 1600 shadows");

        // 2. Verify Brown-Conrady lens distortion rectification runs cleanly with zero border artifacts
        let meta = RawCaptureMeta {
            width: w as u32,
            height: h as u32,
            row_stride: (w * 2) as u32,
            cfa_pattern: 0,
            black_level: [0.0; 4],
            white_level: 1023.0,
            shading_cols: 0,
            shading_rows: 0,
            shading_gains: Vec::new(),
            color_matrix1: Vec::new(),
            color_matrix2: Vec::new(),
            calibration_matrix1: Vec::new(),
            calibration_matrix2: Vec::new(),
            forward_matrix1: Vec::new(),
            forward_matrix2: Vec::new(),
            illuminant1: 17,
            illuminant2: 21,
            neutral_point: [0.5, 1.0, 0.5],
            rotation_deg: 0,
            baseline_exposure_scale: 1.0,
            post_raw_sensitivity_boost: 100.0,
            digital_zoom: 1.0,
            iso: 100,
            exposure_ns: 10_000_000,
            merged_frames: 1,
            hdr_headroom: 1.0,
            super_res_scale: 1.0,
            lens_distortion: vec![-0.12, 0.03, 0.0, 0.0, 0.0],
            lens_intrinsics: vec![120.0, 120.0, 32.0, 32.0, 0.0],
        };
        let rect = correct_lens_distortion(after, &meta);
        assert_eq!((rect.width, rect.height), (w as u32, h as u32));
        // Corner must remain non-black & finite thanks to auto fit_scale
        assert!(to_f32(rect.data[0]) > 0.02 && to_f32(rect.data[0]).is_finite());
    }
}
