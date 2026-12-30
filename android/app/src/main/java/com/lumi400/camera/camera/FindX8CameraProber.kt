package com.lumi400.camera.camera

import android.content.Context
import android.graphics.ImageFormat
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CameraMetadata
import android.os.Build
import android.util.Size
import com.lumi400.camera.engine.CameraLensInfo
import kotlin.math.abs
import kotlin.math.roundToInt

data class CameraProbeResult(
    val lenses: List<CameraLensInfo>,
    val diagnosticReport: String
)

object FindX8CameraProber {

    fun probeBackLenses(context: Context): CameraProbeResult {
        val manager = context.getSystemService(Context.CAMERA_SERVICE) as CameraManager
        val discovered = mutableListOf<CameraLensInfo>()
        val report = StringBuilder()

        report.appendLine("=== Lumi 400 · 设备相机硬件诊断 ===")
        report.appendLine("设备型号: ${Build.MANUFACTURER} ${Build.MODEL} (${Build.DEVICE})")
        report.appendLine("系统版本: Android ${Build.VERSION.RELEASE} (API ${Build.VERSION.SDK_INT})")
        report.appendLine("处理器平台: ${Build.SOC_MODEL} / ${Build.HARDWARE}")
        report.appendLine()

        val allIds = runCatching { manager.cameraIdList.toList() }.getOrElse { emptyList() }
        report.appendLine("系统暴露 Camera2 ID 列表: ${allIds.joinToString(", ")}")

        val seenKeys = mutableSetOf<String>()

        fun inspectCamera(openId: String, physicalId: String?) {
            val lookupId = physicalId ?: openId
            val chars = runCatching { manager.getCameraCharacteristics(lookupId) }.getOrNull() ?: return
            val facing = chars.get(CameraCharacteristics.LENS_FACING) ?: return
            if (facing != CameraCharacteristics.LENS_FACING_BACK) return

            val caps = chars.get(CameraCharacteristics.REQUEST_AVAILABLE_CAPABILITIES) ?: IntArray(0)
            val supportsRaw = caps.contains(CameraCharacteristics.REQUEST_AVAILABLE_CAPABILITIES_RAW)
            val isLogical = caps.contains(CameraCharacteristics.REQUEST_AVAILABLE_CAPABILITIES_LOGICAL_MULTI_CAMERA)
            val map = chars.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP) ?: return

            val rawSizes = map.getOutputSizes(ImageFormat.RAW_SENSOR)?.toList().orEmpty()
            val jpegSizes = map.getOutputSizes(ImageFormat.JPEG)?.toList().orEmpty()
            val bestRaw = pickBestRawSize(rawSizes, preferHighRes = false)
            val bestJpeg = pickBestJpegSize(jpegSizes)

            val focalLengths = chars.get(CameraCharacteristics.LENS_INFO_AVAILABLE_FOCAL_LENGTHS)
            val focal = focalLengths?.firstOrNull() ?: 5.5f
            val sensorSize = chars.get(CameraCharacteristics.SENSOR_INFO_PHYSICAL_SIZE)
            val equiv35 = if (sensorSize != null && sensorSize.width > 0.5f) {
                (focal * 36.0f / sensorSize.width).roundToInt().coerceIn(10, 300)
            } else {
                24
            }

            val shadingModes = chars.get(CameraCharacteristics.STATISTICS_INFO_AVAILABLE_LENS_SHADING_MAP_MODES)
                ?: IntArray(0)
            val supportsShading = shadingModes.contains(CameraMetadata.STATISTICS_LENS_SHADING_MAP_MODE_ON)
            val orientation = chars.get(CameraCharacteristics.SENSOR_ORIENTATION) ?: 90
            val hwLevel = when (chars.get(CameraCharacteristics.INFO_SUPPORTED_HARDWARE_LEVEL)) {
                CameraCharacteristics.INFO_SUPPORTED_HARDWARE_LEVEL_3 -> "LEVEL_3"
                CameraCharacteristics.INFO_SUPPORTED_HARDWARE_LEVEL_FULL -> "FULL"
                CameraCharacteristics.INFO_SUPPORTED_HARDWARE_LEVEL_LIMITED -> "LIMITED"
                else -> "LEGACY"
            }

            val rawDimStr = if (bestRaw != null) "${bestRaw.width}x${bestRaw.height} (共${rawSizes.size}档)" else "不支持"
            val physTag = if (physicalId != null) "open=$openId/phys=$physicalId" else "id=$openId"
            report.appendLine(
                "- [$physTag] 等效${equiv35}mm (f=${"%.2f".format(focal)}mm) | RAW=$supportsRaw ($rawDimStr) | Shading=$supportsShading | $hwLevel | Logical=$isLogical"
            )

            // Skip logical wrapper if we already have a physical or standalone lens at the same focal length
            // UNLESS the logical camera itself is the one exposing RAW_SENSOR cleanly.
            val bucketKey = "${equiv35 / 4}_${supportsRaw}"
            if (seenKeys.contains(bucketKey) && physicalId != null) return

            // Only keep usable lenses (must have either RAW or JPEG output)
            if (bestRaw == null && bestJpeg == null) return

            seenKeys.add(bucketKey)
            discovered.add(
                CameraLensInfo(
                    id = if (physicalId != null) "${openId}_$physicalId" else openId,
                    openCameraId = openId,
                    physicalCameraId = physicalId,
                    label = formatLensLabel(equiv35),
                    baseZoomRatio = baseZoomForEquiv(equiv35),
                    focalLengthMm = focal,
                    equivalent35mm = equiv35,
                    supportsRaw = supportsRaw && bestRaw != null,
                    rawWidth = bestRaw?.width ?: 0,
                    rawHeight = bestRaw?.height ?: 0,
                    jpegWidth = bestJpeg?.width ?: 4096,
                    jpegHeight = bestJpeg?.height ?: 3072,
                    supportsLensShading = supportsShading,
                    sensorOrientation = orientation,
                    hardwareLevelName = hwLevel
                )
            )
        }

