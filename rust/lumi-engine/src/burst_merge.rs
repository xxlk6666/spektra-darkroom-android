//! ProRAW / Google HDR+ (Hasinoff et al. SIGGRAPH Asia 2016) pure-linear multi-frame
//! Bayer burst merging engine:
//! 1. Sharpest normal-exposure reference frame selection (green-channel gradient energy)
//! 2. 3-level coarse-to-fine pyramid tile alignment (preserves exact RGGB Bayer phase)
//! 3. Overlapping 16x16 raised-cosine Hann tiles + 2D DCT-II Wiener temporal shrinkage
//!    guided by Camera2's physical `SENSOR_NOISE_PROFILE` (zero ghosting on moving objects!)
//! 4. Pure linear `-2 EV` highlight-bracket fusion extending radiance beyond 1.0 (up to 4.0+)
//!    with ZERO halos or artificial local tone mapping — letting `spektrafilm-rs` roll off
//!    bright windows and skies organically through real Kodak/Fuji density curves!
//! 5. Compact `LUMI_F16B` half-float merged Bayer archival format so Darkroom re-develop
//!    preserves ALL 12-frame denoising + >1.0 HDR highlights + non-destructive Kelvin WB lock.

use std::f32::consts::PI;
use std::path::Path;
use std::sync::OnceLock;

use rayon::prelude::*;

use crate::raw_pipeline::RawCaptureMeta;

const TILE: usize = 16;
const HALF_TILE: usize = 8;
const LUMI_F16B_MAGIC: &[u8; 8] = b"LUMIF16B";

/// One captured Camera2 `RAW_SENSOR` frame inside an active streaming burst session.
pub struct BurstFrame {
    pub samples: Vec<u16>,
    pub exposure_ns: i64,
    pub iso: i32,
    pub post_raw_boost: f32,
    pub black_level: [f32; 4],
    pub noise_s: f32,
    pub noise_o: f32,
    pub is_bracket: bool,
}

pub struct BurstSession {
    pub width: usize,
    pub height: usize,
    pub cfa_pattern: u32,
    pub white_level: f32,
    pub frames: Vec<BurstFrame>,
}

impl BurstSession {
    pub fn new(width: usize, height: usize, cfa_pattern: u32, white_level: f32) -> Self {
        Self {
            width,
            height,
            cfa_pattern,
            white_level: white_level.max(255.0),
            frames: Vec::with_capacity(12),
        }
    }

    /// Unpack a Camera2 `RAW_SENSOR` byte plane (respecting `row_stride`) into compact `u16`s.
    #[allow(clippy::too_many_arguments)]
    pub fn push_raw_bytes(
        &mut self,
        raw_bytes: &[u8],
        row_stride: usize,
        exposure_ns: i64,
        iso: i32,
        post_raw_boost: f32,
        black_level: [f32; 4],
        noise_s: f32,
        noise_o: f32,
        is_bracket: bool,
    ) -> Result<usize, String> {
        let w = self.width;
        let h = self.height;
        let stride = if row_stride >= w * 2 { row_stride } else { w * 2 };
        let needed = (h - 1) * stride + w * 2;
        if raw_bytes.len() < needed {
            return Err(format!(
                "burst frame buffer too small: {} < {needed}",
                raw_bytes.len()
            ));
        }

        let mut samples = vec![0u16; w * h];
        samples
            .par_chunks_exact_mut(w)
            .enumerate()
            .for_each(|(y, row)| {
                let off = y * stride;
                let src = &raw_bytes[off..off + w * 2];
                for x in 0..w {
                    row[x] = u16::from_le_bytes([src[x * 2], src[x * 2 + 1]]);
                }
            });

        self.frames.push(BurstFrame {
            samples,
            exposure_ns: exposure_ns.max(1_000),
            iso: iso.max(25),
            post_raw_boost: post_raw_boost.clamp(50.0, 1600.0),
            black_level,
            noise_s: noise_s.max(0.0),
            noise_o: noise_o.max(0.0),
            is_bracket,
        });
        Ok(self.frames.len())
    }
}

/// Precomputed orthonormal 16x16 1D DCT-II basis matrix and 16-tap raised-cosine Hann window.
struct DctTables {
    cos: [[f32; TILE]; TILE],
    hann_2d: [[f32; TILE]; TILE],
}

