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

data class CapturedJpegPacket(
    val jpegFile: File,
    val lensLabel: String
)

/**
 * Pure Camera2 RAW capture controller tuned for OPPO Find X8 (Android 16):
 * - Requests `STATISTICS_LENS_SHADING_MAP_MODE = ON` for corner shading/color correction
 * - Captures unbaked 16-bit Bayer `RAW_SENSOR` directly, bypassing vendor HDR/sharpening
 * - Pairs `Image` and `TotalCaptureResult` by `SENSOR_TIMESTAMP` and writes standard DNG
 *   via Android `DngCreator` alongside full `RawCaptureMeta` for our Rust spectral engine.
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
    private var currentWbMode: String = "auto"
    private var currentDigitalZoom: Float = 1.0f
    private var pendingDisplayZoomLabel: String = "1x"

    private val captureLock = Any()
    private var pendingRawCallback: ((Result<CapturedRawPacket>) -> Unit)? = null
    private var pendingJpegCallback: ((Result<CapturedJpegPacket>) -> Unit)? = null
    private var pendingDngTargetFile: File? = null
    private var pendingJpegTargetFile: File? = null
    private var pendingDeviceRotationDeg = 0
    private var keepDngOnDisk = true

    // Timestamp-keyed pairing between ImageReader frame and TotalCaptureResult
    private var stagedRawImage: Image? = null
    private var stagedCaptureResult: TotalCaptureResult? = null
    private var lastTelemetryMs = 0L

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

    fun updateSettings(highlightProtect: Boolean, highResRaw: Boolean, keepDng: Boolean) {
        val rawSizeChanged = preferHighResRaw != highResRaw
        highlightProtectionEv = highlightProtect
        preferHighResRaw = highResRaw
        keepDngOnDisk = keepDng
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

        // Choose crisp 4:3 preview size (~1440x1080 or 1600x1200)
        val previewSizes = map.getOutputSizes(SurfaceTexture::class.java)?.toList().orEmpty()
        val chosenPreview = pickPreviewSize(previewSizes)
        texture.setDefaultBufferSize(chosenPreview.width, chosenPreview.height)
        onPreviewSizeChosen(chosenPreview.width, chosenPreview.height)

        val pSurface = Surface(texture)
        previewSurface = pSurface

        // Choose RAW_SENSOR or fallback JPEG output
        val rawSizes = map.getOutputSizes(ImageFormat.RAW_SENSOR)?.toList().orEmpty()
        val chosenRaw = if (lens.supportsRaw) {
            FindX8CameraProber.pickBestRawSize(rawSizes, preferHighResRaw)
        } else {
            null
        }

        val reader = if (chosenRaw != null) {
            activeRawCapture = true
            ImageReader.newInstance(chosenRaw.width, chosenRaw.height, ImageFormat.RAW_SENSOR, 2)
        } else {
            activeRawCapture = false
            val w = lens.jpegWidth.coerceAtLeast(1600)
            val h = lens.jpegHeight.coerceAtLeast(1200)
            ImageReader.newInstance(w, h, ImageFormat.JPEG, 2)
        }

        reader.setOnImageAvailableListener({ ir ->
            val img = ir.acquireLatestImage() ?: return@setOnImageAvailableListener
            if (activeRawCapture) {
                synchronized(captureLock) {
                    stagedRawImage?.close()
                    stagedRawImage = img
                    tryCompleteRawCaptureLocked()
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
            val now = System.currentTimeMillis()
            if (now - lastTelemetryMs < 180L) return
            lastTelemetryMs = now

            val expNs = result.get(CaptureResult.SENSOR_EXPOSURE_TIME) ?: 0L
            val iso = result.get(CaptureResult.SENSOR_SENSITIVITY) ?: 0
            val shutterStr = when {
                expNs <= 0L -> "--"
                expNs >= 1_000_000_000L -> "${"%.1f".format(expNs / 1e9)}s"
                else -> "1/${(1_000_000_000.0 / expNs).roundToInt().coerceAtLeast(1)}s"
            }
            val isoStr = if (iso > 0) "ISO $iso" else "ISO --"
            val aeState = result.get(CaptureResult.CONTROL_AE_STATE)
            onTelemetry(
                CameraTelemetry(
                    shutterLabel = shutterStr,
                    isoLabel = isoStr,
                    isRawActive = activeRawCapture,
                    aeLocked = aeState == CaptureResult.CONTROL_AE_STATE_LOCKED
                )
            )
        }
    }

    /** Tap-to-focus and meter at normalized view coordinates (0..1, 0..1). */
    fun focusAt(normX: Float, normY: Float) {
        val camera = cameraDevice ?: return
        val session = captureSession ?: return
        val pSurface = previewSurface ?: return
        val chars = currentCharacteristics ?: return
        val activeRect = chars.get(CameraCharacteristics.SENSOR_INFO_ACTIVE_ARRAY_SIZE) ?: return

        // Map portrait view coords (normX, normY) through active digital zoom into landscape sensor array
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

    /** Capture pure linear `RAW_SENSOR` (or fallback JPEG if secondary lens restricts RAW). */
    fun captureStill(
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

                if (activeRawCapture) {
                    // Disable vendor ISP sharpening/NR/post-processing on RAW capture request
                    set(CaptureRequest.EDGE_MODE, CaptureRequest.EDGE_MODE_OFF)
                    set(CaptureRequest.NOISE_REDUCTION_MODE, CaptureRequest.NOISE_REDUCTION_MODE_OFF)
                    set(CaptureRequest.HOT_PIXEL_MODE, CaptureRequest.HOT_PIXEL_MODE_FAST)
                } else {
                    // For non-RAW fallback lens: ask HAL for minimal sharpening/noise smoothing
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
            Log.e(tag, "captureStill failed", t)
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

            // Save standard Adobe-spec DNG via Android DngCreator (while Image is open!)
            var savedDng: File? = null
            if (keepDngOnDisk && dngTarget != null) {
                runCatching {
                    dngTarget.parentFile?.mkdirs()
                    // Rewind plane buffer for DngCreator!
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

    private fun extractRawCaptureMeta(
        chars: CameraCharacteristics,
        result: TotalCaptureResult,
        width: Int,
        height: Int,
        rowStride: Int,
        uprightRot: Int
    ): RawCaptureMeta {
        val cfa = chars.get(CameraCharacteristics.SENSOR_INFO_COLOR_FILTER_ARRANGEMENT) ?: 0

        // Per-pixel dynamic black level (preferred) or static 2x2 BlackLevelPattern
        val dynBl = result.get(CaptureResult.SENSOR_DYNAMIC_BLACK_LEVEL)
        val blackLevel = if (dynBl != null && dynBl.size >= 4) {
            listOf(dynBl[0], dynBl[1], dynBl[2], dynBl[3])
        } else {
            val pat = chars.get(CameraCharacteristics.SENSOR_BLACK_LEVEL_PATTERN)
            val arr = IntArray(4)
            if (pat != null) {
                pat.copyTo(arr, 0)
                arr.map { it.toFloat() }
            } else {
                listOf(64f, 64f, 64f, 64f)
            }
        }

        val dynWl = result.get(CaptureResult.SENSOR_DYNAMIC_WHITE_LEVEL)
        val staticWl = chars.get(CameraCharacteristics.SENSOR_INFO_WHITE_LEVEL)
        val whiteLevel = (dynWl ?: staticWl ?: 1023).toFloat()

        // Lens Shading Map (critical for OPPO Find X8 corner illumination & color accuracy!)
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

        // DNG Dual-Illuminant Calibration Matrices (row-major guaranteed via copyElements)
        val cm1 = transformToRowMajorFloats(chars.get(CameraCharacteristics.SENSOR_COLOR_TRANSFORM1))
        val cm2 = transformToRowMajorFloats(chars.get(CameraCharacteristics.SENSOR_COLOR_TRANSFORM2))
        val cal1 = transformToRowMajorFloats(chars.get(CameraCharacteristics.SENSOR_CALIBRATION_TRANSFORM1))
        val cal2 = transformToRowMajorFloats(chars.get(CameraCharacteristics.SENSOR_CALIBRATION_TRANSFORM2))
        val fm1 = transformToRowMajorFloats(chars.get(CameraCharacteristics.SENSOR_FORWARD_MATRIX1))
        val fm2 = transformToRowMajorFloats(chars.get(CameraCharacteristics.SENSOR_FORWARD_MATRIX2))

        val illum1 = chars.get(CameraCharacteristics.SENSOR_REFERENCE_ILLUMINANT1) ?: 17
        val illum2 = chars.get(CameraCharacteristics.SENSOR_REFERENCE_ILLUMINANT2)?.toInt() ?: 21

        // Neutral color point (AsShotNeutral)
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

        // Restore Android Camera2 post-RAW digital sensitivity boost (100 = 1.0x, 200 = +1 EV, etc.)
        val postRawBoost = (result.get(CaptureResult.CONTROL_POST_RAW_SENSITIVITY_BOOST) ?: 100).toFloat()
            .coerceIn(50f, 1600f)

        // Compensate gently if highlight-protection AE (-0.33 EV) was explicitly enabled
        val baselineScale = if (highlightProtectionEv) 1.25f else 1.0f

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
            digitalZoom = currentDigitalZoom.coerceIn(1f, 10f)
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
        runCatching { captureSession?.close() }
        captureSession = null
        runCatching { cameraDevice?.close() }
        cameraDevice = null
        runCatching { imageReader?.close() }
        imageReader = null
        runCatching { previewSurface?.release() }
        previewSurface = null
        synchronized(captureLock) {
            stagedRawImage?.close()
            stagedRawImage = null
            stagedCaptureResult = null
        }
    }
}
