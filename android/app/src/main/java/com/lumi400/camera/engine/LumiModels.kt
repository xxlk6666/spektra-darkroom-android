package com.lumi400.camera.engine

import kotlinx.serialization.Serializable

@Serializable
data class LumiRecipe(
    val filmStock: String = "kodak_portra_400",
    val paperStock: String = "kodak_portra_endura",
    val exposureEv: Float = 0.0f,
    val wbTemp: Float = 0.0f,
    val wbTint: Float = 0.0f,
    val highlights: Float = 0.0f,
    val skinTone: Float = 0.0f,
    val halationStrength: Float = 0.75f,
    val grainStrength: Float = 0.65f,
    val scanNegative: Boolean = false,
    val autoExposure: Boolean = true,
    val wbMode: String = "auto",
    val cropZoom: Float = 1.0f,
    val mediumFormat: Boolean = true,
    val displayP3: Boolean = true
)

enum class WbPreset(val code: String, val shortLabel: String, val fullLabel: String) {
    AUTO("auto", "AWB", "自动"),
    DAYLIGHT("daylight", "5500K", "日光"),
    CLOUDY("cloudy", "6500K", "阴天"),
    TUNGSTEN("tungsten", "3200K", "钨丝");

    fun next(): WbPreset {
        val all = entries
        return all[(ordinal + 1) % all.size]
    }

    companion object {
        fun fromCode(code: String): WbPreset =
            entries.firstOrNull { it.code == code } ?: AUTO
    }
}

@Serializable
data class FilmPreset(
    val id: String,
    val displayName: String,
    val subtitle: String,
    val isoLabel: String,
    val filmStock: String,
    val paperStock: String,
    val accentHex: String,
    val defaultHalation: Float,
    val defaultGrain: Float,
    val isBw: Boolean
)

@Serializable
data class RawCaptureMeta(
    val width: Int,
    val height: Int,
    val rowStride: Int,
    val cfaPattern: Int,
    val blackLevel: List<Float>,
    val whiteLevel: Float,
    val shadingCols: Int = 0,
    val shadingRows: Int = 0,
    val shadingGains: List<Float> = emptyList(),
    val colorMatrix1: List<Float> = emptyList(),
    val colorMatrix2: List<Float> = emptyList(),
    val calibrationMatrix1: List<Float> = emptyList(),
    val calibrationMatrix2: List<Float> = emptyList(),
    val forwardMatrix1: List<Float> = emptyList(),
    val forwardMatrix2: List<Float> = emptyList(),
    val illuminant1: Int = 17,
    val illuminant2: Int = 21,
    val neutralPoint: List<Float> = listOf(0.5f, 1.0f, 0.5f),
    val rotationDeg: Int = 90,
    val baselineExposureScale: Float = 1.0f,
    val postRawSensitivityBoost: Float = 100.0f,
    val digitalZoom: Float = 1.0f,
    val iso: Int = 200,
    val exposureNs: Long = 10_000_000L,
    val mergedFrames: Int = 1,
    val hdrHeadroom: Float = 1.0f,
    val superResScale: Float = 1.0f,
    val lensDistortion: List<Float> = emptyList(),
    val lensIntrinsics: List<Float> = emptyList()
)

@Serializable
data class LightTablePhoto(
    val id: String,
    val timestampMs: Long,
    val rawPath: String,
    val metaPath: String = "",
    val developedPath: String,
    val thumbPath: String,
    val negThumbPath: String,
    val recipe: LumiRecipe,
    val lensLabel: String = "1x",
    val sourceType: String = "CAMERA_RAW",
    val width: Int = 0,
    val height: Int = 0,
    val isDeveloping: Boolean = false
)

data class CameraLensInfo(
    val id: String,
    val openCameraId: String,
    val physicalCameraId: String? = null,
    val label: String,
    val baseZoomRatio: Float = 1.0f,
    val focalLengthMm: Float,
    val equivalent35mm: Int,
    val supportsRaw: Boolean,
    val rawWidth: Int,
    val rawHeight: Int,
    val jpegWidth: Int,
    val jpegHeight: Int,
    val supportsLensShading: Boolean,
    val sensorOrientation: Int,
    val hardwareLevelName: String
)

data class CameraTelemetry(
    val shutterLabel: String = "--",
    val isoLabel: String = "ISO --",
    val isRawActive: Boolean = true,
    val aeLocked: Boolean = false,
    val estimatedBurstFrames: Int = 8
)

enum class ProRawBurstMode(val code: String, val shortLabel: String, val desc: String) {
    AUTO("auto", "ProRAW", "智能 5~12 帧 + 高光融合"),
    MAX_12("max12", "12帧", "极净 11+1 帧融合"),
    SINGLE("single", "单帧", "单帧极速抓拍");

    fun next(): ProRawBurstMode {
        val all = entries
        return all[(ordinal + 1) % all.size]
    }
}

data class AppSettings(
    val showGrid: Boolean = true,
    val keepRawDng: Boolean = true,
    val autoSaveToGallery: Boolean = true,
    val highlightProtectionEv: Boolean = false,
    val preferHighResRaw: Boolean = false,
    val autoSyncMasterDng: Boolean = true,
    val proRawBurstMode: ProRawBurstMode = ProRawBurstMode.AUTO,
    val displayP3: Boolean = true,
    val mediumFormat: Boolean = true
)

enum class DialMode(
    val label: String,
    val shortCode: String,
    val minVal: Float,
    val maxVal: Float,
    val step: Float
) {
    EXPOSURE("曝光", "EV", -2.0f, 2.0f, 0.1f),
    WHITE_BALANCE("色温", "WB", -1.0f, 1.0f, 0.05f),
    TINT("色调", "TINT", -1.0f, 1.0f, 0.05f),
    HIGHLIGHTS("高光", "HIGH", -1.0f, 1.0f, 0.05f),
    SKIN_TONE("肤色", "SKIN", -1.0f, 1.0f, 0.05f),
    HALATION("光晕", "HALO", 0.0f, 2.0f, 0.1f),
    GRAIN("颗粒", "GRAIN", 0.0f, 1.5f, 0.1f)
}
