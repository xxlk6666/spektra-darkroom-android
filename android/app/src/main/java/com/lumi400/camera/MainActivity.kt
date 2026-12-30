package com.lumi400.camera

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.SurfaceTexture
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.view.OrientationEventListener
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.ContextCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.lumi400.camera.camera.FindX8CameraProber
import com.lumi400.camera.camera.LumiCameraController
import com.lumi400.camera.engine.*
import com.lumi400.camera.storage.LightTableRepository
import com.lumi400.camera.storage.NativeDngScanner
import com.lumi400.camera.ui.CameraScreen
import com.lumi400.camera.ui.DarkroomScreen
import com.lumi400.camera.ui.DiagnosticsAndSettingsSheet
import com.lumi400.camera.ui.LightTableScreen
import com.lumi400.camera.ui.theme.LumiColors
import com.lumi400.camera.ui.theme.LumiTheme
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.encodeToString
import java.io.File
import java.text.SimpleDateFormat
import java.util.*

private enum class AppPage {
    CAMERA, LIGHT_TABLE, DARKROOM
}

class MainActivity : ComponentActivity() {

    private var orientationListener: OrientationEventListener? = null
    private var deviceOrientationDeg: Int = 0
    private val sharedUrisState = mutableStateOf<List<Uri>>(emptyList())

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // Force crisp light status/navigation bar icons on our obsidian darkroom theme (Android 16!)
        enableEdgeToEdge(
            statusBarStyle = SystemBarStyle.dark(android.graphics.Color.TRANSPARENT),
            navigationBarStyle = SystemBarStyle.dark(android.graphics.Color.TRANSPARENT)
        )

        extractSharedUris(intent)?.let { uris ->
            if (uris.isNotEmpty()) sharedUrisState.value = uris
        }

        orientationListener = object : OrientationEventListener(this) {
            override fun onOrientationChanged(orientation: Int) {
                if (orientation == ORIENTATION_UNKNOWN) return
                deviceOrientationDeg = when {
                    orientation in 45..134 -> 90
                    orientation in 135..224 -> 180
                    orientation in 225..314 -> 270
                    else -> 0
                }
            }
        }
        orientationListener?.enable()

        setContent {
            LumiTheme {
                Lumi400App(
                    getDeviceOrientation = { deviceOrientationDeg },
                    incomingSharedUris = sharedUrisState.value,
                    onConsumeSharedUris = { sharedUrisState.value = emptyList() }
                )
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        extractSharedUris(intent)?.let { uris ->
            if (uris.isNotEmpty()) sharedUrisState.value = uris
        }
    }

    override fun onDestroy() {
        orientationListener?.disable()
        super.onDestroy()
    }

    @Suppress("DEPRECATION")
    private fun extractSharedUris(intent: Intent?): List<Uri>? {
        if (intent == null) return null
        return when (intent.action) {
            Intent.ACTION_SEND -> {
                val uri = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
                } else {
                    intent.getParcelableExtra(Intent.EXTRA_STREAM)
                }
                if (uri != null) listOf(uri) else null
            }
            Intent.ACTION_SEND_MULTIPLE -> {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java)
                } else {
                    intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM)
                }
            }
            else -> null
        }
    }
}

