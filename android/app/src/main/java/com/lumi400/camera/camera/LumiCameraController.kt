package com.lumi400.camera.camera

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.ImageFormat
import android.graphics.Rect
import android.graphics.SurfaceTexture
import android.hardware.camera2.*
import android.hardware.camera2.params.ColorSpaceTransform
import android.hardware.camera2.params.MeteringRectangle
import android.hardware.camera2.params.OutputConfiguration
import android.hardware.camera2.params.SessionConfiguration
import android.media.Image
import android.media.ImageReader
import android.os.Handler
import android.os.HandlerThread
import android.util.Log
import android.util.Rational
import android.util.Size
import android.view.Surface
import androidx.exifinterface.media.ExifInterface
import com.lumi400.camera.engine.CameraLensInfo
import com.lumi400.camera.engine.CameraTelemetry
import com.lumi400.camera.engine.LumiEngine
import com.lumi400.camera.engine.ProRawBurstMode
import com.lumi400.camera.engine.RawCaptureMeta
import java.io.File
import java.io.FileOutputStream
import java.util.concurrent.Executors
import kotlin.math.abs
import kotlin.math.roundToInt

data class CapturedRawPacket(
    val rawBytes: ByteArray,
    val meta: RawCaptureMeta,
    val dngFile: File?,
    val lensLabel: String
)

data class CapturedBurstPacket(
    val receivedFrames: Int,
    val bracketFrames: Int,
    val meta: RawCaptureMeta,
    val dngFile: File?,
    val lensLabel: String
)

data class CapturedJpegPacket(
    val jpegFile: File,
    val lensLabel: String
)

private data class BurstRequestTag(val isBracket: Boolean)

/**
 * Pure Camera2 RAW & ProRAW Multi-Frame Burst capture controller tuned for OPPO Find X8:
 * - Adaptive 5 / 8 / 12 frame `RAW_SENSOR` bursts (4/7/11 normal frames + 1 `-2 EV` linear
 *   highlight bracket frame) streamed directly into Rust native memory (zero JVM OOM!)
 * - Extracts factory-calibrated `SENSOR_NOISE_PROFILE`, `STATISTICS_LENS_SHADING_CORRECTION_MAP`,
 *   `CONTROL_POST_RAW_SENSITIVITY_BOOST`, and dual-illuminant DNG matrices
 * - Includes timeout recovery so a dropped HAL frame never freezes the shutter.
 */