fn dct_tables() -> &'static DctTables {
    static TABLES: OnceLock<DctTables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut cos = [[0.0f32; TILE]; TILE];
        let s0 = (1.0 / TILE as f32).sqrt();
        let sk = (2.0 / TILE as f32).sqrt();
        for k in 0..TILE {
            let scale = if k == 0 { s0 } else { sk };
            for n in 0..TILE {
                let angle = PI * (2 * n + 1) as f32 * k as f32 / (2.0 * TILE as f32);
                cos[k][n] = scale * angle.cos();
            }
        }
        // Periodic raised-cosine Hann window: w(i) + w(i + HALF_TILE) == 1.0 EXACTLY!
        let mut hann_1d = [0.0f32; TILE];
        for i in 0..TILE {
            hann_1d[i] = 0.5 - 0.5 * (2.0 * PI * (i as f32 + 0.5) / TILE as f32).cos();
        }
        let mut hann_2d = [[0.0f32; TILE]; TILE];
        for y in 0..TILE {
            for x in 0..TILE {
                hann_2d[y][x] = hann_1d[y] * hann_1d[x];
            }
        }
        DctTables { cos, hann_2d }
    })
}

#[inline]
fn dct2_16x16(input: &[[f32; TILE]; TILE], out: &mut [[f32; TILE]; TILE]) {
    let c = &dct_tables().cos;
    let mut tmp = [[0.0f32; TILE]; TILE];
    // Horizontal 1D DCT
    for y in 0..TILE {
        let row = &input[y];
        for k in 0..TILE {
            let ck = &c[k];
            let mut sum = 0.0f32;
            for n in 0..TILE {
                sum += ck[n] * row[n];
            }
            tmp[y][k] = sum;
        }
    }
    // Vertical 1D DCT
    for x in 0..TILE {
        for k in 0..TILE {
            let ck = &c[k];
            let mut sum = 0.0f32;
            for n in 0..TILE {
                sum += ck[n] * tmp[n][x];
            }
            out[k][x] = sum;
        }
    }
}

#[inline]
fn idct2_16x16(input: &[[f32; TILE]; TILE], out: &mut [[f32; TILE]; TILE]) {
    let c = &dct_tables().cos;
    let mut tmp = [[0.0f32; TILE]; TILE];
    // Horizontal 1D IDCT (transpose of orthonormal DCT matrix)
    for y in 0..TILE {
        let row = &input[y];
        for n in 0..TILE {
            let mut sum = 0.0f32;
            for k in 0..TILE {
                sum += c[k][n] * row[k];
            }
            tmp[y][n] = sum;
        }
    }
    // Vertical 1D IDCT
    for x in 0..TILE {
        for n in 0..TILE {
            let mut sum = 0.0f32;
            for k in 0..TILE {
                sum += c[k][n] * tmp[k][x];
            }
            out[n][x] = sum;
        }
    }
}

struct LumaPyramid {
    w0: usize,
    h0: usize,
    l0: Vec<f32>,
    w1: usize,
    h1: usize,
    l1: Vec<f32>,
    w2: usize,
    h2: usize,
    l2: Vec<f32>,
}

fn downsample_2x(src: &[f32], w: usize, h: usize) -> (usize, usize, Vec<f32>) {
    let dw = (w / 2).max(1);
    let dh = (h / 2).max(1);
    let mut dst = vec![0.0f32; dw * dh];
    dst.par_chunks_exact_mut(dw).enumerate().for_each(|(y, row)| {
        let sy0 = (y * 2).min(h - 1);
        let sy1 = (sy0 + 1).min(h - 1);
        for x in 0..dw {
            let sx0 = (x * 2).min(w - 1);
            let sx1 = (sx0 + 1).min(w - 1);
            row[x] = 0.25
                * (src[sy0 * w + sx0]
                    + src[sy0 * w + sx1]
                    + src[sy1 * w + sx0]
                    + src[sy1 * w + sx1]);
        }
    });
    (dw, dh, dst)
}

/// Build 3-level luma pyramid directly from a normalized Bayer plane (level 0 = 2x2 RGGB quads).
fn build_pyramid(norm_bayer: &[f32], w: usize, h: usize) -> LumaPyramid {
    let w0 = w / 2;
    let h0 = h / 2;
    let mut l0 = vec![0.0f32; w0 * h0];
    l0.par_chunks_exact_mut(w0).enumerate().for_each(|(qy, row)| {
        let y0 = qy * 2;
        let y1 = y0 + 1;
        for qx in 0..w0 {
            let x0 = qx * 2;
            row[qx] = 0.25
                * (norm_bayer[y0 * w + x0]
                    + norm_bayer[y0 * w + x0 + 1]
                    + norm_bayer[y1 * w + x0]
                    + norm_bayer[y1 * w + x0 + 1]);
        }
    });
    let (w1, h1, l1) = downsample_2x(&l0, w0, h0);
    let (w2, h2, l2) = downsample_2x(&l1, w1, h1);
    LumaPyramid {
        w0,
        h0,
        l0,
        w1,
        h1,
        l1,
        w2,
        h2,
        l2,
    }
}