@Composable
private fun Lumi400App(
    getDeviceOrientation: () -> Int,
    incomingSharedUris: List<Uri>,
    onConsumeSharedUris: () -> Unit
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val repository = remember { LightTableRepository(context) }
    val dngScanner = remember { NativeDngScanner(context) }

    val mediaPermission = remember {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            Manifest.permission.READ_MEDIA_IMAGES
        } else {
            Manifest.permission.READ_EXTERNAL_STORAGE
        }
    }

    var hasCameraPermission by remember {
        mutableStateOf(
            ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) ==
                PackageManager.PERMISSION_GRANTED
        )
    }

    var hasMediaPermission by remember {
        mutableStateOf(
            ContextCompat.checkSelfPermission(context, mediaPermission) ==
                PackageManager.PERMISSION_GRANTED
        )
    }

    val cameraPermissionLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestPermission()
    ) { granted ->
        hasCameraPermission = granted
    }

    var page by remember { mutableStateOf(AppPage.CAMERA) }
    var engineReady by remember { mutableStateOf(false) }
    var backendInfo by remember { mutableStateOf("正在初始化物理暗房引擎...") }
    var presets by remember { mutableStateOf<List<FilmPreset>>(emptyList()) }
    var recipe by remember { mutableStateOf(LumiRecipe()) }
    var settings by remember { mutableStateOf(AppSettings()) }

    var lenses by remember { mutableStateOf<List<CameraLensInfo>>(emptyList()) }
    var displayZoom by remember { mutableStateOf(1.0f) }
    val selectedLens = remember(lenses, displayZoom) {
        if (lenses.isEmpty()) null
        else {
            val candidates = lenses.filter { it.baseZoomRatio <= displayZoom + 0.03f }
            candidates.maxByOrNull { it.baseZoomRatio } ?: lenses.minByOrNull { it.baseZoomRatio }
        }
    }
    val digitalCropFactor = remember(selectedLens, displayZoom) {
        val base = selectedLens?.baseZoomRatio?.coerceAtLeast(0.5f) ?: 1.0f
        (displayZoom / base).coerceIn(1.0f, 10.0f)
    }
    var diagnosticReport by remember { mutableStateOf("正在探测相机硬件...") }
    var telemetry by remember { mutableStateOf(CameraTelemetry()) }
    var previewBufferSize by remember { mutableStateOf(1440 to 1080) }
    var surfaceTexture by remember { mutableStateOf<SurfaceTexture?>(null) }

    var lutBytes by remember { mutableStateOf<ByteArray?>(null) }
    val lutSize = 25

    var photos by remember { mutableStateOf<List<LightTablePhoto>>(emptyList()) }
    var activeDarkroomPhoto by remember { mutableStateOf<LightTablePhoto?>(null) }
    var isCapturing by remember { mutableStateOf(false) }
    var burstProgress by remember { mutableStateOf<Pair<Int, Int>?>(null) }
    var developingCount by remember { mutableStateOf(0) }
    var shutterFlashTick by remember { mutableStateOf(0) }
    var isImporting by remember { mutableStateOf(false) }
    var isSyncingMasterDng by remember { mutableStateOf(false) }
    var showSettingsSheet by remember { mutableStateOf(false) }
    var isResumed by remember { mutableStateOf(true) }
    var resumeCount by remember { mutableStateOf(0) }

    // Shared import helper (used by manual picker, Share-to-Lumi400, AND Master Mode Auto-Sync!)
    suspend fun importAndDevelopUri(
        uri: Uri,
        lensTag: String,
        sourceOverride: String?,
        openDarkroomAfter: Boolean,
        autoSaveGallery: Boolean
    ): Result<LightTablePhoto> {
        val id = "DNG_${System.currentTimeMillis()}_${(100..999).random()}"
        val slot = repository.createPhotoSlot(id)
        return runCatching {
            val (copiedFile, detectedTag) = repository.copyExternalUriToSlot(uri, slot)
            val importRecipe = recipe.copy(
                scanNegative = false,
                autoExposure = true,
                mediumFormat = settings.mediumFormat,
                displayP3 = settings.displayP3
            )
            val dims = LumiEngine.developFileToBundle(
                inputPath = copiedFile.absolutePath,
                metaPath = "",
                recipe = importRecipe,
                outJpegPath = slot.developedFile.absolutePath,
                outThumbPath = slot.thumbFile.absolutePath,
                outNegThumbPath = slot.negThumbFile.absolutePath
            ).getOrThrow()

            val newPhoto = LightTablePhoto(
                id = id,
                timestampMs = System.currentTimeMillis(),
                rawPath = copiedFile.absolutePath,
                metaPath = "",
                developedPath = slot.developedFile.absolutePath,
                thumbPath = slot.thumbFile.absolutePath,
                negThumbPath = slot.negThumbFile.absolutePath,
                recipe = importRecipe,
                lensLabel = lensTag,
                sourceType = sourceOverride ?: detectedTag,
                width = dims.first,
                height = dims.second,
                isDeveloping = false
            )
            photos = listOf(newPhoto) + photos
            repository.savePhotos(photos)

            if (autoSaveGallery) {
                repository.saveFileToGallery(
                    sourceFile = slot.developedFile,
                    displayName = "LUMI400_$id.jpg",
                    mimeType = "image/jpeg"
                )
            }
            if (openDarkroomAfter) {
                activeDarkroomPhoto = newPhoto
                page = AppPage.DARKROOM
            }
            newPhoto
        }
    }

    fun triggerMasterDngSync(manualTrigger: Boolean) {
        if (isSyncingMasterDng || !engineReady || !hasMediaPermission) return
        scope.launch {
            isSyncingMasterDng = true
            try {
                val found = dngScanner.findNewMasterModeDngs(
                    maxBatch = if (manualTrigger) 5 else 3,
                    includeRecentOnFirstSync = manualTrigger
                )
                if (found.isEmpty()) {
                    if (manualTrigger) {
                        Toast.makeText(
                            context,
                            "暂未发现新的大师模式 DNG（请先在 OPPO 相机大师模式开启 RAW 拍摄）",
                            Toast.LENGTH_LONG
                        ).show()
                    }
                } else {
                    var okCount = 0
                    var lastImported: LightTablePhoto? = null
                    developingCount += found.size
                    for (item in found) {
                        val res = importAndDevelopUri(
                            uri = item.uri,
                            lensTag = "大师",
                            sourceOverride = "MASTER_DNG",
                            openDarkroomAfter = false,
                            autoSaveGallery = settings.autoSaveToGallery
                        )
                        developingCount = (developingCount - 1).coerceAtLeast(0)
                        res.onSuccess { p ->
                            dngScanner.markImported(item.mediaId, item.dateAddedSec)
                            okCount += 1
                            lastImported = p
                        }
                    }
                    if (okCount > 0) {
                        Toast.makeText(
                            context,
                            "已自动显影 $okCount 张 OPPO 大师模式 DNG 并存入相册",
                            Toast.LENGTH_LONG
                        ).show()
                        if (manualTrigger && okCount == 1 && lastImported != null) {
                            activeDarkroomPhoto = lastImported
                            page = AppPage.DARKROOM
                        }
                    }
                }
            } finally {
                isSyncingMasterDng = false
            }
        }
    }

    val mediaPermissionLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestPermission()
    ) { granted ->
        hasMediaPermission = granted
        if (granted) {
            triggerMasterDngSync(manualTrigger = true)
        } else {
            Toast.makeText(context, "需要相册读取权限才能自动扫描大师模式 DNG", Toast.LENGTH_LONG).show()
        }
    }

    val lifecycleOwner = LocalLifecycleOwner.current
    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event ->
            when (event) {
                Lifecycle.Event.ON_RESUME -> {
                    isResumed = true
                    resumeCount += 1
                }
                Lifecycle.Event.ON_PAUSE -> isResumed = false
                else -> {}
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }

    // Camera2 controller lifecycle
    val cameraController = remember {
        LumiCameraController(
            context = context,
            onTelemetry = { telemetry = it },
            onPreviewSizeChosen = { w, h -> previewBufferSize = w to h },
            onError = { msg ->
                scope.launch(Dispatchers.Main) {
                    Toast.makeText(context, msg, Toast.LENGTH_SHORT).show()
                }
            }
        )
    }

    DisposableEffect(Unit) {
        onDispose { cameraController.stopBackgroundThread() }
    }

    // Boot spectral engine + load Light Table
    LaunchedEffect(Unit) {
        photos = repository.loadPhotos()
        val initRes = LumiEngine.ensureInitialized(context)
        initRes.onSuccess { info ->
            backendInfo = info
            engineReady = true
            presets = LumiEngine.getPresets()
        }.onFailure { err ->
            backendInfo = "引擎初始化失败: ${err.message}"
        }
    }

    // Handle photos shared from OPPO Gallery -> "分享 -> Lumi 400"
    LaunchedEffect(engineReady, incomingSharedUris) {
        if (!engineReady || incomingSharedUris.isEmpty()) return@LaunchedEffect
        val batch = incomingSharedUris.toList()
        onConsumeSharedUris()
        isImporting = true
        developingCount += batch.size
        var lastOk: LightTablePhoto? = null
        for (uri in batch) {
            val res = importAndDevelopUri(
                uri = uri,
                lensTag = "分享",
                sourceOverride = null,
                openDarkroomAfter = false,
                autoSaveGallery = settings.autoSaveToGallery
            )
            developingCount = (developingCount - 1).coerceAtLeast(0)
            res.onSuccess { lastOk = it }
                .onFailure { err ->
                    Toast.makeText(context, "显影失败: ${err.message}", Toast.LENGTH_LONG).show()
                }
        }
        isImporting = false
        if (lastOk != null) {
            if (batch.size == 1) {
                activeDarkroomPhoto = lastOk
                page = AppPage.DARKROOM
            } else {
                page = AppPage.LIGHT_TABLE
                Toast.makeText(context, "已完成 ${batch.size} 张照片显影", Toast.LENGTH_SHORT).show()
            }
        }
    }

    // Auto-sync newly shot OPPO Master Mode DNGs whenever returning to Lumi 400
    LaunchedEffect(engineReady, resumeCount, settings.autoSyncMasterDng, hasMediaPermission) {
        if (engineReady && resumeCount > 0 && settings.autoSyncMasterDng && hasMediaPermission) {
            delay(350)
            triggerMasterDngSync(manualTrigger = false)
        }
    }

    LaunchedEffect(hasCameraPermission) {
        if (hasCameraPermission) {
            val probe = withContext(Dispatchers.Default) {
                FindX8CameraProber.probeBackLenses(context)
            }
            lenses = probe.lenses
            diagnosticReport = probe.diagnosticReport
        }
    }

    // Keep digital crop zoom & hardware AWB lock synced into CameraController without reopening lens
    LaunchedEffect(digitalCropFactor) {
        cameraController.setDigitalZoom(digitalCropFactor)
    }
    LaunchedEffect(recipe.wbMode) {
        cameraController.setWbMode(recipe.wbMode)
    }

    // Open or close Camera2 cleanly when page/lifecycle/physical lens/surface changes
    LaunchedEffect(page, isResumed, hasCameraPermission, selectedLens?.id, surfaceTexture) {
        if (page == AppPage.CAMERA && isResumed && hasCameraPermission && selectedLens != null && surfaceTexture != null) {
            cameraController.setWbMode(recipe.wbMode)
            cameraController.setDigitalZoom(digitalCropFactor)
            cameraController.updateSettings(
                highlightProtect = settings.highlightProtectionEv,
                highResRaw = settings.preferHighResRaw,
                keepDng = settings.keepRawDng,
                burstMode = settings.proRawBurstMode
            )
            cameraController.openLens(selectedLens, surfaceTexture!!)
        } else {
            cameraController.closeCamera()
        }
    }

    // Regenerate real-time spektrafilm-rs 3D LUT for 60fps viewfinder whenever recipe changes
    LaunchedEffect(engineReady, recipe) {
        if (!engineReady) return@LaunchedEffect
        delay(25)
        val generated = LumiEngine.generatePreviewLut(recipe, lutSize)
        if (generated != null) {
            lutBytes = generated
        }
    }

    // Manual SAF DNG / Photo Importer
    val importLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.OpenDocument()
    ) { uri ->
        if (uri == null) return@rememberLauncherForActivityResult
        scope.launch {
            isImporting = true
            val res = importAndDevelopUri(
                uri = uri,
                lensTag = "导入",
                sourceOverride = null,
                openDarkroomAfter = true,
                autoSaveGallery = false
            )
            res.onFailure { err ->
                Toast.makeText(context, "导入显影失败: ${err.message}", Toast.LENGTH_LONG).show()
            }
            isImporting = false
        }
    }

    fun openOppoMasterCamera() {
        val launched = NativeDngScanner.launchNativeCamera(context)
        if (launched) {
            Toast.makeText(
                context,
                "请用大师模式（RAW/RAW MAX）拍摄，切回 Lumi 400 即自动显影",
                Toast.LENGTH_LONG
            ).show()
        } else {
            Toast.makeText(context, "未找到系统相机，请手动打开 OPPO 相机大师模式", Toast.LENGTH_SHORT).show()
        }
    }

    if (!hasCameraPermission) {
        CameraPermissionOnboarding(
            onRequestPermission = { cameraPermissionLauncher.launch(Manifest.permission.CAMERA) }
        )
        return
    }

    when (page) {
        AppPage.CAMERA -> {
            CameraScreen(
                presets = presets,
                recipe = recipe,
                lenses = lenses,
                selectedLens = selectedLens,
                displayZoom = displayZoom,
                digitalCropFactor = digitalCropFactor,
                telemetry = telemetry,
                settings = settings,
                latestPhoto = photos.firstOrNull(),
                isCapturing = isCapturing,
                burstProgress = burstProgress,
                isDevelopingCount = developingCount,
                shutterFlashTick = shutterFlashTick,
                lutBytes = lutBytes,
                lutSize = lutSize,
                previewBufferSize = previewBufferSize,
                onSurfaceTextureReady = { st -> surfaceTexture = st },
                onZoomChange = { z ->
                    val minZ = lenses.minOfOrNull { it.baseZoomRatio }?.coerceAtMost(1.0f) ?: 1.0f
                    displayZoom = z.coerceIn(minZ, 10.0f)
                },
                onRecipeChange = { recipe = it },
                onSelectPreset = { preset ->
                    recipe = recipe.copy(
                        filmStock = preset.filmStock,
                        paperStock = preset.paperStock,
                        halationStrength = preset.defaultHalation,
                        grainStrength = preset.defaultGrain
                    )
                },
                onFocusAt = { nx, ny -> cameraController.focusAt(nx, ny) },
                onCapture = {
                    if (isCapturing || !engineReady) return@CameraScreen
                    isCapturing = true
                    shutterFlashTick += 1
                    val id = "LUMI_${SimpleDateFormat("yyyyMMdd_HHmmss_SSS", Locale.US).format(Date())}"
                    val slot = repository.createPhotoSlot(id)
                    val zoomLabel = if (kotlin.math.abs(displayZoom - kotlin.math.round(displayZoom)) < 0.06f && displayZoom >= 1f) {
                        "${displayZoom.toInt()}x"
                    } else {
                        "${"%.1f".format(displayZoom)}x"
                    }
                    val captureRecipe = recipe.copy(
                        cropZoom = digitalCropFactor,
                        mediumFormat = settings.mediumFormat,
                        displayP3 = settings.displayP3
                    )
                    val devOrient = getDeviceOrientation()

                    cameraController.capturePhoto(
                        dngTargetFile = slot.rawFile,
                        jpegFallbackTargetFile = slot.fallbackJpegFile,
                        deviceOrientationDeg = devOrient,
                        displayZoomLabel = zoomLabel,
                        onBurstProgress = { got, total ->
                            scope.launch(Dispatchers.Main) {
                                burstProgress = got to total
                            }
                        },
                        onBurstCaptured = { burstRes ->
                            scope.launch {
                                isCapturing = false
                                burstProgress = null
                                burstRes.onSuccess { packet ->
                                    developingCount += 1
                                    withContext(Dispatchers.IO) {
                                        slot.metaFile.writeText(LumiEngine.json.encodeToString(packet.meta))
                                    }
                                    val devRes = LumiEngine.burstFinishAndDevelop(
                                        meta = packet.meta,
                                        recipe = captureRecipe,
                                        outLrawPath = slot.mergedLrawFile.absolutePath,
                                        outJpegPath = slot.developedFile.absolutePath,
                                        outThumbPath = slot.thumbFile.absolutePath,
                                        outNegThumbPath = slot.negThumbFile.absolutePath
                                    )
                                    devRes.onSuccess { out ->
                                        repository.stampExifMetadata(
                                            jpegFile = slot.developedFile,
                                            meta = packet.meta,
                                            lens = selectedLens,
                                            recipe = captureRecipe
                                        )
                                        val entry = LightTablePhoto(
                                            id = id,
                                            timestampMs = System.currentTimeMillis(),
                                            rawPath = slot.mergedLrawFile.absolutePath,
                                            metaPath = slot.metaFile.absolutePath,
                                            developedPath = slot.developedFile.absolutePath,
                                            thumbPath = slot.thumbFile.absolutePath,
                                            negThumbPath = slot.negThumbFile.absolutePath,
                                            recipe = captureRecipe,
                                            lensLabel = packet.lensLabel,
                                            sourceType = "PRORAW_BURST",
                                            width = out.width,
                                            height = out.height,
                                            isDeveloping = false
                                        )
                                        photos = listOf(entry) + photos
                                        repository.savePhotos(photos)

                                        if (settings.autoSaveToGallery) {
                                            repository.saveFileToGallery(
                                                sourceFile = slot.developedFile,
                                                displayName = "$id.jpg",
                                                mimeType = "image/jpeg"
                                            )
                                        }
                                        val brText = if (out.bracketFrames > 0) "+${out.bracketFrames}高光" else ""
                                        Toast.makeText(
                                            context,
                                            "ProRAW ${out.normalFrames}${brText}帧融合显影完成",
                                            Toast.LENGTH_SHORT
                                        ).show()
                                    }.onFailure { err ->
                                        Toast.makeText(context, "ProRAW 融合显影失败: ${err.message}", Toast.LENGTH_LONG).show()
                                    }
                                    developingCount = (developingCount - 1).coerceAtLeast(0)
                                }.onFailure { err ->
                                    Toast.makeText(context, "连拍失败: ${err.message}", Toast.LENGTH_SHORT).show()
                                }
                            }
                        },
                        onRawCaptured = { rawRes ->
                            scope.launch {
                                isCapturing = false
                                rawRes.onSuccess { packet ->
                                    developingCount += 1
                                    withContext(Dispatchers.IO) {
                                        slot.metaFile.writeText(LumiEngine.json.encodeToString(packet.meta))
                                    }
                                    val devRes = LumiEngine.developRawCapture(
                                        rawBytes = packet.rawBytes,
                                        meta = packet.meta,
                                        recipe = captureRecipe,
                                        outJpegPath = slot.developedFile.absolutePath,
                                        outThumbPath = slot.thumbFile.absolutePath,
                                        outNegThumbPath = slot.negThumbFile.absolutePath
                                    )
                                    devRes.onSuccess { dims ->
                                        repository.stampExifMetadata(
                                            jpegFile = slot.developedFile,
                                            meta = packet.meta,
                                            lens = selectedLens,
                                            recipe = captureRecipe
                                        )
                                        val entry = LightTablePhoto(
                                            id = id,
                                            timestampMs = System.currentTimeMillis(),
                                            rawPath = packet.dngFile?.absolutePath ?: slot.developedFile.absolutePath,
                                            metaPath = if (packet.dngFile != null) slot.metaFile.absolutePath else "",
                                            developedPath = slot.developedFile.absolutePath,
                                            thumbPath = slot.thumbFile.absolutePath,
                                            negThumbPath = slot.negThumbFile.absolutePath,
                                            recipe = captureRecipe,
                                            lensLabel = packet.lensLabel,
                                            sourceType = "CAMERA_RAW",
                                            width = dims.first,
                                            height = dims.second,
                                            isDeveloping = false
                                        )
                                        photos = listOf(entry) + photos
                                        repository.savePhotos(photos)

                                        if (settings.autoSaveToGallery) {
                                            repository.saveFileToGallery(
                                                sourceFile = slot.developedFile,
                                                displayName = "$id.jpg",
                                                mimeType = "image/jpeg"
                                            )
                                        }
                                    }.onFailure { err ->
                                        Toast.makeText(context, "暗房显影失败: ${err.message}", Toast.LENGTH_LONG).show()
                                    }
                                    developingCount = (developingCount - 1).coerceAtLeast(0)
                                }.onFailure { err ->
                                    Toast.makeText(context, "拍照失败: ${err.message}", Toast.LENGTH_SHORT).show()
                                }
                            }
                        },
                        onJpegCaptured = { jpgRes ->
                            scope.launch {
                                isCapturing = false
                                jpgRes.onSuccess { packet ->
                                    developingCount += 1
                                    val devRes = LumiEngine.developFileToBundle(
                                        inputPath = packet.jpegFile.absolutePath,
                                        metaPath = "",
                                        recipe = captureRecipe,
                                        outJpegPath = slot.developedFile.absolutePath,
                                        outThumbPath = slot.thumbFile.absolutePath,
                                        outNegThumbPath = slot.negThumbFile.absolutePath
                                    )
                                    devRes.onSuccess { dims ->
                                        val entry = LightTablePhoto(
                                            id = id,
                                            timestampMs = System.currentTimeMillis(),
                                            rawPath = packet.jpegFile.absolutePath,
                                            metaPath = "",
                                            developedPath = slot.developedFile.absolutePath,
                                            thumbPath = slot.thumbFile.absolutePath,
                                            negThumbPath = slot.negThumbFile.absolutePath,
                                            recipe = captureRecipe,
                                            lensLabel = packet.lensLabel,
                                            sourceType = "CAMERA_STD",
                                            width = dims.first,
                                            height = dims.second,
                                            isDeveloping = false
                                        )
                                        photos = listOf(entry) + photos
                                        repository.savePhotos(photos)

                                        if (settings.autoSaveToGallery) {
                                            repository.saveFileToGallery(
                                                sourceFile = slot.developedFile,
                                                displayName = "$id.jpg",
                                                mimeType = "image/jpeg"
                                            )
                                        }
                                    }.onFailure { err ->
                                        Toast.makeText(context, "显影失败: ${err.message}", Toast.LENGTH_LONG).show()
                                    }
                                    developingCount = (developingCount - 1).coerceAtLeast(0)
                                }.onFailure { err ->
                                    Toast.makeText(context, "拍照失败: ${err.message}", Toast.LENGTH_SHORT).show()
                                }
                            }
                        }
                    )
                },
                onLaunchNativeMasterCamera = {
                    if (!hasMediaPermission && settings.autoSyncMasterDng) {
                        mediaPermissionLauncher.launch(mediaPermission)
                    } else {
                        openOppoMasterCamera()
                    }
                },
                onOpenLightTable = { page = AppPage.LIGHT_TABLE },
                onOpenSettings = { showSettingsSheet = true }
            )
        }

        AppPage.LIGHT_TABLE -> {
            LightTableScreen(
                photos = photos,
                isImporting = isImporting,
                isSyncingMasterDng = isSyncingMasterDng,
                onBack = { page = AppPage.CAMERA },
                onOpenDarkroom = { photo ->
                    activeDarkroomPhoto = photo
                    page = AppPage.DARKROOM
                },
                onImportDngClick = {
                    importLauncher.launch(arrayOf("*/*"))
                },
                onSyncMasterDngClick = {
                    if (!hasMediaPermission) {
                        mediaPermissionLauncher.launch(mediaPermission)
                    } else {
                        triggerMasterDngSync(manualTrigger = true)
                    }
                },
                onLaunchNativeMasterCamera = { openOppoMasterCamera() },
                onExportContactSheet = { chosen ->
                    scope.launch {
                        val label = chosen.firstOrNull()?.recipe?.filmStock
                            ?.uppercase(Locale.ROOT)?.replace('_', ' ') ?: "LUMI 400"
                        val res = repository.exportContactSheetToGallery(chosen, label)
                        res.onSuccess {
                            Toast.makeText(context, "联系表已保存到相册 DCIM/Lumi400", Toast.LENGTH_SHORT).show()
                        }.onFailure { err ->
                            Toast.makeText(context, "导出联系表失败: ${err.message}", Toast.LENGTH_LONG).show()
                        }
                    }
                }
            )
        }

        AppPage.DARKROOM -> {
            val photo = activeDarkroomPhoto
            if (photo == null) {
                page = AppPage.LIGHT_TABLE
            } else {
                DarkroomScreen(
                    photo = photo,
                    presets = presets,
                    onBack = { page = AppPage.LIGHT_TABLE },
                    onDelete = { toDelete ->
                        scope.launch {
                            photos = repository.deletePhoto(toDelete, photos)
                            activeDarkroomPhoto = null
                            page = AppPage.LIGHT_TABLE
                        }
                    },
                    onSaveAndExport = { targetPhoto, newRecipe, format ->
                        scope.launch {
                            Toast.makeText(context, "正在全分辨率暗房印相...", Toast.LENGTH_SHORT).show()
                            val ext = when (format) {
                                "tiff16" -> "tif"
                                "png" -> "png"
                                else -> "jpg"
                            }
                            val mime = when (format) {
                                "tiff16" -> "image/tiff"
                                "png" -> "image/png"
                                else -> "image/jpeg"
                            }
                            val tmpExport = File(context.cacheDir, "${targetPhoto.id}_export.$ext")
                            val res = LumiEngine.developFileExport(
                                inputPath = targetPhoto.rawPath,
                                metaPath = targetPhoto.metaPath,
                                recipe = newRecipe,
                                outputPath = tmpExport.absolutePath,
                                format = format
                            )
                            res.onSuccess { dims ->
                                if (format == "jpeg") {
                                    LumiEngine.developFileToBundle(
                                        inputPath = targetPhoto.rawPath,
                                        metaPath = targetPhoto.metaPath,
                                        recipe = newRecipe,
                                        outJpegPath = targetPhoto.developedPath,
                                        outThumbPath = targetPhoto.thumbPath,
                                        outNegThumbPath = targetPhoto.negThumbPath
                                    )
                                }
                                val updated = targetPhoto.copy(
                                    recipe = newRecipe,
                                    width = dims.first,
                                    height = dims.second
                                )
                                photos = photos.map { if (it.id == updated.id) updated else it }
                                activeDarkroomPhoto = updated
                                repository.savePhotos(photos)

                                val outName = "LUMI400_${targetPhoto.id}_${System.currentTimeMillis() % 10000}.$ext"
                                val galRes = repository.saveFileToGallery(tmpExport, outName, mime)
                                tmpExport.delete()
                                galRes.onSuccess {
                                    Toast.makeText(
                                        context,
                                        "已保存到相册 DCIM/Lumi400 (${dims.first}x${dims.second})",
                                        Toast.LENGTH_LONG
                                    ).show()
                                }.onFailure { err ->
                                    Toast.makeText(context, "写入相册失败: ${err.message}", Toast.LENGTH_LONG).show()
                                }
                            }.onFailure { err ->
                                Toast.makeText(context, "导出失败: ${err.message}", Toast.LENGTH_LONG).show()
                            }
                        }
                    }
                )
            }
        }
    }

    if (showSettingsSheet) {
        DiagnosticsAndSettingsSheet(
            settings = settings,
            backendInfo = backendInfo,
            diagnosticReport = diagnosticReport,
            onUpdateSettings = { newSettings ->
                settings = newSettings
                recipe = recipe.copy(
                    mediumFormat = newSettings.mediumFormat,
                    displayP3 = newSettings.displayP3
                )
                cameraController.updateSettings(
                    highlightProtect = newSettings.highlightProtectionEv,
                    highResRaw = newSettings.preferHighResRaw,
                    keepDng = newSettings.keepRawDng,
                    burstMode = newSettings.proRawBurstMode
                )
            },
            onDismiss = { showSettingsSheet = false }
        )
    }
}

