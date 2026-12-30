# Third-Party Notices & Attribution

This project is an independent open-source community project licensed under **GPL-3.0**.
It is **not** affiliated with, endorsed by, or connected to Lumi 400 (iOS), Eastman Kodak Company, Fujifilm Corporation, or OPPO.

## 1. `spektrafilm` (Andrea Volpato)
- **Upstream**: https://github.com/andreavolpato/spektrafilm
- **License**: Film and photographic paper profile datasets (`third_party/spektrafilm-rs/data/profiles/*.json`) are licensed under **Creative Commons Attribution-ShareAlike 4.0 International (CC BY-SA 4.0)**, copyright Andrea Volpato.
- **Modifications**: No spectral measurement tables were altered; profiles are bundled unmodified into Android assets for on-device spectral rendering.

## 2. `spektrafilm-rs` (turbasvin)
- **Upstream**: https://github.com/turbasvin/spektrafilm-rs
- **License**: **GNU General Public License v3.0 (GPL-3.0)**
- **Modifications** (documented in `patches/spektrafilm-rs-android.patch`):
  1. Gated `cblas` / `openblas-src` dependencies off for `target_os = "android"` in `spektrafilm-core` and `spektrafilm-gpu` so Android builds use the pure-Rust Rayon fallback instead of requiring cross-compiled OpenBLAS.
  2. Added a runtime check in `WgpuBackend::new()` verifying `max_compute_invocations_per_workgroup >= 1024` and `max_compute_workgroup_size_x >= 1024` before selecting the Vulkan compute backend, gracefully falling back to `CpuBackend` on lower-limit mobile GPUs.

## 3. `rawler` (dnglab)
- **Upstream**: https://github.com/dnglab/dnglab
- **License**: LGPL-2.1 / MIT (per crate license metadata).
- Used for decoding external `.dng` / RAW files (including OPPO Master Mode `RAW` and `RAW MAX` DNGs) into scene-referred linear RGB.