class LumiCameraController(
    private val context: Context,
    private val onTelemetry: (CameraTelemetry) -> Unit,
    private val onPreviewSizeChosen: (Int, Int) -> Unit,
    private val onError: (String) -> Unit
) {
    private val tag = "LumiCameraCtrl"
    private val cameraManager = context.getSystemService(Context.CAMERA_SERVICE) as CameraManager

    private var bgThread: HandlerThread? = null
    private var bgHandler: Handler? = null
    private val sessionExecutor = Executors.newSingleThreadExecutor()

    private var cameraDevice: CameraDevice? = null
    private var captureSession: CameraCaptureSession? = null
    private var previewSurface: Surface? = null
    private var surfaceTexture: SurfaceTexture? = null
    private var imageReader: ImageReader? = null

    private var currentLens: CameraLensInfo? = null
    private var currentCharacteristics: CameraCharacteristics? = null
    private var activeRawCapture = false
    private var highlightProtectionEv = false
    private var preferHighResRaw = false
    private var proRawBurstMode: ProRawBurstMode = ProRawBurstMode.AUTO
    private var currentWbMode: String = "auto"
    private var currentDigitalZoom: Float = 1.0f
    private var keepDngOnDisk = true

    // Live measured telemetry used to adapt ProRAW burst length & lock manual burst exposure
    @Volatile
    private var lastMeasuredExposureNs: Long = 10_000_000L
    @Volatile
    private var lastMeasuredIso: Int = 200
    @Volatile
    private var lastMeasuredPostRawBoost: Int = 100
    private var lastTelemetryMs = 0L

    private val captureLock = Any()

    // Single-frame state
    private var pendingRawCallback: ((Result<CapturedRawPacket>) -> Unit)? = null
    private var pendingJpegCallback: ((Result<CapturedJpegPacket>) -> Unit)? = null
    private var pendingDngTargetFile: File? = null
    private var pendingJpegTargetFile: File? = null
    private var pendingDeviceRotationDeg = 0
    private var pendingDisplayZoomLabel: String = "1x"
    private var stagedRawImage: Image? = null
    private var stagedCaptureResult: TotalCaptureResult? = null

    // Streaming ProRAW multi-frame burst state
    private var burstActive = false
    private var burstTargetTotal = 0
    private var burstReceivedTotal = 0
    private var burstReceivedBrackets = 0
    private var burstSessionInitialized = false
    private var burstRefMeta: RawCaptureMeta? = null
    private var burstSavedDng: File? = null
    private var burstCallback: ((Result<CapturedBurstPacket>) -> Unit)? = null
    private var burstProgressCallback: ((Int, Int) -> Unit)? = null
    private val burstImagesByTs = HashMap<Long, Image>()
    private val burstResultsByTs = HashMap<Long, Pair<TotalCaptureResult, Boolean>>()
    private var burstTimeoutRunnable: Runnable? = null

    fun startBackgroundThread() {
        if (bgThread != null) return
        bgThread = HandlerThread("LumiCamera2Bg").also {
            it.start()
            bgHandler = Handler(it.looper)
        }
    }

    fun stopBackgroundThread() {
        closeCamera()
        bgThread?.quitSafely()
        runCatching { bgThread?.join(500) }
        bgThread = null
        bgHandler = null
    }

    fun updateSettings(
        highlightProtect: Boolean,
        highResRaw: Boolean,
        keepDng: Boolean,
        burstMode: ProRawBurstMode
    ) {
        val rawSizeChanged = preferHighResRaw != highResRaw
        highlightProtectionEv = highlightProtect
        preferHighResRaw = highResRaw
        keepDngOnDisk = keepDng
        proRawBurstMode = burstMode
        if (rawSizeChanged && currentLens != null && surfaceTexture != null) {
            openLens(currentLens!!, surfaceTexture!!)
        } else {
            updateRepeatingPreview()
        }
    }

    fun setWbMode(wbMode: String) {
        if (currentWbMode == wbMode) return
        currentWbMode = wbMode
        updateRepeatingPreview()
    }

    fun setDigitalZoom(cropZoom: Float) {
        currentDigitalZoom = cropZoom.coerceIn(1f, 10f)
    }

    private fun computeAdaptiveBurstPlan(): Pair<Int, Boolean> {
        if (!activeRawCapture || proRawBurstMode == ProRawBurstMode.SINGLE) {
            return 1 to false
        }
        // High-res 50MP RAW frames are ~100MB each: cap to 4+1 frames to keep RAM & speed snappy
        if (preferHighResRaw) {
            return 4 to true
        }
        return when (proRawBurstMode) {
            ProRawBurstMode.SINGLE -> 1 to false
            ProRawBurstMode.MAX_12 -> 11 to true
            ProRawBurstMode.AUTO -> {
                val effIso = (lastMeasuredIso * (lastMeasuredPostRawBoost / 100f)).roundToInt()
                when {
                    effIso <= 160 -> 4 to true   // Bright daylight: 4 normal + 1 -2EV = 5 frames
                    effIso <= 500 -> 7 to true   // Indoor / cloudy: 7 normal + 1 -2EV = 8 frames
                    else -> 11 to true           // Dim / night: 11 normal + 1 -2EV = 12 frames
                }
            }
        }
    }

    private fun camera2AwbModeFor(wbMode: String): Int = when (wbMode) {
        "daylight" -> CaptureRequest.CONTROL_AWB_MODE_DAYLIGHT
        "cloudy" -> CaptureRequest.CONTROL_AWB_MODE_CLOUDY_DAYLIGHT
        "tungsten" -> CaptureRequest.CONTROL_AWB_MODE_INCANDESCENT
        else -> CaptureRequest.CONTROL_AWB_MODE_AUTO
    }

    @SuppressLint("MissingPermission")
    fun openLens(lens: CameraLensInfo, texture: SurfaceTexture) {
        startBackgroundThread()
        closeCamera()

        currentLens = lens
        surfaceTexture = texture
        val handler = bgHandler ?: return

        try {
            val lookupId = lens.physicalCameraId ?: lens.openCameraId
            val chars = cameraManager.getCameraCharacteristics(lookupId)
            currentCharacteristics = chars
            activeRawCapture = lens.supportsRaw

            cameraManager.openCamera(
                lens.openCameraId,
                object : CameraDevice.StateCallback() {
                    override fun onOpened(camera: CameraDevice) {
                        cameraDevice = camera
                        createSession(camera, lens, chars, texture)
                    }

                    override fun onDisconnected(camera: CameraDevice) {
                        camera.close()
                        if (cameraDevice == camera) cameraDevice = null
                    }

                    override fun onError(camera: CameraDevice, error: Int) {
                        camera.close()
                        if (cameraDevice == camera) cameraDevice = null
                        onError("相机打开失败 (错误码 $error)")
                    }
                },
                handler
            )
        } catch (t: Throwable) {
            Log.e(tag, "openLens failed", t)
            onError("无法启动镜头 ${lens.label}: ${t.message}")
        }
    }

    private fun createSession(
        camera: CameraDevice,
        lens: CameraLensInfo,
        chars: CameraCharacteristics,
        texture: SurfaceTexture
    ) {
        val map = chars.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP) ?: run {
            onError("无法读取相机流配置")
            return
        }

        val previewSizes = map.getOutputSizes(SurfaceTexture::class.java)?.toList().orEmpty()
        val chosenPreview = pickPreviewSize(previewSizes)
        texture.setDefaultBufferSize(chosenPreview.width, chosenPreview.height)
        onPreviewSizeChosen(chosenPreview.width, chosenPreview.height)

        val pSurface = Surface(texture)
        previewSurface = pSurface

        val rawSizes = map.getOutputSizes(ImageFormat.RAW_SENSOR)?.toList().orEmpty()
        val chosenRaw = if (lens.supportsRaw) {
            FindX8CameraProber.pickBestRawSize(rawSizes, preferHighResRaw)
        } else {
            null
        }

        // maxImages = 6 gives plenty of ring-buffer headroom while streaming 12-frame ProRAW bursts!
        val reader = if (chosenRaw != null) {
            activeRawCapture = true
            ImageReader.newInstance(chosenRaw.width, chosenRaw.height, ImageFormat.RAW_SENSOR, 6)
        } else {
            activeRawCapture = false
            val w = lens.jpegWidth.coerceAtLeast(1600)
            val h = lens.jpegHeight.coerceAtLeast(1200)
            ImageReader.newInstance(w, h, ImageFormat.JPEG, 2)
        }

        reader.setOnImageAvailableListener({ ir ->
            val img = ir.acquireNextImage() ?: return@setOnImageAvailableListener
            if (activeRawCapture) {
                synchronized(captureLock) {
                    if (burstActive) {
                        val ts = img.timestamp
                        burstImagesByTs[ts] = img
                        drainMatchedBurstFramesLocked()
                    } else if (pendingRawCallback != null) {
                        stagedRawImage?.close()
                        stagedRawImage = img
                        tryCompleteRawCaptureLocked()
                    } else {
                        img.close()
                    }
                }
            } else {
                handleJpegImage(img)
            }
        }, bgHandler)
        imageReader = reader

        val previewOut = OutputConfiguration(pSurface)
        val stillOut = OutputConfiguration(reader.surface)
        if (lens.physicalCameraId != null) {
            runCatching {
                previewOut.setPhysicalCameraId(lens.physicalCameraId)
                stillOut.setPhysicalCameraId(lens.physicalCameraId)
            }
        }

        val sessionConfig = SessionConfiguration(
            SessionConfiguration.SESSION_REGULAR,
            listOf(previewOut, stillOut),
            sessionExecutor,
            object : CameraCaptureSession.StateCallback() {
                override fun onConfigured(session: CameraCaptureSession) {
                    if (cameraDevice == null) return
                    captureSession = session
                    updateRepeatingPreview()
                }

                override fun onConfigureFailed(session: CameraCaptureSession) {
                    onError("镜头 ${lens.label} 会话配置失败")
                }
            }
        )

        try {
            camera.createCaptureSession(sessionConfig)
        } catch (t: Throwable) {
            Log.e(tag, "createCaptureSession failed", t)
            onError("创建拍照会话失败: ${t.message}")
        }
    }

    private fun updateRepeatingPreview() {
        val camera = cameraDevice ?: return
        val session = captureSession ?: return
        val pSurface = previewSurface ?: return
        val chars = currentCharacteristics ?: return

        runCatching {
            val req = camera.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW).apply {
                addTarget(pSurface)
                set(CaptureRequest.CONTROL_MODE, CaptureRequest.CONTROL_MODE_AUTO)
                set(
                    CaptureRequest.CONTROL_AF_MODE,
                    CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE
                )
                set(CaptureRequest.CONTROL_AE_MODE, CaptureRequest.CONTROL_AE_MODE_ON)
                set(CaptureRequest.CONTROL_AWB_MODE, camera2AwbModeFor(currentWbMode))
                set(
                    CaptureRequest.STATISTICS_LENS_SHADING_MAP_MODE,
                    CaptureRequest.STATISTICS_LENS_SHADING_MAP_MODE_ON
                )
                applyOpticalStabilization(this, chars)
                applyHighlightHeadroomAe(this, chars)
            }
            session.setRepeatingRequest(req.build(), previewCallback, bgHandler)
        }
    }

    private val previewCallback = object : CameraCaptureSession.CaptureCallback() {
        override fun onCaptureCompleted(
            session: CameraCaptureSession,
            request: CaptureRequest,
            result: TotalCaptureResult
        ) {
            val expNs = result.get(CaptureResult.SENSOR_EXPOSURE_TIME) ?: 0L
            val iso = result.get(CaptureResult.SENSOR_SENSITIVITY) ?: 0
            val boost = result.get(CaptureResult.CONTROL_POST_RAW_SENSITIVITY_BOOST) ?: 100
            if (expNs > 0L) lastMeasuredExposureNs = expNs
            if (iso > 0) lastMeasuredIso = iso
            if (boost > 0) lastMeasuredPostRawBoost = boost

            val now = System.currentTimeMillis()
            if (now - lastTelemetryMs < 180L) return
            lastTelemetryMs = now

            val shutterStr = when {
                expNs <= 0L -> "--"
                expNs >= 1_000_000_000L -> "${"%.1f".format(expNs / 1e9)}s"
                else -> "1/${(1_000_000_000.0 / expNs).roundToInt().coerceAtLeast(1)}s"
            }
            val isoStr = if (iso > 0) "ISO $iso" else "ISO --"
            val aeState = result.get(CaptureResult.CONTROL_AE_STATE)
            val (nNorm, hasBr) = computeAdaptiveBurstPlan()
            onTelemetry(
                CameraTelemetry(
                    shutterLabel = shutterStr,
                    isoLabel = isoStr,
                    isRawActive = activeRawCapture,
                    aeLocked = aeState == CaptureResult.CONTROL_AE_STATE_LOCKED,
                    estimatedBurstFrames = nNorm + if (hasBr) 1 else 0
                )
            )
        }
    }

    fun focusAt(normX: Float, normY: Float) {
        val camera = cameraDevice ?: return
        val session = captureSession ?: return
        val pSurface = previewSurface ?: return
        val chars = currentCharacteristics ?: return
        val activeRect = chars.get(CameraCharacteristics.SENSOR_INFO_ACTIVE_ARRAY_SIZE) ?: return

        val z = currentDigitalZoom.coerceIn(1f, 10f)
        val effX = (0.5f + (normX.coerceIn(0f, 1f) - 0.5f) / z).coerceIn(0f, 1f)
        val effY = (0.5f + (normY.coerceIn(0f, 1f) - 0.5f) / z).coerceIn(0f, 1f)
        val sensorX = (effY * activeRect.width()).toInt()
        val sensorY = ((1f - effX) * activeRect.height()).toInt()
        val half = ((minOf(activeRect.width(), activeRect.height()) * 0.08f) / z).toInt().coerceAtLeast(48)
        val rect = Rect(
            (sensorX - half).coerceAtLeast(0),
            (sensorY - half).coerceAtLeast(0),
            (sensorX + half).coerceAtMost(activeRect.width()),
            (sensorY + half).coerceAtMost(activeRect.height())
        )
        val meterRect = MeteringRectangle(rect, MeteringRectangle.METERING_WEIGHT_MAX - 100)

        runCatching {
            val trigger = camera.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW).apply {
                addTarget(pSurface)
                set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_AUTO)
                set(CaptureRequest.CONTROL_AF_REGIONS, arrayOf(meterRect))
                set(CaptureRequest.CONTROL_AE_REGIONS, arrayOf(meterRect))
                set(CaptureRequest.CONTROL_AWB_MODE, camera2AwbModeFor(currentWbMode))
                set(CaptureRequest.CONTROL_AF_TRIGGER, CaptureRequest.CONTROL_AF_TRIGGER_START)
                set(
                    CaptureRequest.STATISTICS_LENS_SHADING_MAP_MODE,
                    CaptureRequest.STATISTICS_LENS_SHADING_MAP_MODE_ON
                )
                applyOpticalStabilization(this, chars)
                applyHighlightHeadroomAe(this, chars)
            }
            session.capture(trigger.build(), null, bgHandler)
            bgHandler?.postDelayed({ updateRepeatingPreview() }, 2200L)
        }
    }

    /**
     * Unified shutter entry point:
     * - If `activeRawCapture && proRawBurstMode != SINGLE`: captures adaptive 5 / 8 / 12 frame
     *   ProRAW burst (normal frames + `-2 EV` linear highlight bracket) via `captureBurst`!
     * - Otherwise: captures single-frame `RAW_SENSOR` (or low-sharpening fallback JPEG).
     */
    fun capturePhoto(
        dngTargetFile: File,
        jpegFallbackTargetFile: File,
        deviceOrientationDeg: Int,
        displayZoomLabel: String,
        onBurstProgress: (Int, Int) -> Unit,
        onBurstCaptured: (Result<CapturedBurstPacket>) -> Unit,
        onRawCaptured: (Result<CapturedRawPacket>) -> Unit,
        onJpegCaptured: (Result<CapturedJpegPacket>) -> Unit
    ) {
        val (nNorm, includeBracket) = computeAdaptiveBurstPlan()
        if (activeRawCapture && nNorm > 1) {
            captureProRawBurst(
                normalCount = nNorm,
                includeBracket = includeBracket,
                dngTargetFile = dngTargetFile,
                deviceOrientationDeg = deviceOrientationDeg,
                displayZoomLabel = displayZoomLabel,
                onProgress = onBurstProgress,
                onCompleted = onBurstCaptured
            )
        } else {
            captureSingleStill(
                dngTargetFile = dngTargetFile,
                jpegFallbackTargetFile = jpegFallbackTargetFile,
                deviceOrientationDeg = deviceOrientationDeg,
                displayZoomLabel = displayZoomLabel,
                onRawCaptured = onRawCaptured,
                onJpegCaptured = onJpegCaptured
            )
        }
    }

    private fun captureProRawBurst(
        normalCount: Int,
        includeBracket: Boolean,
        dngTargetFile: File,
        deviceOrientationDeg: Int,
        displayZoomLabel: String,
        onProgress: (Int, Int) -> Unit,
        onCompleted: (Result<CapturedBurstPacket>) -> Unit
    ) {
        val camera = cameraDevice
        val session = captureSession
        val reader = imageReader
        val chars = currentCharacteristics
        val handler = bgHandler
        if (camera == null || session == null || reader == null || chars == null || handler == null) {
            onCompleted(Result.failure(IllegalStateException("相机尚未就绪")))
            return
        }

        val totalFrames = normalCount + if (includeBracket) 1 else 0
        synchronized(captureLock) {
            clearBurstBuffersLocked()
            burstActive = true
            burstTargetTotal = totalFrames
            burstReceivedTotal = 0
            burstReceivedBrackets = 0
            burstSessionInitialized = false
            burstRefMeta = null
            burstSavedDng = null
            burstCallback = onCompleted
            burstProgressCallback = onProgress
            pendingDngTargetFile = dngTargetFile
            pendingDeviceRotationDeg = deviceOrientationDeg
            pendingDisplayZoomLabel = displayZoomLabel
        }
        onProgress(0, totalFrames)

        try {
            val caps = chars.get(CameraCharacteristics.REQUEST_AVAILABLE_CAPABILITIES) ?: IntArray(0)
            val supportsManual =
                caps.contains(CameraCharacteristics.REQUEST_AVAILABLE_CAPABILITIES_MANUAL_SENSOR)
            val expRange = chars.get(CameraCharacteristics.SENSOR_INFO_EXPOSURE_TIME_RANGE)
            val isoRange = chars.get(CameraCharacteristics.SENSOR_INFO_SENSITIVITY_RANGE)
            val aeRange = chars.get(CameraCharacteristics.CONTROL_AE_COMPENSATION_RANGE)

            val useManual = supportsManual && expRange != null && isoRange != null &&
                lastMeasuredExposureNs > 0L && lastMeasuredIso > 0

            val requests = mutableListOf<CaptureRequest>()

            if (useManual && expRange != null && isoRange != null) {
                // Keep handheld frames razor-sharp (<= 1/20s in normal light, <= 1/15s with OIS in night)
                // AND automatically compensate ISO upward whenever shutter is clamped so night shots NEVER underexpose!
                val rawEffIso = (lastMeasuredIso * (lastMeasuredPostRawBoost / 100f)).coerceAtLeast(isoRange.lower.toFloat())
                val maxHandheldNs = if (rawEffIso <= 450f) 45_000_000L else 66_000_000L
                val baseExp = lastMeasuredExposureNs.coerceIn(expRange.lower, minOf(expRange.upper, maxHandheldNs))
                val clampComp = (lastMeasuredExposureNs.toDouble() / baseExp.coerceAtLeast(1L).toDouble()).coerceIn(1.0, 4.0)
                val compensatedIso = (rawEffIso * clampComp).roundToInt().coerceIn(isoRange.lower, isoRange.upper)

                // Dual-bracket HDR: -1.5 EV (1/3 exp) bridge + -2.5 EV (1/6 exp) deep highlight recovery up to 6.0x!
                val midBracketExp = (baseExp / 3L).coerceIn(expRange.lower, baseExp)
                val deepBracketExp = (baseExp / 6L).coerceIn(expRange.lower, baseExp)

                fun buildManualReq(expNs: Long, isoVal: Int, isBracket: Boolean): CaptureRequest {
                    return camera.createCaptureRequest(CameraDevice.TEMPLATE_STILL_CAPTURE).apply {
                        addTarget(reader.surface)
                        setTag(BurstRequestTag(isBracket))
                        set(CaptureRequest.CONTROL_MODE, CaptureRequest.CONTROL_MODE_AUTO)
                        set(CaptureRequest.CONTROL_AE_MODE, CaptureRequest.CONTROL_AE_MODE_OFF)
                        set(CaptureRequest.SENSOR_EXPOSURE_TIME, expNs)
                        set(CaptureRequest.SENSOR_SENSITIVITY, isoVal)
                        set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE)
                        set(CaptureRequest.CONTROL_AWB_MODE, camera2AwbModeFor(currentWbMode))
                        set(CaptureRequest.CONTROL_AWB_LOCK, true)
                        set(CaptureRequest.STATISTICS_LENS_SHADING_MAP_MODE, CaptureRequest.STATISTICS_LENS_SHADING_MAP_MODE_ON)
                        set(CaptureRequest.EDGE_MODE, CaptureRequest.EDGE_MODE_OFF)
                        set(CaptureRequest.NOISE_REDUCTION_MODE, CaptureRequest.NOISE_REDUCTION_MODE_OFF)
                        set(CaptureRequest.HOT_PIXEL_MODE, CaptureRequest.HOT_PIXEL_MODE_FAST)
                        applyOpticalStabilization(this, chars)
                    }.build()
                }

                repeat(normalCount) {
                    requests.add(buildManualReq(baseExp, compensatedIso, isBracket = false))
                }
                if (includeBracket) {
                    if (normalCount >= 7 && midBracketExp < baseExp && midBracketExp > deepBracketExp) {
                        requests.add(buildManualReq(midBracketExp, compensatedIso, isBracket = true))
                    }
                    if (deepBracketExp < baseExp) {
                        requests.add(buildManualReq(deepBracketExp, compensatedIso, isBracket = true))
                    }
                }
            } else {
                // Fallback AE-locked burst when manual sensor control isn't exposed
                repeat(normalCount) {
                    requests.add(
                        camera.createCaptureRequest(CameraDevice.TEMPLATE_STILL_CAPTURE).apply {
                            addTarget(reader.surface)
                            setTag(BurstRequestTag(false))
                            set(CaptureRequest.CONTROL_MODE, CaptureRequest.CONTROL_MODE_AUTO)
                            set(CaptureRequest.CONTROL_AE_MODE, CaptureRequest.CONTROL_AE_MODE_ON)
                            set(CaptureRequest.CONTROL_AE_LOCK, true)
                            set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE)
                            set(CaptureRequest.CONTROL_AWB_MODE, camera2AwbModeFor(currentWbMode))
                            set(CaptureRequest.STATISTICS_LENS_SHADING_MAP_MODE, CaptureRequest.STATISTICS_LENS_SHADING_MAP_MODE_ON)
                            set(CaptureRequest.EDGE_MODE, CaptureRequest.EDGE_MODE_OFF)
                            set(CaptureRequest.NOISE_REDUCTION_MODE, CaptureRequest.NOISE_REDUCTION_MODE_OFF)
                            applyOpticalStabilization(this, chars)
                        }.build()
                    )
                }
                if (includeBracket && aeRange != null) {
                    requests.add(
                        camera.createCaptureRequest(CameraDevice.TEMPLATE_STILL_CAPTURE).apply {
                            addTarget(reader.surface)
                            setTag(BurstRequestTag(true))
                            set(CaptureRequest.CONTROL_MODE, CaptureRequest.CONTROL_MODE_AUTO)
                            set(CaptureRequest.CONTROL_AE_MODE, CaptureRequest.CONTROL_AE_MODE_ON)
                            set(CaptureRequest.CONTROL_AE_LOCK, false)
                            set(CaptureRequest.CONTROL_AE_EXPOSURE_COMPENSATION, aeRange.lower)
                            set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE)
                            set(CaptureRequest.CONTROL_AWB_MODE, camera2AwbModeFor(currentWbMode))
                            set(CaptureRequest.STATISTICS_LENS_SHADING_MAP_MODE, CaptureRequest.STATISTICS_LENS_SHADING_MAP_MODE_ON)
                            set(CaptureRequest.EDGE_MODE, CaptureRequest.EDGE_MODE_OFF)
                            set(CaptureRequest.NOISE_REDUCTION_MODE, CaptureRequest.NOISE_REDUCTION_MODE_OFF)
                            applyOpticalStabilization(this, chars)
                        }.build()
                    )
                }
            }

            synchronized(captureLock) {
                burstTargetTotal = requests.size
            }

            // Safety timeout (3.0s): if OPPO HAL drops 1 frame of a 12-frame burst, merge whatever arrived!
            val timeoutRun = Runnable {
                synchronized(captureLock) {
                    if (burstActive) {
                        Log.w(tag, "Burst timeout reached ($burstReceivedTotal / $burstTargetTotal frames); completing cleanly")
                        finishBurstLocked()
                    }
                }
            }
            burstTimeoutRunnable = timeoutRun
            handler.postDelayed(timeoutRun, 3000L)

            session.captureBurst(
                requests,
                object : CameraCaptureSession.CaptureCallback() {
                    override fun onCaptureCompleted(
                        s: CameraCaptureSession,
                        r: CaptureRequest,
                        result: TotalCaptureResult
                    ) {
                        val ts = result.get(CaptureResult.SENSOR_TIMESTAMP) ?: return
                        val isBracket = (r.tag as? BurstRequestTag)?.isBracket ?: false
                        synchronized(captureLock) {
                            if (!burstActive) return
                            burstResultsByTs[ts] = result to isBracket
                            drainMatchedBurstFramesLocked()
                        }
                    }

                    override fun onCaptureFailed(
                        s: CameraCaptureSession,
                        r: CaptureRequest,
                        failure: CaptureFailure
                    ) {
                        synchronized(captureLock) {
                            if (!burstActive) return
                            burstTargetTotal = (burstTargetTotal - 1).coerceAtLeast(1)
                            if (burstReceivedTotal >= burstTargetTotal) {
                                finishBurstLocked()
                            }
                        }
                    }
                },
                handler
            )
        } catch (t: Throwable) {
            Log.e(tag, "captureProRawBurst failed", t)
            synchronized(captureLock) {
                burstActive = false
                clearBurstBuffersLocked()
                LumiEngine.burstAbortDirect()
            }
            onCompleted(Result.failure(t))
        }
    }

    private fun drainMatchedBurstFramesLocked() {
        val chars = currentCharacteristics ?: return
        val matchedTimestamps = burstImagesByTs.keys.filter { it in burstResultsByTs.keys }
        for (ts in matchedTimestamps) {
            val img = burstImagesByTs.remove(ts) ?: continue
            val pair = burstResultsByTs.remove(ts)
            if (pair == null) {
                img.close()
                continue
            }
            val (result, isBracket) = pair

            try {
                val plane = img.planes[0]
                val buf = plane.buffer
                val rawBytes = ByteArray(buf.remaining())
                buf.get(rawBytes)
                val w = img.width
                val h = img.height
                val rowStride = plane.rowStride

                val cfa = chars.get(CameraCharacteristics.SENSOR_INFO_COLOR_FILTER_ARRANGEMENT) ?: 0
                val dynWl = result.get(CaptureResult.SENSOR_DYNAMIC_WHITE_LEVEL)
                val staticWl = chars.get(CameraCharacteristics.SENSOR_INFO_WHITE_LEVEL)
                val whiteLevel = (dynWl ?: staticWl ?: 1023).toFloat()

                if (!burstSessionInitialized) {
                    val ok = LumiEngine.burstBeginDirect(w, h, cfa, whiteLevel)
                    if (!ok) {
                        img.close()
                        continue
                    }
                    burstSessionInitialized = true
                }

                // Extract per-frame black level & factory noise profile (S, O)
                val blackArr = extractBlackLevelArray(chars, result)
                val noisePairs = result.get(CaptureResult.SENSOR_NOISE_PROFILE)
                var noiseS = 0f
                var noiseO = 0f
                if (noisePairs != null && noisePairs.isNotEmpty()) {
                    noiseS = noisePairs.map { it.first.toFloat() }.average().toFloat().coerceAtLeast(0f)
                    noiseO = noisePairs.map { it.second.toFloat() }.average().toFloat().coerceAtLeast(0f)
                }

                val expNs = result.get(CaptureResult.SENSOR_EXPOSURE_TIME) ?: lastMeasuredExposureNs
                val iso = result.get(CaptureResult.SENSOR_SENSITIVITY) ?: lastMeasuredIso
                val postBoost = (result.get(CaptureResult.CONTROL_POST_RAW_SENSITIVITY_BOOST) ?: 100).toFloat()

                // Save standard reference DNG + full RawCaptureMeta from the first normal-exposure frame
                if (!isBracket && burstRefMeta == null) {
                    val uprightRot = computeUprightRotation(chars, pendingDeviceRotationDeg)
                    burstRefMeta = extractRawCaptureMeta(chars, result, w, h, rowStride, uprightRot)
                    val dngTarget = pendingDngTargetFile
                    if (keepDngOnDisk && dngTarget != null) {
                        runCatching {
                            dngTarget.parentFile?.mkdirs()
                            buf.rewind()
                            DngCreator(chars, result).use { creator ->
                                creator.setOrientation(rotationToExifOrientation(uprightRot))
                                FileOutputStream(dngTarget).use { fos ->
                                    creator.writeImage(fos, img)
                                }
                            }
                            burstSavedDng = dngTarget
                        }.onFailure {
                            Log.w(tag, "Reference DngCreator save failed during burst", it)
                        }
                    }
                }

                // Stream raw pixels straight into Rust native memory & close Image IMMEDIATELY!
                img.close()
                val added = LumiEngine.burstAddFrameDirect(
                    rawBytes = rawBytes,
                    rowStride = rowStride,
                    exposureNs = expNs,
                    iso = iso,
                    postRawBoost = postBoost,
                    blackLevel = blackArr,
                    noiseS = noiseS,
                    noiseO = noiseO,
                    isBracket = isBracket
                )
                if (added > 0) {
                    burstReceivedTotal += 1
                    if (isBracket) burstReceivedBrackets += 1
                    burstProgressCallback?.invoke(burstReceivedTotal, burstTargetTotal)
                }
            } catch (t: Throwable) {
                Log.e(tag, "Error ingesting burst frame", t)
                runCatching { img.close() }
            }
        }

        if (burstActive && burstReceivedTotal >= burstTargetTotal) {
            finishBurstLocked()
        }
    }

    private fun finishBurstLocked() {
        burstTimeoutRunnable?.let { bgHandler?.removeCallbacks(it) }
        burstTimeoutRunnable = null
        burstActive = false
        clearBurstBuffersLocked()

        val cb = burstCallback
        val meta = burstRefMeta
        val received = burstReceivedTotal
        val brackets = burstReceivedBrackets
        val dng = burstSavedDng
        val lensLabel = pendingDisplayZoomLabel.ifEmpty { currentLens?.label ?: "1x" }

        burstCallback = null
        burstProgressCallback = null
        burstRefMeta = null
        burstSavedDng = null

        if (cb == null) return
        if (received <= 0 || meta == null) {
            LumiEngine.burstAbortDirect()
            cb(Result.failure(IllegalStateException("ProRAW 连拍未能采集到有效帧")))
        } else {
            cb(
                Result.success(
                    CapturedBurstPacket(
                        receivedFrames = received,
                        bracketFrames = brackets,
                        meta = meta,
                        dngFile = dng,
                        lensLabel = lensLabel
                    )
                )
            )
        }
    }

    private fun clearBurstBuffersLocked() {
        burstImagesByTs.values.forEach { runCatching { it.close() } }
        burstImagesByTs.clear()
        burstResultsByTs.clear()
    }

    private fun captureSingleStill(
        dngTargetFile: File,
        jpegFallbackTargetFile: File,
        deviceOrientationDeg: Int,
        displayZoomLabel: String,
        onRawCaptured: (Result<CapturedRawPacket>) -> Unit,
        onJpegCaptured: (Result<CapturedJpegPacket>) -> Unit
    ) {
        val camera = cameraDevice
        val session = captureSession
        val reader = imageReader
        val chars = currentCharacteristics
        if (camera == null || session == null || reader == null || chars == null) {
            onRawCaptured(Result.failure(IllegalStateException("相机尚未就绪")))
            return
        }

        synchronized(captureLock) {
            stagedRawImage?.close()
            stagedRawImage = null
            stagedCaptureResult = null
            pendingRawCallback = onRawCaptured
            pendingJpegCallback = onJpegCaptured
            pendingDngTargetFile = dngTargetFile
            pendingJpegTargetFile = jpegFallbackTargetFile
            pendingDeviceRotationDeg = deviceOrientationDeg
            pendingDisplayZoomLabel = displayZoomLabel
        }

        try {
            val req = camera.createCaptureRequest(CameraDevice.TEMPLATE_STILL_CAPTURE).apply {
                addTarget(reader.surface)
                set(CaptureRequest.CONTROL_MODE, CaptureRequest.CONTROL_MODE_AUTO)
                set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE)
                set(CaptureRequest.CONTROL_AE_MODE, CaptureRequest.CONTROL_AE_MODE_ON)
                set(CaptureRequest.CONTROL_AWB_MODE, camera2AwbModeFor(currentWbMode))
                set(CaptureRequest.STATISTICS_LENS_SHADING_MAP_MODE, CaptureRequest.STATISTICS_LENS_SHADING_MAP_MODE_ON)
                applyOpticalStabilization(this, chars)
                applyHighlightHeadroomAe(this, chars)

                if (activeRawCapture) {
                    set(CaptureRequest.EDGE_MODE, CaptureRequest.EDGE_MODE_OFF)
                    set(CaptureRequest.NOISE_REDUCTION_MODE, CaptureRequest.NOISE_REDUCTION_MODE_OFF)
                    set(CaptureRequest.HOT_PIXEL_MODE, CaptureRequest.HOT_PIXEL_MODE_FAST)
                } else {
                    set(CaptureRequest.EDGE_MODE, CaptureRequest.EDGE_MODE_OFF)
                    set(CaptureRequest.NOISE_REDUCTION_MODE, CaptureRequest.NOISE_REDUCTION_MODE_MINIMAL)
                    set(CaptureRequest.JPEG_QUALITY, 96.toByte())
                    set(CaptureRequest.JPEG_ORIENTATION, computeUprightRotation(chars, deviceOrientationDeg))
                }
            }

            session.capture(
                req.build(),
                object : CameraCaptureSession.CaptureCallback() {
                    override fun onCaptureCompleted(
                        s: CameraCaptureSession,
                        r: CaptureRequest,
                        result: TotalCaptureResult
                    ) {
                        if (activeRawCapture) {
                            synchronized(captureLock) {
                                stagedCaptureResult = result
                                tryCompleteRawCaptureLocked()
                            }
                        }
                    }

                    override fun onCaptureFailed(
                        s: CameraCaptureSession,
                        r: CaptureRequest,
                        failure: CaptureFailure
                    ) {
                        val cb = synchronized(captureLock) {
                            val c = pendingRawCallback
                            pendingRawCallback = null
                            pendingJpegCallback = null
                            c
                        }
                        cb?.invoke(Result.failure(IllegalStateException("快门捕获失败 (${failure.reason})")))
                    }
                },
                bgHandler
            )
        } catch (t: Throwable) {
            Log.e(tag, "captureSingleStill failed", t)
            onRawCaptured(Result.failure(t))
        }
    }

    private fun tryCompleteRawCaptureLocked() {
        val img = stagedRawImage ?: return
        val result = stagedCaptureResult ?: return
        val chars = currentCharacteristics ?: return
        val cb = pendingRawCallback ?: return
        val dngTarget = pendingDngTargetFile
        val lensLabel = pendingDisplayZoomLabel.ifEmpty { currentLens?.label ?: "1x" }
        val devRot = pendingDeviceRotationDeg

        stagedRawImage = null
        stagedCaptureResult = null
        pendingRawCallback = null
        pendingJpegCallback = null

        try {
            val plane = img.planes[0]
            val buf = plane.buffer
            val rawBytes = ByteArray(buf.remaining())
            buf.get(rawBytes)
            val rowStride = plane.rowStride
            val width = img.width
            val height = img.height
            val uprightRot = computeUprightRotation(chars, devRot)

            var savedDng: File? = null
            if (keepDngOnDisk && dngTarget != null) {
                runCatching {
                    dngTarget.parentFile?.mkdirs()
                    buf.rewind()
                    DngCreator(chars, result).use { creator ->
                        creator.setOrientation(rotationToExifOrientation(uprightRot))
                        FileOutputStream(dngTarget).use { fos ->
                            creator.writeImage(fos, img)
                        }
                    }
                    savedDng = dngTarget
                }.onFailure {
                    Log.w(tag, "DngCreator save failed (continuing with raw bytes)", it)
                }
            }

            val meta = extractRawCaptureMeta(chars, result, width, height, rowStride, uprightRot)
            img.close()

            cb(Result.success(CapturedRawPacket(rawBytes, meta, savedDng, lensLabel)))
        } catch (t: Throwable) {
            runCatching { img.close() }
            cb(Result.failure(t))
        }
    }

    private fun handleJpegImage(img: Image) {
        val cb: ((Result<CapturedJpegPacket>) -> Unit)?
        val target: File?
        val lensLabel = pendingDisplayZoomLabel.ifEmpty { currentLens?.label ?: "1x" }
        synchronized(captureLock) {
            cb = pendingJpegCallback
            target = pendingJpegTargetFile
            pendingJpegCallback = null
            pendingRawCallback = null
        }
        try {
            val buf = img.planes[0].buffer
            val bytes = ByteArray(buf.remaining())
            buf.get(bytes)
            img.close()
            if (target != null && cb != null) {
                target.parentFile?.mkdirs()
                target.writeBytes(bytes)
                cb(Result.success(CapturedJpegPacket(target, lensLabel)))
            }
        } catch (t: Throwable) {
            runCatching { img.close() }
            cb?.invoke(Result.failure(t))
        }
    }

    private fun extractBlackLevelArray(
        chars: CameraCharacteristics,
        result: TotalCaptureResult
    ): FloatArray {
        val dynBl = result.get(CaptureResult.SENSOR_DYNAMIC_BLACK_LEVEL)
        if (dynBl != null && dynBl.size >= 4) {
            return floatArrayOf(dynBl[0], dynBl[1], dynBl[2], dynBl[3])
        }
        val pat = chars.get(CameraCharacteristics.SENSOR_BLACK_LEVEL_PATTERN)
        if (pat != null) {
            val arr = IntArray(4)
            pat.copyTo(arr, 0)
            return floatArrayOf(arr[0].toFloat(), arr[1].toFloat(), arr[2].toFloat(), arr[3].toFloat())
        }
        return floatArrayOf(64f, 64f, 64f, 64f)
    }

    private fun extractRawCaptureMeta(
        chars: CameraCharacteristics,
        result: TotalCaptureResult,
        width: Int,
        height: Int,
        rowStride: Int,
        uprightRot: Int
    ): RawCaptureMeta {
        val cfa = chars.get(CameraCharacteristics.SENSOR_INFO_COLOR_FILTER_ARRANGEMENT) ?: 0
        val blackLevel = extractBlackLevelArray(chars, result).toList()

        val dynWl = result.get(CaptureResult.SENSOR_DYNAMIC_WHITE_LEVEL)
        val staticWl = chars.get(CameraCharacteristics.SENSOR_INFO_WHITE_LEVEL)
        val whiteLevel = (dynWl ?: staticWl ?: 1023).toFloat()

        val shadingMap = result.get(CaptureResult.STATISTICS_LENS_SHADING_CORRECTION_MAP)
        var shCols = 0
        var shRows = 0
        var shGains = emptyList<Float>()
        if (shadingMap != null && shadingMap.columnCount >= 2 && shadingMap.rowCount >= 2) {
            shCols = shadingMap.columnCount
            shRows = shadingMap.rowCount
            val gains = FloatArray(shCols * shRows * 4)
            shadingMap.copyGainFactors(gains, 0)
            shGains = gains.toList()
        }

        val cm1 = transformToRowMajorFloats(chars.get(CameraCharacteristics.SENSOR_COLOR_TRANSFORM1))
        val cm2 = transformToRowMajorFloats(chars.get(CameraCharacteristics.SENSOR_COLOR_TRANSFORM2))
        val cal1 = transformToRowMajorFloats(chars.get(CameraCharacteristics.SENSOR_CALIBRATION_TRANSFORM1))
        val cal2 = transformToRowMajorFloats(chars.get(CameraCharacteristics.SENSOR_CALIBRATION_TRANSFORM2))
        val fm1 = transformToRowMajorFloats(chars.get(CameraCharacteristics.SENSOR_FORWARD_MATRIX1))
        val fm2 = transformToRowMajorFloats(chars.get(CameraCharacteristics.SENSOR_FORWARD_MATRIX2))

        val illum1 = chars.get(CameraCharacteristics.SENSOR_REFERENCE_ILLUMINANT1) ?: 17
        val illum2 = chars.get(CameraCharacteristics.SENSOR_REFERENCE_ILLUMINANT2)?.toInt() ?: 21

        val neutralRats = result.get(CaptureResult.SENSOR_NEUTRAL_COLOR_POINT)
        val neutralPoint = if (neutralRats != null && neutralRats.size >= 3) {
            listOf(
                neutralRats[0].toFloat().coerceIn(0.05f, 5f),
                neutralRats[1].toFloat().coerceIn(0.05f, 5f),
                neutralRats[2].toFloat().coerceIn(0.05f, 5f)
            )
        } else {
            val gains = result.get(CaptureResult.COLOR_CORRECTION_GAINS)
            if (gains != null && gains.red > 0.05f && gains.greenEven > 0.05f && gains.blue > 0.05f) {
                listOf(1f / gains.red, 1f / gains.greenEven, 1f / gains.blue)
            } else {
                listOf(0.55f, 1.0f, 0.55f)
            }
        }

        val postRawBoost = (result.get(CaptureResult.CONTROL_POST_RAW_SENSITIVITY_BOOST) ?: 100)
            .toFloat()
            .coerceIn(50f, 1600f)
        val measuredIso = (result.get(CaptureResult.SENSOR_SENSITIVITY) ?: lastMeasuredIso).coerceAtLeast(25)
        val measuredExpNs = (result.get(CaptureResult.SENSOR_EXPOSURE_TIME) ?: lastMeasuredExposureNs).coerceAtLeast(1_000L)
        val aeMode = result.get(CaptureResult.CONTROL_AE_MODE) ?: CaptureResult.CONTROL_AE_MODE_ON
        val baselineScale = if (highlightProtectionEv && aeMode != CaptureResult.CONTROL_AE_MODE_OFF) 1.25f else 1.0f

        // Extract factory Brown-Conrady radial/tangential distortion & intrinsics scaled to RAW buffer size
        val rawDist = chars.get(CameraCharacteristics.LENS_DISTORTION)
        val rawIntr = chars.get(CameraCharacteristics.LENS_INTRINSIC_CALIBRATION)
        val preRect = chars.get(CameraCharacteristics.SENSOR_INFO_PRE_CORRECTION_ACTIVE_ARRAY_SIZE)
            ?: chars.get(CameraCharacteristics.SENSOR_INFO_ACTIVE_ARRAY_SIZE)
        val lensDistList = if (rawDist != null && rawDist.size >= 5 && rawDist.all { it.isFinite() }) {
            rawDist.take(5).toList()
        } else {
            emptyList()
        }
        val lensIntrList = if (rawIntr != null && rawIntr.size >= 5 && rawIntr.all { it.isFinite() } && preRect != null && preRect.width() > 0 && preRect.height() > 0) {
            val sx = width.toFloat() / preRect.width().toFloat()
            val sy = height.toFloat() / preRect.height().toFloat()
            listOf(
                rawIntr[0] * sx,
                rawIntr[1] * sy,
                (rawIntr[2] - preRect.left) * sx,
                (rawIntr[3] - preRect.top) * sy,
                rawIntr[4] * sx
            )
        } else {
            emptyList()
        }

        return RawCaptureMeta(
            width = width,
            height = height,
            rowStride = rowStride,
            cfaPattern = cfa,
            blackLevel = blackLevel,
            whiteLevel = whiteLevel,
            shadingCols = shCols,
            shadingRows = shRows,
            shadingGains = shGains,
            colorMatrix1 = cm1,
            colorMatrix2 = cm2,
            calibrationMatrix1 = cal1,
            calibrationMatrix2 = cal2,
            forwardMatrix1 = fm1,
            forwardMatrix2 = fm2,
            illuminant1 = illum1,
            illuminant2 = illum2,
            neutralPoint = neutralPoint,
            rotationDeg = uprightRot,
            baselineExposureScale = baselineScale,
            postRawSensitivityBoost = postRawBoost,
            digitalZoom = currentDigitalZoom.coerceIn(1f, 10f),
            iso = measuredIso,
            exposureNs = measuredExpNs,
            mergedFrames = 1,
            hdrHeadroom = 1.0f,
            superResScale = 1.0f,
            lensDistortion = lensDistList,
            lensIntrinsics = lensIntrList
        )
    }

    private fun transformToRowMajorFloats(t: ColorSpaceTransform?): List<Float> {
        if (t == null) return emptyList()
        val arr = Array(9) { Rational(0, 1) }
        t.copyElements(arr, 0)
        return arr.map { r ->
            val v = r.toFloat()
            if (v.isFinite()) v else 0f
        }
    }

    private fun applyOpticalStabilization(
        builder: CaptureRequest.Builder,
        chars: CameraCharacteristics
    ) {
        val oisModes = chars.get(CameraCharacteristics.LENS_INFO_AVAILABLE_OPTICAL_STABILIZATION)
        if (oisModes?.contains(CameraMetadata.LENS_OPTICAL_STABILIZATION_MODE_ON) == true) {
            builder.set(
                CaptureRequest.LENS_OPTICAL_STABILIZATION_MODE,
                CaptureRequest.LENS_OPTICAL_STABILIZATION_MODE_ON
            )
        }
    }

    private fun applyHighlightHeadroomAe(
        builder: CaptureRequest.Builder,
        chars: CameraCharacteristics
    ) {
        val aeRange = chars.get(CameraCharacteristics.CONTROL_AE_COMPENSATION_RANGE) ?: return
        val step = chars.get(CameraCharacteristics.CONTROL_AE_COMPENSATION_STEP)?.toFloat() ?: return
        if (step <= 0f) return
        val targetEv = if (highlightProtectionEv && activeRawCapture) -0.33f else 0f
        val idx = (targetEv / step).roundToInt().coerceIn(aeRange.lower, aeRange.upper)
        builder.set(CaptureRequest.CONTROL_AE_EXPOSURE_COMPENSATION, idx)
    }

    private fun computeUprightRotation(chars: CameraCharacteristics, deviceOrientationDeg: Int): Int {
        val sensorOrientation = chars.get(CameraCharacteristics.SENSOR_ORIENTATION) ?: 90
        return (sensorOrientation + deviceOrientationDeg + 360) % 360
    }

    private fun rotationToExifOrientation(deg: Int): Int = when (((deg % 360) + 360) % 360) {
        90 -> ExifInterface.ORIENTATION_ROTATE_90
        180 -> ExifInterface.ORIENTATION_ROTATE_180
        270 -> ExifInterface.ORIENTATION_ROTATE_270
        else -> ExifInterface.ORIENTATION_NORMAL
    }

    private fun pickPreviewSize(sizes: List<Size>): Size {
        if (sizes.isEmpty()) return Size(1440, 1080)
        val fourThree = sizes.filter {
            val r = it.width.toFloat() / it.height.coerceAtLeast(1).toFloat()
            abs(r - (4f / 3f)) < 0.08f && it.width in 960..1920
        }
        return fourThree.maxByOrNull { it.width } ?: sizes.firstOrNull { it.width <= 1920 } ?: sizes.first()
    }

    fun closeCamera() {
        synchronized(captureLock) {
            burstTimeoutRunnable?.let { bgHandler?.removeCallbacks(it) }
            burstTimeoutRunnable = null
            if (burstActive) {
                burstActive = false
                clearBurstBuffersLocked()
                LumiEngine.burstAbortDirect()
            }
            stagedRawImage?.close()
            stagedRawImage = null
            stagedCaptureResult = null
        }
        runCatching { captureSession?.close() }
        captureSession = null
        runCatching { cameraDevice?.close() }
        cameraDevice = null
        runCatching { imageReader?.close() }
        imageReader = null
        runCatching { previewSurface?.release() }
        previewSurface = null
    }
}