/// Measure central sharpness on 2x2 luma plane so the sharpest handheld frame becomes reference.
fn measure_sharpness(pyr: &LumaPyramid) -> f64 {
    let w = pyr.w0;
    let h = pyr.h0;
    let x0 = w / 4;
    let x1 = (w * 3 / 4).max(x0 + 2).min(w - 1);
    let y0 = h / 4;
    let y1 = (h * 3 / 4).max(y0 + 2).min(h - 1);
    let sum: f64 = (y0..y1)
        .into_par_iter()
        .map(|y| {
            let mut row_s = 0.0f64;
            let row = y * w;
            for x in x0..x1 {
                let c = pyr.l0[row + x];
                let dx = pyr.l0[row + x + 1] - c;
                let dy = pyr.l0[row + w + x] - c;
                row_s += (dx * dx + dy * dy) as f64;
            }
            row_s
        })
        .sum();
    sum
}

/// L1 block-matching search on one pyramid level around `(base_dx, base_dy)`.
#[allow(clippy::too_many_arguments)]
fn search_shift_level(
    ref_img: &[f32],
    alt_img: &[f32],
    w: usize,
    h: usize,
    tx: usize,
    ty: usize,
    patch: usize,
    base_dx: isize,
    base_dy: isize,
    radius: isize,
    alt_scale: f32,
) -> (isize, isize) {
    let mut best_dx = base_dx;
    let mut best_dy = base_dy;
    let mut best_err = f32::MAX;

    let step = if patch >= 16 { 2 } else { 1 };
    for dy in (base_dy - radius)..=(base_dy + radius) {
        for dx in (base_dx - radius)..=(base_dx + radius) {
            let mut err = 0.0f32;
            let mut cnt = 0usize;
            let mut py = 0;
            while py < patch {
                let ry = ty + py;
                if ry >= h {
                    break;
                }
                let ay = (ry as isize + dy).clamp(0, (h - 1) as isize) as usize;
                let mut px = 0;
                while px < patch {
                    let rx = tx + px;
                    if rx >= w {
                        break;
                    }
                    let ax = (rx as isize + dx).clamp(0, (w - 1) as isize) as usize;
                    let rv = ref_img[ry * w + rx].min(0.95);
                    let av = (alt_img[ay * w + ax] * alt_scale).min(0.95);
                    err += (rv - av).abs();
                    cnt += 1;
                    px += step;
                }
                py += step;
            }
            let norm_err = if cnt > 0 { err / cnt as f32 } else { f32::MAX };
            // Tiny tie-breaker preferring smaller shifts when flat
            let reg = ((dx * dx + dy * dy) as f32) * 1e-6;
            if norm_err + reg < best_err {
                best_err = norm_err + reg;
                best_dx = dx;
                best_dy = dy;
            }
        }
    }
    (best_dx, best_dy)
}

/// Coarse-to-fine 3-level alignment returning quad-space shift `(dx_q, dy_q)`.
/// Full-resolution Bayer shift is `(dx_q * 2, dy_q * 2)` — strictly preserving CFA pattern!
fn align_tile_coarse_to_fine(
    ref_pyr: &LumaPyramid,
    alt_pyr: &LumaPyramid,
    qx: usize,
    qy: usize,
    alt_scale: f32,
) -> (isize, isize) {
    // Level 2 (1/4 of quad res = 1/8 of full Bayer res): ±4 => ±32 full-res px search!
    let (dx2, dy2) = search_shift_level(
        &ref_pyr.l2,
        &alt_pyr.l2,
        ref_pyr.w2,
        ref_pyr.h2,
        (qx / 4).min(ref_pyr.w2.saturating_sub(4)),
        (qy / 4).min(ref_pyr.h2.saturating_sub(4)),
        4,
        0,
        0,
        4,
        alt_scale,
    );
    // Level 1 (1/2 of quad res): ±2 refinement
    let (dx1, dy1) = search_shift_level(
        &ref_pyr.l1,
        &alt_pyr.l1,
        ref_pyr.w1,
        ref_pyr.h1,
        (qx / 2).min(ref_pyr.w1.saturating_sub(8)),
        (qy / 2).min(ref_pyr.h1.saturating_sub(8)),
        8,
        dx2 * 2,
        dy2 * 2,
        2,
        alt_scale,
    );
    // Level 0 (full quad res = exact 2-px Bayer step): ±2 refinement
    search_shift_level(
        &ref_pyr.l0,
        &alt_pyr.l0,
        ref_pyr.w0,
        ref_pyr.h0,
        qx.min(ref_pyr.w0.saturating_sub(TILE)),
        qy.min(ref_pyr.h0.saturating_sub(TILE)),
        TILE,
        dx1 * 2,
        dy1 * 2,
        2,
        alt_scale,
    )
}