@Composable
private fun CameraPermissionOnboarding(onRequestPermission: () -> Unit) {
    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(LumiColors.Obsidian)
            .padding(32.dp),
        contentAlignment = Alignment.Center
    ) {
        Column(
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(14.dp)
        ) {
            Text(
                text = "LUMI 400",
                color = LumiColors.WarmAmber,
                fontSize = 26.sp,
                fontFamily = FontFamily.Monospace,
                fontWeight = FontWeight.Bold,
                letterSpacing = 4.sp
            )
            Text(
                text = "数字胶片暗房 · Find X8 定制版",
                color = LumiColors.PaperIvory,
                fontSize = 15.sp
            )
            Text(
                text = "支持内置纯线性 RAW 即拍即显影\n同时支持 OPPO 原生大师模式 RAW / RAW MAX 自动同步暗房显影",
                color = LumiColors.MutedSand,
                fontSize = 12.sp,
                textAlign = TextAlign.Center,
                lineHeight = 19.sp
            )
            Spacer(Modifier.height(10.dp))
            Button(
                onClick = onRequestPermission,
                colors = ButtonDefaults.buttonColors(
                    containerColor = LumiColors.WarmAmber,
                    contentColor = LumiColors.Obsidian
                ),
                shape = RoundedCornerShape(10.dp),
                contentPadding = PaddingValues(horizontal = 28.dp, vertical = 12.dp)
            ) {
                Text("授予相机权限并进入暗房", fontWeight = FontWeight.Bold, fontSize = 14.sp)
            }
        }
    }
}