        for (id in allIds) {
            inspectCamera(id, null)
            val chars = runCatching { manager.getCameraCharacteristics(id) }.getOrNull() ?: continue
            if (chars.get(CameraCharacteristics.LENS_FACING) == CameraCharacteristics.LENS_FACING_BACK) {
                val physIds = runCatching { chars.physicalCameraIds }.getOrElse { emptySet() }
                for (pid in physIds) {
                    if (pid !in allIds) {
                        inspectCamera(id, pid)
                    }
                }
            }
        }

        // Deduplicate lenses that share nearly identical focal length, preferring:
        // 1) supportsRaw == true
        // 2) standalone cameraId (physicalCameraId == null)
        // 3) larger raw resolution
        val deduped = discovered
            .groupBy { it.label }
            .values
            .map { group ->
                group.sortedWith(
                    compareByDescending<CameraLensInfo> { it.supportsRaw }
                        .thenBy { it.physicalCameraId != null }
                        .thenByDescending { it.rawWidth * it.rawHeight }
                ).first()
            }
            .sortedBy { it.equivalent35mm }

        // Ensure at least one lens exists
        val finalLenses = if (deduped.isNotEmpty()) {
            deduped
        } else {
            discovered.take(1)
        }

        report.appendLine()
        report.appendLine("已自动筛选可用镜头 (${finalLenses.size} 颗):")
        finalLenses.forEach { l ->
            report.appendLine(
                "  * ${l.label} (等效${l.equivalent35mm}mm, id=${l.openCameraId}${l.physicalCameraId?.let { "/$it" } ?: ""}) -> ${if (l.supportsRaw) "纯线性 RAW (${l.rawWidth}x${l.rawHeight})" else "标准模式 (${l.jpegWidth}x${l.jpegHeight})"}"
            )
        }

        return CameraProbeResult(finalLenses, report.toString())
    }

    fun pickBestRawSize(sizes: List<Size>, preferHighRes: Boolean): Size? {
        if (sizes.isEmpty()) return null
        // Prefer standard 4:3 sensor aspect ratio
        val fourThree = sizes.filter {
            val ratio = it.width.toFloat() / it.height.coerceAtLeast(1).toFloat()
            abs(ratio - (4f / 3f)) < 0.12f
        }.ifEmpty { sizes }

        return if (preferHighRes) {
            fourThree.maxByOrNull { it.width.toLong() * it.height.toLong() }
        } else {
            // Find X8 50MP Quad-Bayer sensors often expose a 12.5MP (4096x3072) binned RAW
            // AND/OR a 50MP (8192x6144) RAW. 12-16MP is ideal for 1-second instant develop
            // with cleaner SNR; if only one size exists, it picks that one.
            val ideal = fourThree.filter {
                val mp = (it.width.toLong() * it.height.toLong()) / 1_000_000f
                mp in 8f..18f
            }
            if (ideal.isNotEmpty()) {
                ideal.maxByOrNull { it.width.toLong() * it.height.toLong() }
            } else {
                fourThree.maxByOrNull { it.width.toLong() * it.height.toLong() }
            }
        }
    }

    private fun pickBestJpegSize(sizes: List<Size>): Size? {
        if (sizes.isEmpty()) return null
        val fourThree = sizes.filter {
            val ratio = it.width.toFloat() / it.height.coerceAtLeast(1).toFloat()
            abs(ratio - (4f / 3f)) < 0.12f
        }.ifEmpty { sizes }
        return fourThree.filter { it.width <= 4200 }
            .maxByOrNull { it.width.toLong() * it.height.toLong() }
            ?: fourThree.maxByOrNull { it.width.toLong() * it.height.toLong() }
    }

    private fun formatLensLabel(equiv35mm: Int): String {
        return when {
            equiv35mm <= 18 -> "0.6x"
            equiv35mm in 19..30 -> "1x"
            equiv35mm in 31..55 -> "2x"
            equiv35mm in 56..95 -> "3x"
            equiv35mm in 96..165 -> "6x"
            else -> "${(equiv35mm / 24.0f).roundToInt()}x"
        }
    }

    private fun baseZoomForEquiv(equiv35mm: Int): Float {
        return when {
            equiv35mm <= 18 -> 0.6f
            equiv35mm in 19..30 -> 1.0f
            equiv35mm in 31..55 -> 2.0f
            equiv35mm in 56..95 -> 3.0f
            equiv35mm in 96..165 -> 6.0f
            else -> (equiv35mm / 24.0f).coerceIn(0.5f, 10.0f)
        }
    }
}