/// Output of multi-frame ProRAW/HDR+ Bayer merge.
pub struct MergedBurstResult {
    /// Merged linear Bayer plane (`width * height`). May exceed `1.0` (up to `4.0+`)
    /// when a `-2 EV` highlight bracket frame recovers clipped windows/lights!
    pub bayer: Vec<f32>,
    pub width: usize,
    pub height: usize,
    pub reference_idx: usize,
    pub merged_normal_count: usize,
    pub merged_bracket_count: usize,
}

/// Merge all frames in `BurstSession` using Hasinoff-2016 2D-DCT Wiener temporal merge
/// plus pure linear `-2 EV` highlight extension.
pub fn merge_burst(session: &BurstSession) -> Result<MergedBurstResult, String> {
    if session.frames.is_empty() {
        return Err("empty burst session".to_string());
    }
    let w = session.width;
    let h = session.height;
    let white = session.white_level;

    // 1. Normalize each raw frame to black-subtracted [0..1] linear Bayer
    let norm_planes: Vec<Vec<f32>> = session
        .frames
        .iter()
        .map(|f| {
            let mut plane = vec![0.0f32; w * h];
            plane
                .par_chunks_exact_mut(w)
                .enumerate()
                .for_each(|(y, row)| {
                    let y_bit = (y & 1) << 1;
                    let src_row = &f.samples[y * w..(y + 1) * w];
                    for x in 0..w {
                        let bl = f.black_level[y_bit | (x & 1)];
                        let denom = (white - bl).max(1.0);
                        row[x] = ((src_row[x] as f32 - bl) / denom).max(0.0);
                    }
                });
            plane
        })
        .collect();

    // Fast path: single frame
    if session.frames.len() == 1 {
        return Ok(MergedBurstResult {
            bayer: norm_planes.into_iter().next().unwrap(),
            width: w,
            height: h,
            reference_idx: 0,
            merged_normal_count: 1,
            merged_bracket_count: 0,
        });
    }

    // 2. Build 3-level luma pyramids for alignment & pick sharpest normal-exposure frame
    let pyramids: Vec<LumaPyramid> = norm_planes
        .iter()
        .map(|p| build_pyramid(p, w, h))
        .collect();

    let normal_indices: Vec<usize> = session
        .frames
        .iter()
        .enumerate()
        .filter(|(_, f)| !f.is_bracket)
        .map(|(i, _)| i)
        .collect();

    // Pick the sharpest among the first 3 normal frames (exact Google HDR+ strategy:
    // minimizes shutter lag & avoids picking a late frame if the user lowered the phone).
    let ref_idx = if normal_indices.is_empty() {
        0
    } else {
        normal_indices
            .iter()
            .take(3)
            .copied()
            .max_by(|&a, &b| {
                measure_sharpness(&pyramids[a])
                    .partial_cmp(&measure_sharpness(&pyramids[b]))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .unwrap_or(0)
    };

    let ref_frame = &session.frames[ref_idx];
    let ref_ev_prod = (ref_frame.exposure_ns as f64)
        * (ref_frame.iso as f64)
        * (ref_frame.post_raw_boost as f64 / 100.0);

    // Separate alternate normal frames vs underexposed highlight-bracket frames
    let mut alt_normal: Vec<(usize, f32)> = Vec::new();
    let mut brackets: Vec<(usize, f32)> = Vec::new();
    for (i, f) in session.frames.iter().enumerate() {
        if i == ref_idx {
            continue;
        }
        let ev_prod = (f.exposure_ns as f64) * (f.iso as f64) * (f.post_raw_boost as f64 / 100.0);
        let ratio = (ref_ev_prod / ev_prod.max(1.0)) as f32;
        if f.is_bracket || ratio > 1.75 {
            brackets.push((i, ratio.clamp(1.5, 16.0)));
        } else {
            alt_normal.push((i, ratio.clamp(0.5, 2.0)));
        }
    }

    // Physical sensor noise parameters (S, O) from Camera2 `SENSOR_NOISE_PROFILE`,
    // with safe ISO-scaled fallback when HAL reports zeros.
    let (noise_s, noise_o) = if ref_frame.noise_s > 1e-8 || ref_frame.noise_o > 1e-10 {
        (ref_frame.noise_s, ref_frame.noise_o)
    } else {
        let iso_scale = (ref_frame.iso as f32 / 100.0).max(0.5);
        (1.8e-4 * iso_scale, 3.0e-6 * iso_scale * iso_scale)
    };

    // 3. Tile grid over 2x2 RGGB quads with 50% overlap (step = HALF_TILE = 8)
    let qw = w / 2;
    let qh = h / 2;
    let tiles_x = ((qw.saturating_sub(1)) / HALF_TILE) + 1;
    let tiles_y = ((qh.saturating_sub(1)) / HALF_TILE) + 1;
    let n_normal = (1 + alt_normal.len()) as f32;
    let tables = dct_tables();

    // Merge each overlapping tile row in parallel (each tile computes its own alignments & DCTs)
    struct TileOut {
        qx0: usize,
        qy0: usize,
        /// 4 Bayer subchannels (0:(0,0), 1:(1,0), 2:(0,1), 3:(1,1)) each TILE x TILE
        sub: [[[f32; TILE]; TILE]; 4],
    }

    let tile_coords: Vec<(usize, usize)> = (0..tiles_y)
        .flat_map(|ty| (0..tiles_x).map(move |tx| (tx * HALF_TILE, ty * HALF_TILE)))
        .collect();

    let merged_tiles: Vec<TileOut> = tile_coords
        .into_par_iter()
        .map(|(qx0, qy0)| {
            // Align every alternate normal frame & bracket frame for this tile
            let normal_shifts: Vec<(usize, f32, isize, isize)> = alt_normal
                .iter()
                .map(|&(idx, scale)| {
                    let (dx, dy) = align_tile_coarse_to_fine(
                        &pyramids[ref_idx],
                        &pyramids[idx],
                        qx0,
                        qy0,
                        scale,
                    );
                    (idx, scale, dx, dy)
                })
                .collect();

            let bracket_shifts: Vec<(usize, f32, isize, isize)> = brackets
                .iter()
                .map(|&(idx, scale)| {
                    let (dx, dy) = align_tile_coarse_to_fine(
                        &pyramids[ref_idx],
                        &pyramids[idx],
                        qx0,
                        qy0,
                        scale,
                    );
                    (idx, scale, dx, dy)
                })
                .collect();

            let mut sub_out = [[[0.0f32; TILE]; TILE]; 4];

            // Process each of the 4 Bayer phases independently so CFA channels never mix!
            for phase in 0..4 {
                let px_off = phase & 1;
                let py_off = (phase >> 1) & 1;

                // Extract reference tile & compute mean brightness for physical shot-noise variance
                let mut ref_tile = [[0.0f32; TILE]; TILE];
                let mut mean = 0.0f32;
                for y in 0..TILE {
                    let by = ((qy0 + y).min(qh - 1)) * 2 + py_off;
                    let row_off = by * w;
                    for x in 0..TILE {
                        let bx = ((qx0 + x).min(qw - 1)) * 2 + px_off;
                        let v = norm_planes[ref_idx][row_off + bx];
                        ref_tile[y][x] = v;
                        mean += v;
                    }
                }
                mean /= (TILE * TILE) as f32;

                // Orthonormal 2D DCT preserves noise variance per coefficient!
                let base_var = (noise_s * mean.max(0.005) + noise_o).max(1e-7);

                let mut merged_spatial = if normal_shifts.is_empty() {
                    ref_tile
                } else {
                    let mut ref_dct = [[0.0f32; TILE]; TILE];
                    dct2_16x16(&ref_tile, &mut ref_dct);

                    let mut diff_accum = [[0.0f32; TILE]; TILE];
                    let mut alt_tile = [[0.0f32; TILE]; TILE];
                    let mut alt_dct = [[0.0f32; TILE]; TILE];

                    for &(idx, scale, dx, dy) in &normal_shifts {
                        let plane = &norm_planes[idx];
                        for y in 0..TILE {
                            let aq_y = ((qy0 + y) as isize + dy).clamp(0, (qh - 1) as isize) as usize;
                            let by = aq_y * 2 + py_off;
                            let row_off = by * w;
                            for x in 0..TILE {
                                let aq_x = ((qx0 + x) as isize + dx).clamp(0, (qw - 1) as isize) as usize;
                                let bx = aq_x * 2 + px_off;
                                alt_tile[y][x] = plane[row_off + bx] * scale;
                            }
                        }
                        dct2_16x16(&alt_tile, &mut alt_dct);

                        // Hasinoff 2016 Wiener temporal shrinkage per DCT frequency bin:
                        // T_merged = T_0 + (1/N) * sum_{k=1..N-1} (1 - A_k) * (T_k - T_0)
                        for ky in 0..TILE {
                            for kx in 0..TILE {
                                let diff = alt_dct[ky][kx] - ref_dct[ky][kx];
                                let d2 = diff * diff;
                                let freq_factor = if ky == 0 && kx == 0 {
                                    6.0f32
                                } else {
                                    10.0f32
                                };
                                let thresh = freq_factor * base_var;
                                let shrink = d2 / (d2 + thresh);
                                diff_accum[ky][kx] += (1.0 - shrink) * diff;
                            }
                        }
                    }

                    // Combine T_0 + diff_accum / N + gentle high-frequency spatial Wiener polish
                    let inv_n = 1.0 / n_normal;
                    let merged_var = base_var * inv_n;
                    let spatial_k = if ref_frame.iso >= 400 { 1.35f32 } else { 0.45f32 };
                    let mut merged_dct = [[0.0f32; TILE]; TILE];
                    for ky in 0..TILE {
                        for kx in 0..TILE {
                            let mut c = ref_dct[ky][kx] + diff_accum[ky][kx] * inv_n;
                            if ky + kx >= 4 {
                                let c2 = c * c;
                                c *= c2 / (c2 + spatial_k * merged_var);
                            }
                            merged_dct[ky][kx] = c;
                        }
                    }

                    let mut spatial = [[0.0f32; TILE]; TILE];
                    idct2_16x16(&merged_dct, &mut spatial);
                    spatial
                };

                // 4. Pure Linear HDR Highlight Fusion from `-2 EV` bracket frame(s):
                // Anywhere the normal exposure approaches saturation (> 0.78), smoothly blend
                // in unclipped linear scene light (up to 4.0+) from the aligned bracket frame!
                if !bracket_shifts.is_empty() {
                    let (b_idx, b_scale, b_dx, b_dy) = bracket_shifts[0];
                    let b_plane = &norm_planes[b_idx];
                    for y in 0..TILE {
                        let aq_y = ((qy0 + y) as isize + b_dy).clamp(0, (qh - 1) as isize) as usize;
                        let by = aq_y * 2 + py_off;
                        let row_off = by * w;
                        for x in 0..TILE {
                            let v_norm = merged_spatial[y][x].max(0.0);
                            if v_norm > 0.76 {
                                let aq_x = ((qx0 + x) as isize + b_dx).clamp(0, (qw - 1) as isize) as usize;
                                let bx = aq_x * 2 + px_off;
                                let v_br_raw = b_plane[row_off + bx];
                                let v_br_lin = v_br_raw * b_scale;
                                // Reject moving outliers (if bracket is dramatically darker than ref)
                                if v_br_lin >= v_norm * 0.72 {
                                    let t = ((v_norm - 0.76) / (0.94 - 0.76)).clamp(0.0, 1.0);
                                    let smooth = t * t * (3.0 - 2.0 * t);
                                    merged_spatial[y][x] =
                                        v_norm * (1.0 - smooth) + v_br_lin.max(v_norm) * smooth;
                                }
                            }
                        }
                    }
                }

                sub_out[phase] = merged_spatial;
            }

            TileOut {
                qx0,
                qy0,
                sub: sub_out,
            }
        })
        .collect();

    // 5. Overlap-add with raised-cosine Hann window + exact weight normalization
    let mut bayer_accum = vec![0.0f32; w * h];
    let mut weight_accum = vec![0.0f32; w * h];

    for tile in &merged_tiles {
        for phase in 0..4 {
            let px_off = phase & 1;
            let py_off = (phase >> 1) & 1;
            let sub = &tile.sub[phase];
            for y in 0..TILE {
                let qy = tile.qy0 + y;
                if qy >= qh {
                    continue;
                }
                let by = qy * 2 + py_off;
                let row_off = by * w;
                for x in 0..TILE {
                    let qx = tile.qx0 + x;
                    if qx >= qw {
                        continue;
                    }
                    let bx = qx * 2 + px_off;
                    let wt = tables.hann_2d[y][x];
                    let idx = row_off + bx;
                    bayer_accum[idx] += sub[y][x].max(0.0) * wt;
                    weight_accum[idx] += wt;
                }
            }
        }
    }

    bayer_accum
        .par_iter_mut()
        .zip(weight_accum.par_iter())
        .for_each(|(v, &wt)| {
            if wt > 1e-6 {
                *v = (*v / wt).max(0.0);
            }
        });

    Ok(MergedBurstResult {
        bayer: bayer_accum,
        width: w,
        height: h,
        reference_idx: ref_idx,
        merged_normal_count: 1 + alt_normal.len(),
        merged_bracket_count: brackets.len(),
    })
}

/// Save a merged linear floating-point Bayer plane (supporting >1.0 HDR values!) as a
/// compact IEEE-754 half-float (`f16`) archive (`LUMI_F16B` header + `w * h * 2` bytes).
pub fn save_merged_f16_bayer(path: &Path, bayer: &[f32], width: u32, height: u32) -> Result<(), String> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut out = Vec::with_capacity(16 + bayer.len() * 2);
    out.extend_from_slice(LUMI_F16B_MAGIC);
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    let f16_bytes: Vec<u8> = bayer
        .par_iter()
        .flat_map_iter(|&v| half::f16::from_f32(v.max(0.0)).to_le_bytes())
        .collect();
    out.extend_from_slice(&f16_bytes);

    let mut file = std::fs::File::create(path).map_err(|e| format!("create merged bayer: {e}"))?;
    file.write_all(&out).map_err(|e| format!("write merged bayer: {e}"))
}

/// Load a `LUMI_F16B` merged HDR Bayer archive back into linear `f32` Bayer samples.
pub fn load_merged_f16_bayer(path: &Path) -> Result<(u32, u32, Vec<f32>), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("read merged bayer: {e}"))?;
    if bytes.len() < 16 || &bytes[0..8] != LUMI_F16B_MAGIC {
        return Err("invalid LUMIF16B magic".to_string());
    }
    let width = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    let height = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
    let count = (width as usize) * (height as usize);
    if bytes.len() < 16 + count * 2 {
        return Err("truncated LUMIF16B file".to_string());
    }
    let payload = &bytes[16..16 + count * 2];
    let bayer: Vec<f32> = payload
        .par_chunks_exact(2)
        .map(|c| half::f16::from_le_bytes([c[0], c[1]]).to_f32().max(0.0))
        .collect();
    Ok((width, height, bayer))
}

