# Spektra Darkroom Android

一款面向 **Android（重点适配 OPPO Find X8 / Android 16）** 的物理光谱胶片相机与数字暗房应用。

它不是传统 LUT 贴片滤镜，而是将开源物理光谱胶片模拟引擎 **[spektrafilm-rs](https://github.com/turbasvin/spektrafilm-rs)**（基于 Andrea Volpato 的 **[spektrafilm](https://github.com/andreavolpato/spektrafilm)** 实测胶片与相纸数据手册）完整移植到 Android `arm64-v8a`（支持 Vulkan GPU 加速 + 16KB 内存页对齐），结合纯线性 RAW 采集与 OPPO 原生大师模式 DNG 伴侣工作流，还原“先成负片、再经放大机印相到相纸”的真实暗房体验。

> **English Summary**: Physically-based spectral analog film camera & digital darkroom for Android (`arm64-v8a`, Vulkan `wgpu` + Rayon CPU fallback, 16KB page-aligned for Android 15/16), powered by `spektrafilm-rs` and `rawler`. Tuned for OPPO Find X8 with both a native Camera2 linear `RAW_SENSOR` pipeline and a seamless OPPO Master Mode (`RAW` / `RAW MAX`) DNG companion workflow.

---

## 下载安装（Releases）

前往本仓库 **[Releases](https://github.com/xxlk6666/spektra-darkroom-android/releases)** 下载最新版 `Lumi400-FindX8-v6.0-arm64.apk` 直接安装（要求 Android 10+ / `arm64-v8a`）。

---

## 核心特性

- **物理光谱暗房引擎（非 LUT 滤镜）**
  - 完整复现：**线性场景光光谱上采样（Hanatos2025）→ 胶片乳剂感光 → 光学散射与多反射红晕（Halation）→ DIR 化学偶联层间抑制 → 泊松-二项银盐颗粒 → 放大机 CMY 二向色滤色片 → 相纸印相 → 扫描与 CAM16-UCS 色域压缩**。
  - 在 OPPO Find X8（天玑 9400 / Immortalis-G925）等支持 Vulkan 1.1+ 的设备上自动启用 `wgpu` GPU 硬件加速，并在不兼容驱动上安全降级至多核 Rayon CPU。
- **OPPO 原生大师模式伴侣工作流（推荐画质上限）**
  - 一键拉起 OPPO 原生相机大师模式拍无风格化 `RAW / RAW MAX`（`.dng`），切回本 App 或在观片台点 **「同步 DNG」** 自动抓取新拍底片、自动按 EXIF 方向转正、矩阵测光并按当前胶卷配方显影。
  - 支持在系统相册或文件管理器中直接 **「分享 → Lumi 400」** 一秒进入暗房。
- **SuperRes Optical v0.6 真·多帧超分辨率联合去马赛克与 Display P3 广色域引擎**
  - 按环境 ISO 自适应连拍 **5～13 帧**（4/7/11 帧正常曝光 + `-1.5 EV` / `-2.5 EV` 双档纯线性高光帧，锁死连拍 `AWB` 并自动补 ISO 防夜景欠曝），流式写入 Rust 原生内存（零 JVM OOM）；
  - **Wronski (SIGGRAPH 2019) 真·多帧超分辨率联合去马赛克**：3 层金字塔 + 3×3 光流中值滤波 + **全分辨率 Inverse-Compositional Lucas-Kanade 光流（`< 0.03px`）** + 局部 2×2 结构张量边缘各向异性核聚合，让每个像素获得多帧实测 R/G/B 光子（等效 Foveon 全彩解析力），并在 **`≥1.45x` 数字变焦（`2x / 6x`）自动激活 2× Super Res Zoom**；
  - 归档为新一代 **`LUMIF16R` 半精度浮点全彩线性 HDR 底片**（完整保留多帧超分细节 + 6.0× 线性高光 + 暗房无损切换真胶片色温，兼容旧版 `LUMIF16B`）；
  - **全链路 `ProPhoto RGB (D50)` → `Display P3` 广色域输出（内嵌标准 ICC v2.4 配置）+ 4:4:4 98% 高保真 JPEG + 暗房原生 Display P3 预览**（对标 iPhone Lumi 400，释放 Find X8 ProXDR 屏幕额外 25% 色彩容积）；
  - **热噪点消除 + Hamilton-Adams/RCD 方向去马赛克 + 黑电平纯度校准 + 2 尺度空洞双边 & 8×8 重叠 DCT 空间降噪 + 紫边消除 + 线性光 Richardson-Lucy 光学 PSF 反卷积 + 抗眩光中画幅 3D 微反差 + 无光晕暗房加减光 + Brown-Conrady 硬件镜头畸变矫正**；
  - 支持 **中画幅 6×7（55mm）与经典 135（35mm）画幅切换**，内置 **17 支实测胶卷与相纸组合**（含 Ektar 100、IMAX Vision3 50D、Portra 800+1 迫冲、Velvia 100 / Provia 100F 传奇反转片、Eastman Double-X 5222 黑白电影卷），搭配 **25³ 实时 3D LUT** 60fps OpenGL ES 3.0 取景器。
- **机械单拨盘与暗房观片台（Light Table）**
  - 底部单拨盘支持带震动刻度反馈调节：**曝光 EV / 色温 WB / 色调 Tint / 高光 / 肤色 / 光晕 / 颗粒**（双击归零）。
  - 内置 17 组真实实测胶卷与相纸组合：Lumi 400（Portra 400 配 `kodak_portra_endura` 柔和人像相纸）、Portra 160 / 400 / 800 / 800+1 迫冲、Ektar 100、Gold 200、Ultramax 400、Fujifilm Pro 400H / Superia 400、正片反转片 Velvia 100 / Provia 100F、电影卷 Vision3 50D / 250D / 500T（配 Kodak 2383 电影拷贝纸）、Tri-X 400 与 Eastman Double-X 5222 黑白卷。
  - 观片台支持一键切换 **成片 / 橙色负片原底**、无损换卷重显影、导出 **高清 JPEG / PNG / 16-bit TIFF** 以及 **暗房联系表（Contact Sheet）**。
  - 内置 **Camera2 镜头硬件诊断**，可一键查看并复制设备多摄 RAW 支持情况。

---

## 项目结构

```text
.
├── rust/lumi-engine/             # Rust JNI 引擎（RAW 线性校准 + rawler DNG + spektrafilm-rs）
├── android/                      # Kotlin + Jetpack Compose + Camera2 + OpenGL ES 3.0 客户端
├── third_party/spektrafilm-rs/   # 物理光谱核心引擎（含 Android 适配补丁）
├── patches/                      # 对上游 spektrafilm-rs 的最小化 Android 适配 diff
├── scripts/build_apk.ps1         # Windows 一键编译 Rust arm64 .so 与 Android APK 脚本
├── LICENSE                       # GNU General Public License v3.0
└── NOTICE.md                     # 第三方开源项目与实测数据致谢声明
```

---

## 从源码构建

### 依赖环境
- **JDK 17**
- **Android SDK**（API 35 / Build Tools 35.0.0）与 **Android NDK r27+**（支持 Android 15/16 16KB 内存页对齐）
- **Rust 1.85+**（添加 `aarch64-linux-android` target）与 **`cargo-ndk`**

### 构建命令（Windows PowerShell）

```powershell
# 1. 运行 Rust 物理方向与中灰曝光单元测试
cd rust/lumi-engine
cargo test --release

# 2. 一键交叉编译 16KB 对齐的 arm64-v8a 原生库并打包 APK
cd ../..
.\scripts\build_apk.ps1
```

如果只修改了 Kotlin/Compose 代码，可跳过 Rust 编译快速增量打包：

```powershell
.\scripts\build_apk.ps1 -SkipRust
```

---

## 开源协议与致谢

- 本项目源代码基于 **GNU General Public License v3.0 (GPL-3.0)** 开源，详见 [LICENSE](LICENSE)。
- 物理光谱胶片模拟理论与实测胶片/相纸配置文件源自 **Andrea Volpato** 的 **[spektrafilm](https://github.com/andreavolpato/spektrafilm)**（配置文件数据遵循 **CC BY-SA 4.0**）。
- 高性能 Rust 与 `wgpu` GPU 计算管线基于 **turbasvin** 的 **[spektrafilm-rs](https://github.com/turbasvin/spektrafilm-rs)**（GPL-3.0），本项目仅做了 5 处 Android 交叉编译与 Vulkan workgroup 限制保护补丁（完整记录见 `patches/spektrafilm-rs-android.patch`）。
- 外部 DNG / RAW 解码使用 **[rawler](https://github.com/dnglab/dnglab)**。
- 详细归属与免责声明见 [NOTICE.md](NOTICE.md)。
