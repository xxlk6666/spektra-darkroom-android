param(
    [switch]$SkipRust
)

$ErrorActionPreference = "Stop"

# Auto-detect local toolchain (defaults to D:\dev-tools if present, otherwise uses existing env vars)
$root = "D:\dev-tools"
if (-not $env:JAVA_HOME -and (Test-Path "$root\jdk-17")) { $env:JAVA_HOME = "$root\jdk-17" }
if (-not $env:ANDROID_HOME -and (Test-Path "$root\android-sdk")) { $env:ANDROID_HOME = "$root\android-sdk" }
if (-not $env:ANDROID_SDK_ROOT -and $env:ANDROID_HOME) { $env:ANDROID_SDK_ROOT = $env:ANDROID_HOME }
if (-not $env:ANDROID_NDK_HOME -and (Test-Path "$($env:ANDROID_HOME)\ndk\27.2.12479018")) {
    $env:ANDROID_NDK_HOME = "$($env:ANDROID_HOME)\ndk\27.2.12479018"
}
if (-not $env:RUSTUP_HOME -and (Test-Path "$root\rustup")) { $env:RUSTUP_HOME = "$root\rustup" }
if (-not $env:CARGO_HOME -and (Test-Path "$root\cargo")) { $env:CARGO_HOME = "$root\cargo" }

$extraPath = @(
    "$($env:CARGO_HOME)\bin",
    "$($env:JAVA_HOME)\bin",
    "$root\gradle-8.11.1\bin",
    "$($env:ANDROID_HOME)\build-tools\35.0.0"
) | Where-Object { $_ -and (Test-Path $_) }
$env:PATH = ($extraPath -join ";") + ";" + $env:PATH

$repoRoot = Split-Path -Parent $PSScriptRoot

# 1. Stage minimal spektrafilm physical data into Android assets (~12 MB)
$srcData = Join-Path $repoRoot "third_party\spektrafilm-rs\data"
$dstData = Join-Path $repoRoot "android\app\src\main\assets\spektrafilm"
if (-not (Test-Path "$dstData\luts\spectral_upsampling\irradiance_xy_tc.npy")) {
    Write-Output "=== [0/2] Staging spektrafilm data into Android assets ==="
    New-Item -ItemType Directory -Force -Path "$dstData\luts\spectral_upsampling", "$dstData\profiles", "$dstData\filters" | Out-Null
    Copy-Item "$srcData\luts\spectral_upsampling\irradiance_xy_tc.npy" "$dstData\luts\spectral_upsampling\" -Force
    Copy-Item "$srcData\profiles\*.json" "$dstData\profiles\" -Force
    Copy-Item "$srcData\filters\*" "$dstData\filters\" -Recurse -Force
}

# Ensure android/local.properties points to ANDROID_HOME
$localProps = Join-Path $repoRoot "android\local.properties"
if (-not (Test-Path $localProps) -and $env:ANDROID_HOME) {
    $escapedSdk = $env:ANDROID_HOME.Replace('\', '\\')
    Set-Content -Path $localProps -Value "sdk.dir=$escapedSdk"
}

if (-not $SkipRust) {
    Write-Output "=== [1/2] Building liblumi_engine.so (arm64-v8a, 16KB page aligned) ==="
    $env:CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS = "-C link-arg=-Wl,-z,max-page-size=16384"
    Set-Location (Join-Path $repoRoot "rust\lumi-engine")
    $jniOut = Join-Path $repoRoot "android\app\src\main\jniLibs"
    New-Item -ItemType Directory -Force -Path $jniOut | Out-Null
    cargo ndk -t arm64-v8a -P 29 -o $jniOut build --release
    if ($LASTEXITCODE -ne 0) { throw "Rust build failed" }
}

Write-Output "=== [2/2] Building release APK ==="
Set-Location (Join-Path $repoRoot "android")
gradle assembleRelease --no-daemon
if ($LASTEXITCODE -ne 0) { throw "Gradle build failed" }

$outApk = Join-Path $repoRoot "Lumi400-FindX8-v4.1-arm64.apk"
Copy-Item (Join-Path $repoRoot "android\app\build\outputs\apk\release\app-release.apk") $outApk -Force
Get-Item $outApk | Select-Object FullName, @{N='MB';E={[math]::Round($_.Length/1MB,2)}}