/// Helper to build `RawCaptureMeta`-compatible normalized linear Bayer directly from a merged
/// plane (also used for non-destructive Darkroom re-develop of `LUMI_F16B` files).
pub fn apply_lens_shading_to_norm_bayer(bayer: &mut [f32], meta: &RawCaptureMeta) {
    let w = meta.width as usize;
    let h = meta.height as usize;
    if bayer.len() != w * h {
        return;
    }
    let cols = meta.shading_cols as usize;
    let rows = meta.shading_rows as usize;
    if cols < 2 || rows < 2 || meta.shading_gains.len() < cols * rows * 4 {
        return;
    }
    bayer.par_chunks_exact_mut(w).enumerate().for_each(|(y, row)| {
        for x in 0..w {
            let ch = crate::raw_pipeline::shading_channel_pub(meta.cfa_pattern, x, y);
            let gain = crate::raw_pipeline::sample_lens_shading_pub(meta, x, y, ch);
            row[x] *= gain;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_test_bayer(w: usize, h: usize, dx: isize, dy: isize, scale: f32, noise_std: f32, seed: u64) -> Vec<u16> {
        // Deterministic LCG PRNG for reproducible tests
        let mut st = seed.wrapping_add(1);
        let mut next_gauss = || -> f32 {
            let mut s = 0.0f32;
            for _ in 0..6 {
                st = st.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                let u = ((st >> 33) as f32) / (u32::MAX as f32 * 0.5);
                s += u - 0.5;
            }
            s * 1.414
        };
        let white = 4095.0f32;
        let bl = 64.0f32;
        let mut out = vec![0u16; w * h];
        for y in 0..h {
            for x in 0..w {
                let sx = (x as isize - dx).clamp(0, (w - 1) as isize) as usize;
                let sy = (y as isize - dy).clamp(0, (h - 1) as isize) as usize;
                // Dim room (0.08) + crisp midtone box (0.35) + bright window (2.6 linear!)
                let true_lin = if sx < 48 && sy < 48 {
                    2.6
                } else if sx >= 72 && sx < 136 && sy >= 56 && sy < 120 {
                    0.35
                } else {
                    0.08
                };
                let exposed = (true_lin * scale + next_gauss() * noise_std).clamp(0.0, 1.0);
                out[y * w + x] = (bl + exposed * (white - bl)).round().clamp(0.0, white) as u16;
            }
        }
        out
    }

    #[test]
    fn test_proraw_denoise_antighost_and_hdr_recovery() {
        let w = 192;
        let h = 160;
        let mut session = BurstSession::new(w, h, 0, 4095.0);

        // 11 noisy normal frames with handheld shifts + 1 frame with a moving bright ghost object!
        let shifts = [
            (0, 0),
            (4, -2),
            (-4, 2),
            (6, 4),
            (-2, -4),
            (2, 2),
            (-6, 0),
            (4, 4),
            (-4, -2),
            (0, 4),
            (2, -2),
        ];
        for (i, &(dx, dy)) in shifts.iter().enumerate() {
            let mut samples = make_test_bayer(w, h, dx, dy, 1.0, 0.055, 1000 + i as u64);
            // Inject a bright moving outlier object ONLY in frame 5 (guaranteed alternate frame)
            if i == 5 {
                for y in 128..154 {
                    for x in 152..184 {
                        samples[y * w + x] = 3900;
                    }
                }
            }
            session.frames.push(BurstFrame {
                samples,
                exposure_ns: 20_000_000,
                iso: 800,
                post_raw_boost: 100.0,
                black_level: [64.0; 4],
                noise_s: 0.002,
                noise_o: 0.0025,
                is_bracket: false,
            });
        }

        // +1 underexposed -2 EV bracket frame (exposure_ns / 4 -> captures bright 2.6 window unclipped!)
        let br_samples = make_test_bayer(w, h, 2, -2, 0.25, 0.015, 9999);
        session.frames.push(BurstFrame {
            samples: br_samples,
            exposure_ns: 5_000_000,
            iso: 800,
            post_raw_boost: 100.0,
            black_level: [64.0; 4],
            noise_s: 0.002,
            noise_o: 0.0025,
            is_bracket: true,
        });

        let merged = merge_burst(&session).expect("merge_burst");
        assert_eq!(merged.merged_normal_count, 11);
        assert_eq!(merged.merged_bracket_count, 1);

        // 1. Check noise reduction in dim flat background (x: 150..180, y: 10..40, true=0.08)
        let ref_f = &session.frames[merged.reference_idx];
        let mut ref_sq = 0.0f64;
        let mut mrg_sq = 0.0f64;
        let mut n = 0usize;
        for y in 12..42 {
            for x in 148..178 {
                let rv = ((ref_f.samples[y * w + x] as f32 - 64.0) / (4095.0 - 64.0)).max(0.0);
                let mv = merged.bayer[y * w + x];
                ref_sq += ((rv - 0.08) as f64).powi(2);
                mrg_sq += ((mv - 0.08) as f64).powi(2);
                n += 1;
            }
        }
        let ref_rms = (ref_sq / n as f64).sqrt();
        let mrg_rms = (mrg_sq / n as f64).sqrt();
        println!("ProRAW noise test: single_rms={ref_rms:.4} -> merged_rms={mrg_rms:.4} ({:.2}x cleaner)", ref_rms / mrg_rms);
        assert!(
            mrg_rms < ref_rms * 0.45,
            "11-frame merge must slash noise by >2.2x: single={ref_rms:.4}, merged={mrg_rms:.4}"
        );

        // 2. Check anti-ghosting where moving bright box appeared in alternate frame 5
        assert_ne!(merged.reference_idx, 5, "frame 5 should be an alternate frame");
        let mut ghost_mean = 0.0f32;
        let mut g_cnt = 0usize;
        for y in 132..150 {
            for x in 156..180 {
                ghost_mean += merged.bayer[y * w + x];
                g_cnt += 1;
            }
        }
        ghost_mean /= g_cnt as f32;
        println!("Anti-ghost region mean (true=0.08, ghost was 0.95): {ghost_mean:.4}");
        assert!(
            ghost_mean < 0.14,
            "Moving outlier must be rejected without ghosting: got {ghost_mean:.4}"
        );

        // 3. Check pure linear HDR highlight recovery inside bright window (x: 10..36, y: 10..36, true=2.6!)
        let mut win_mean = 0.0f32;
        let mut w_cnt = 0usize;
        for y in 10..36 {
            for x in 10..36 {
                win_mean += merged.bayer[y * w + x];
                w_cnt += 1;
            }
        }
        win_mean /= w_cnt as f32;
        println!("Linear HDR window mean (clipped=1.0, true=2.6): {win_mean:.3}");
        assert!(
            win_mean > 2.1 && win_mean < 3.0,
            "Linear HDR bracket must recover bright window > 2.1: got {win_mean:.3}"
        );
    }
}
