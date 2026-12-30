use std::path::Path;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use spektrafilm_math::image::ImageBuf;
use spektrafilm_math::precision::{from_f32, to_f32};

/// Camera2 RAW capture metadata extracted directly from Android `CameraCharacteristics`
/// and `CaptureResult` so we perform true physical lens shading correction, black/white
/// level normalization, post-RAW sensitivity boost recovery, chroma noise reduction,
/// highlight-safe white balance, and Adobe DNG dual-illuminant color calibration.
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

type Mat3 = [[f64; 3]; 3];

const IDENT3: Mat3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

const XYZ_D50_TO_LINEAR_SRGB: Mat3 = [
    [3.1338561, -1.6168667, -0.4906146],
    [-0.9787684, 1.9161415, 0.0334540],
    [0.0719453, -0.2289914, 1.4052427],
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

fn compute_dng_color_transform(meta: &RawCaptureMeta, wb_mode: &str) -> ([f32; 3], [[f32; 3]; 3]) {
    let cm1 = slice_to_mat3(&meta.color_matrix1);
    let cm2 = slice_to_mat3(&meta.color_matrix2);
    let cal1 = slice_to_mat3(&meta.calibration_matrix1).unwrap_or(IDENT3);
    let cal2 = slice_to_mat3(&meta.calibration_matrix2).unwrap_or(cal1);
    let fm1 = slice_to_mat3(&meta.forward_matrix1);
    let fm2 = slice_to_mat3(&meta.forward_matrix2);

    // If a physical Kelvin film WB lock is selected (5500K / 6500K / 3200K) and the sensor
    // provides dual-illuminant DNG matrices, compute the exact physical camera neutral point
    // for that illuminant directly from ColorMatrix(T) * XYZ(T) — just like real analog film!
    let (neutral, t) = if let (Some(target_k), Some(m1)) = (target_kelvin_for_wb_mode(wb_mode), cm1) {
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

    // Anchor white-balance gains to green channel = 1.0 (never artificially darken!)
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
        return (wb_gains, [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
    };

    let m_srgb = mat3_mul(XYZ_D50_TO_LINEAR_SRGB, cam_wb_to_xyz_d50);

    let w_rgb = mat3_vec(m_srgb, [1.0, 1.0, 1.0]);
    let mut out = [[0.0f32; 3]; 3];
    for i in 0..3 {
        let row_norm = if w_rgb[i].abs() > 1e-4 {
            1.0 / w_rgb[i]
        } else {
            1.0
        };
        for j in 0..3 {
            out[i][j] = (m_srgb[i][j] * row_norm) as f32;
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

/// Edge-preserving YCbCr chroma noise reduction on linear sRGB.
/// Eliminates ugly red/green blotchy sensor color noise in dim single-frame RAW shadows
/// while preserving 100% of luminance detail and fine textures.
fn chroma_denoise_linear(img: &mut ImageBuf) {
    let w = img.width as usize;
    let h = img.height as usize;
    if w < 16 || h < 16 {
        return;
    }

    // Convert linear RGB -> perceptual cube-root YCbCr (approx OKLab-like perceptual spacing)
    let n = w * h;
    let mut y_plane = vec![0.0f32; n];
    let mut cb_plane = vec![0.0f32; n];
    let mut cr_plane = vec![0.0f32; n];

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
            let y = 0.299 * r + 0.587 * g + 0.114 * bl;
            *yp = y;
            *cbp = bl - y;
            *crp = r - y;
        });

    // Separable edge-aware bilateral pass on Cb & Cr (radius = 3, stronger in dark shadows)
    let mut cb_h = vec![0.0f32; n];
    let mut cr_h = vec![0.0f32; n];
    let weights = [0.25f32, 0.55, 0.85, 1.0, 0.85, 0.55, 0.25];

    cb_h.par_chunks_exact_mut(w)
        .zip(cr_h.par_chunks_exact_mut(w))
        .enumerate()
        .for_each(|(y, (cb_row, cr_row))| {
            let base = y * w;
            for x in 0..w {
                let cy = y_plane[base + x];
                let ccb = cb_plane[base + x];
                let ccr = cr_plane[base + x];
                // Stronger chroma tolerance in shadows where sensor chroma noise dominates
                let sigma_y = 0.045 + 0.08 * (1.0 - cy.clamp(0.0, 1.0));
                let sigma_c = 0.075 + 0.12 * (1.0 - cy.clamp(0.0, 1.0));
                let inv_2sy = 1.0 / (2.0 * sigma_y * sigma_y);
                let inv_2sc = 1.0 / (2.0 * sigma_c * sigma_c);

                let mut wsum = 0.0f32;
                let mut sb = 0.0f32;
                let mut sr = 0.0f32;
                for (k, &sw) in weights.iter().enumerate() {
                    let dx = k as isize - 3;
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

    // Vertical bilateral pass + reconstruct linear RGB (keep Y untouched!)
    img.data
        .par_chunks_exact_mut(w * 3)
        .enumerate()
        .for_each(|(y, out_row)| {
            let base = y * w;
            for x in 0..w {
                let cy = y_plane[base + x];
                let ccb = cb_h[base + x];
                let ccr = cr_h[base + x];
                let sigma_y = 0.045 + 0.08 * (1.0 - cy.clamp(0.0, 1.0));
                let sigma_c = 0.075 + 0.12 * (1.0 - cy.clamp(0.0, 1.0));
                let inv_2sy = 1.0 / (2.0 * sigma_y * sigma_y);
                let inv_2sc = 1.0 / (2.0 * sigma_c * sigma_c);

                let mut wsum = 0.0f32;
                let mut sb = 0.0f32;
                let mut sr = 0.0f32;
                for (k, &sw) in weights.iter().enumerate() {
                    let dy_off = k as isize - 3;
                    let ny = (y as isize + dy_off).clamp(0, (h - 1) as isize) as usize;
                    let idx = ny * w + x;
                    let dy = y_plane[idx] - cy;
                    let db = cb_h[idx] - ccb;
                    let dr = cr_h[idx] - ccr;
                    let rw = (-(dy * dy) * inv_2sy - (db * db + dr * dr) * inv_2sc).exp();
                    let wt = sw * rw;
                    wsum += wt;
                    sb += cb_h[idx] * wt;
                    sr += cr_h[idx] * wt;
                }
                let inv = 1.0 / wsum.max(1e-6);
                let fcb = sb * inv;
                let fcr = sr * inv;

                let r_c = (cy + fcr).max(0.0);
                let b_c = (cy + fcb).max(0.0);
                let g_c = ((cy - 0.299 * r_c - 0.114 * b_c) / 0.587).max(0.0);

                let o = x * 3;
                out_row[o] = from_f32(r_c * r_c * r_c);
                out_row[o + 1] = from_f32(g_c * g_c * g_c);
                out_row[o + 2] = from_f32(b_c * b_c * b_c);
            }
        });
}

/// Convert raw 16-bit Camera2 `RAW_SENSOR` bytes into calibrated, lens-shading-corrected,
/// chroma-denoised, demosaiced, highlight-safe, upright Linear sRGB `ImageBuf`.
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
        && meta.shading_gains.len() >= (meta.shading_cols as usize * meta.shading_rows as usize * 4);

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
/// (either single-frame or multi-frame ProRAW merged with >1.0 HDR highlight headroom)
/// into calibrated, upright, cropped Linear sRGB `ImageBuf`.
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

    let use_half = fast_half_res && meta.digital_zoom <= 1.35;
    let mut img = if use_half {
        demosaic_half_res(bayer, w, h, meta.cfa_pattern)
    } else {
        demosaic_malvar_he_cutler(bayer, w, h, meta.cfa_pattern)
    };

    let (wb_gains, cam_to_srgb) = compute_dng_color_transform(meta, wb_mode);
    let base_scale = if meta.baseline_exposure_scale > 0.05 && meta.baseline_exposure_scale.is_finite() {
        meta.baseline_exposure_scale
    } else {
        1.0
    };
    let post_raw_gain = (meta.post_raw_sensitivity_boost / 100.0).clamp(0.5, 16.0);
    let total_gain = base_scale * post_raw_gain;

    // For ProRAW multi-frame HDR bursts with a -2 EV highlight bracket, values up to ~3.5
    // carry true unclipped color — do NOT desaturate highlights prematurely at 0.90!
    let raw_clip_start = if is_hdr_merged { 3.30_f32 } else { 0.90_f32 };
    let raw_clip_end = if is_hdr_merged { 3.95_f32 } else { 1.02_f32 };
    let max_wb = wb_gains[0].max(wb_gains[1]).max(wb_gains[2]).max(1.0);

    img.data.par_chunks_exact_mut(3).for_each(|px| {
        let sr = to_f32(px[0]).max(0.0);
        let sg = to_f32(px[1]).max(0.0);
        let sb = to_f32(px[2]).max(0.0);

        let raw_max = sr.max(sg).max(sb);

        let mut wr = sr * wb_gains[0];
        let mut wg = sg * wb_gains[1];
        let mut wb = sb * wb_gains[2];

        if raw_max > raw_clip_start {
            let t = ((raw_max - raw_clip_start) / (raw_clip_end - raw_clip_start)).clamp(0.0, 1.0);
            let smooth_t = t * t * (3.0 - 2.0 * t);
            let neutral_v = (wr.max(wg).max(wb)).min(raw_max * max_wb * 0.72);
            let luma_est = (0.25 * wr + 0.55 * wg + 0.20 * wb).max(neutral_v);
            wr = wr * (1.0 - smooth_t) + luma_est * smooth_t;
            wg = wg * (1.0 - smooth_t) + luma_est * smooth_t;
            wb = wb * (1.0 - smooth_t) + luma_est * smooth_t;
        }

        wr *= total_gain;
        wg *= total_gain;
        wb *= total_gain;

        let r = (cam_to_srgb[0][0] * wr + cam_to_srgb[0][1] * wg + cam_to_srgb[0][2] * wb).max(0.0);
        let g = (cam_to_srgb[1][0] * wr + cam_to_srgb[1][1] * wg + cam_to_srgb[1][2] * wb).max(0.0);
        let b = (cam_to_srgb[2][0] * wr + cam_to_srgb[2][1] * wg + cam_to_srgb[2][2] * wb).max(0.0);

        px[0] = from_f32(r);
        px[1] = from_f32(g);
        px[2] = from_f32(b);
    });

    // Edge-preserving chroma denoise (gentle polish even after multi-frame merge, crucial for single-frame)
    if !is_hdr_merged {
        chroma_denoise_linear(&mut img);
    }

    let upright = rotate_image_buf(img, meta.rotation_deg);
    Ok(crop_center_ratio(upright, meta.digital_zoom))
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

fn demosaic_malvar_he_cutler(bayer: &[f32], w: usize, h: usize, cfa: u32) -> ImageBuf {
    let mut data = vec![from_f32(0.0); w * h * 3];

    #[inline]
    fn sample(bayer: &[f32], w: usize, h: usize, x: isize, y: isize) -> f32 {
        let cx = x.clamp(0, (w - 1) as isize) as usize;
        let cy = y.clamp(0, (h - 1) as isize) as usize;
        bayer[cy * w + cx]
    }

    data.par_chunks_exact_mut(w * 3)
        .enumerate()
        .for_each(|(y, out_row)| {
            let yi = y as isize;
            for x in 0..w {
                let xi = x as isize;
                let c = cfa_color(cfa, x, y);
                let center = bayer[y * w + x];

                let (r, g, b) = if c == 1 {
                    let left_is_red = cfa_color(cfa, x.saturating_sub(1), y) == 0
                        || (x == 0 && cfa_color(cfa, 1, y) == 0);

                    let c_l = sample(bayer, w, h, xi - 1, yi);
                    let c_r = sample(bayer, w, h, xi + 1, yi);
                    let c_u = sample(bayer, w, h, xi, yi - 1);
                    let c_d = sample(bayer, w, h, xi, yi + 1);

                    let c_ll = sample(bayer, w, h, xi - 2, yi);
                    let c_rr = sample(bayer, w, h, xi + 2, yi);
                    let c_uu = sample(bayer, w, h, xi, yi - 2);
                    let c_dd = sample(bayer, w, h, xi, yi + 2);

                    let c_ul = sample(bayer, w, h, xi - 1, yi - 1);
                    let c_ur = sample(bayer, w, h, xi + 1, yi - 1);
                    let c_dl = sample(bayer, w, h, xi - 1, yi + 1);
                    let c_dr = sample(bayer, w, h, xi + 1, yi + 1);

                    let horiz = (5.0 * center
                        + 4.0 * (c_l + c_r)
                        - (c_ll + c_rr + c_ul + c_ur + c_dl + c_dr)
                        + 0.5 * (c_uu + c_dd))
                        * 0.125;
                    let vert = (5.0 * center
                        + 4.0 * (c_u + c_d)
                        - (c_uu + c_dd + c_ul + c_ur + c_dl + c_dr)
                        + 0.5 * (c_ll + c_rr))
                        * 0.125;

                    if left_is_red {
                        (horiz.max(0.0), center, vert.max(0.0))
                    } else {
                        (vert.max(0.0), center, horiz.max(0.0))
                    }
                } else {
                    let c_l = sample(bayer, w, h, xi - 1, yi);
                    let c_r = sample(bayer, w, h, xi + 1, yi);
                    let c_u = sample(bayer, w, h, xi, yi - 1);
                    let c_d = sample(bayer, w, h, xi, yi + 1);

                    let c_ll = sample(bayer, w, h, xi - 2, yi);
                    let c_rr = sample(bayer, w, h, xi + 2, yi);
                    let c_uu = sample(bayer, w, h, xi, yi - 2);
                    let c_dd = sample(bayer, w, h, xi, yi + 2);

                    let c_ul = sample(bayer, w, h, xi - 1, yi - 1);
                    let c_ur = sample(bayer, w, h, xi + 1, yi - 1);
                    let c_dl = sample(bayer, w, h, xi - 1, yi + 1);
                    let c_dr = sample(bayer, w, h, xi + 1, yi + 1);

                    let g_val = (4.0 * center + 2.0 * (c_l + c_r + c_u + c_d)
                        - (c_ll + c_rr + c_uu + c_dd))
                        * 0.125;
                    let opp_val = (6.0 * center + 2.0 * (c_ul + c_ur + c_dl + c_dr)
                        - 1.5 * (c_ll + c_rr + c_uu + c_dd))
                        * 0.125;

                    if c == 0 {
                        (center, g_val.max(0.0), opp_val.max(0.0))
                    } else {
                        (opp_val.max(0.0), g_val.max(0.0), center)
                    }
                };

                let base = x * 3;
                out_row[base] = from_f32(r);
                out_row[base + 1] = from_f32(g);
                out_row[base + 2] = from_f32(b);
            }
        });

    ImageBuf::from_data(w as u32, h as u32, data)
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

    let mut out = vec![from_f32(0.0); dw * dh * 3];
    let rx = sw as f32 / dw as f32;
    let ry = sh as f32 / dh as f32;

    out.par_chunks_exact_mut(dw * 3)
        .enumerate()
        .for_each(|(dy, row)| {
            let sy0 = ((dy as f32 * ry).floor() as usize).min(sh - 1);
            let sy1 = (((dy + 1) as f32 * ry).ceil() as usize).clamp(sy0 + 1, sh);
            for dx in 0..dw {
                let sx0 = ((dx as f32 * rx).floor() as usize).min(sw - 1);
                let sx1 = (((dx + 1) as f32 * rx).ceil() as usize).clamp(sx0 + 1, sw);
                let mut sum = [0.0f32; 3];
                let mut cnt = 0.0f32;
                for sy in sy0..sy1 {
                    for sx in sx0..sx1 {
                        let i = (sy * sw + sx) * 3;
                        sum[0] += to_f32(img.data[i]);
                        sum[1] += to_f32(img.data[i + 1]);
                        sum[2] += to_f32(img.data[i + 2]);
                        cnt += 1.0;
                    }
                }
                let inv = 1.0 / cnt.max(1.0);
                let o = dx * 3;
                row[o] = from_f32(sum[0] * inv);
                row[o + 1] = from_f32(sum[1] * inv);
                row[o + 2] = from_f32(sum[2] * inv);
            }
        });

    ImageBuf::from_data(nw, nh, out)
}

/// Load a DNG/RAW/JPEG/PNG/TIFF file into linear sRGB `ImageBuf`.
/// Returns `(image, used_native_dng_wb_lock)`.
pub fn load_file_to_linear_srgb(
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

    // Native ProRAW merged half-float HDR Bayer archive (`LUMIF16B`):
    // preserves 12-frame DCT-Wiener denoising + >1.0 linear HDR highlights + Kelvin WB lock!
    if ext == "lraw" {
        if let Some(mp) = meta_path {
            if mp.exists() {
                let meta_str = std::fs::read_to_string(mp)
                    .map_err(|e| format!("read lraw meta: {e}"))?;
                let mut meta: RawCaptureMeta = serde_json::from_str(&meta_str)
                    .map_err(|e| format!("parse lraw meta: {e}"))?;
                let (w, h, mut bayer) = crate::burst_merge::load_merged_f16_bayer(input_path)?;
                meta.width = w;
                meta.height = h;
                crate::burst_merge::apply_lens_shading_to_norm_bayer(&mut bayer, &meta);
                let has_cm = meta.color_matrix1.len() >= 9;
                let img = develop_normalized_bayer(&bayer, &meta, wb_mode, true, fast_half_res)?;
                return Ok((img, has_cm));
            }
        }
        return Err("missing metadata sidecar for .lraw ProRAW negative".to_string());
    }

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

        // External RAW / OPPO Find X8 Master Mode RAW & RAW MAX DNG (with automatic EXIF orientation!)
        let img = load_dng_via_rawler(input_path)?;
        return Ok((crop_center_ratio(img, crop_zoom), false));
    }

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
    let img = ImageBuf::from_data(w, h, data);
    Ok((crop_center_ratio(img, crop_zoom), false))
}

fn load_dng_via_rawler(path: &Path) -> Result<ImageBuf, String> {
    use rawler::imgop::develop::{Intermediate, ProcessingStep, RawDevelop};

    let raw = rawler::decode_file(path).map_err(|e| format!("rawler decode failed: {e:?}"))?;
    let orientation = raw.orientation;
    let mut dev = RawDevelop::default();
    dev.steps.retain(|s| !matches!(s, ProcessingStep::SRgb));
    let inter = dev
        .develop_intermediate(&raw)
        .map_err(|e| format!("rawler develop failed: {e:?}"))?;

    let floor = |v: f32| from_f32(v.max(0.0));
    let img = match inter {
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

    // Apply DNG EXIF Orientation so portrait OPPO Master Mode DNGs are always upright!
    Ok(apply_rawler_orientation(img, orientation))
}

#[inline]
pub fn srgb_to_linear_f32(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}
