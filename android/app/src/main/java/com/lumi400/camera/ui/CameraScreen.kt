package com.lumi400.camera.ui

import android.graphics.BitmapFactory
import android.graphics.SurfaceTexture
import android.view.HapticFeedbackConstants
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.CameraRoll
import androidx.compose.material.icons.outlined.PhotoLibrary
import androidx.compose.material.icons.outlined.Tune
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.scale
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import com.lumi400.camera.camera.FilmViewfinderGLView
import com.lumi400.camera.engine.*
import com.lumi400.camera.ui.components.FilmRollBottomSheet
import com.lumi400.camera.ui.components.MechanicalSingleDial
import com.lumi400.camera.ui.components.withValue
import com.lumi400.camera.ui.theme.LumiColors
import kotlinx.coroutines.delay
import java.io.File
import kotlin.math.abs

@Composable
fun CameraScreen(
    presets: List<FilmPreset>,
    recipe: LumiRecipe,
    lenses: List<CameraLensInfo>,
    selectedLens: CameraLensInfo?,
    displayZoom: Float,
    digitalCropFactor: Float,
    telemetry: CameraTelemetry,
    settings: AppSettings,
    latestPhoto: LightTablePhoto?,
    isCapturing: Boolean,
    burstProgress: Pair<Int, Int>?,
    isDevelopingCount: Int,
    shutterFlashTick: Int,
    lutBytes: ByteArray?,
    lutSize: Int,
    previewBufferSize: Pair<Int, Int>,
    onSurfaceTextureReady: (SurfaceTexture) -> Unit,
    onZoomChange: (Float) -> Unit,
    onCycleBurstMode: () -> Unit,
    onRecipeChange: (LumiRecipe) -> Unit,
    onSelectPreset: (FilmPreset) -> Unit,
    onFocusAt: (Float, Float) -> Unit,
    onCapture: () -> Unit,
    onLaunchNativeMasterCamera: () -> Unit,
    onOpenLightTable: () -> Unit,
    onOpenSettings: () -> Unit
) {
    val view = LocalView.current
    var selectedDialMode by remember { mutableStateOf(DialMode.EXPOSURE) }
    var showFilmSheet by remember { mutableStateOf(false) }
    var focusReticle by remember { mutableStateOf<Offset?>(null) }
    var showShutterFlash by remember { mutableStateOf(false) }
    var showNegativeReveal by remember { mutableStateOf(false) }
    var showZoomHud by remember { mutableStateOf(false) }

    val minZoom = remember(lenses) {
        lenses.minOfOrNull { it.baseZoomRatio }?.coerceAtMost(1.0f) ?: 1.0f
    }
    val zoomPresets = remember(lenses) {
        val list = mutableListOf<Float>()
        if (lenses.any { it.baseZoomRatio <= 0.75f }) list.add(0.6f)
        list.add(1.0f)
        list.add(2.0f)
        list.add(3.0f)
        list.add(6.0f)
        list
    }
    val latestDisplayZoom by rememberUpdatedState(displayZoom)
    val latestMinZoom by rememberUpdatedState(minZoom)
    val wbPreset = remember(recipe.wbMode) { WbPreset.fromCode(recipe.wbMode) }

    LaunchedEffect(displayZoom) {
        showZoomHud = true
        delay(1200)
        showZoomHud = false
    }

    val cameraDialModes = remember {
        listOf(
            DialMode.EXPOSURE,
            DialMode.WHITE_BALANCE,
            DialMode.TINT,
            DialMode.HIGHLIGHTS,
            DialMode.SKIN_TONE
        )
    }

    val activePreset = remember(presets, recipe.filmStock, recipe.paperStock) {
        presets.firstOrNull {
            it.filmStock == recipe.filmStock && it.paperStock == recipe.paperStock
        } ?: presets.firstOrNull()
    }

    // Trigger iconic orange film-base flash & negative-to-print thumbnail reveal on shutter press
    LaunchedEffect(shutterFlashTick) {
        if (shutterFlashTick > 0) {
            showShutterFlash = true
            showNegativeReveal = true
            delay(130)
            showShutterFlash = false
            delay(1100)
            showNegativeReveal = false
        }
    }

    LaunchedEffect(focusReticle) {
        if (focusReticle != null) {
            delay(1500)
            focusReticle = null
        }
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(LumiColors.Obsidian)
            .statusBarsPadding()
            .navigationBarsPadding(),
        horizontalAlignment = Alignment.CenterHorizontally
    ) {
        // Top Mechanical Camera HUD
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 14.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween
        ) {
            // Active Film Canister Badge
            Row(
                modifier = Modifier
                    .clip(RoundedCornerShape(8.dp))
                    .background(LumiColors.Charcoal)
                    .border(1.dp, LumiColors.Hairline, RoundedCornerShape(8.dp))
                    .clickable { showFilmSheet = true }
                    .padding(horizontal = 10.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp)
            ) {
                Box(
                    modifier = Modifier
                        .size(7.dp)
                        .clip(CircleShape)
                        .background(LumiColors.WarmAmber)
                )
                Text(
                    text = activePreset?.displayName ?: "Lumi 400",
                    color = LumiColors.PaperIvory,
                    fontSize = 12.sp,
                    fontWeight = FontWeight.SemiBold,
                    fontFamily = FontFamily.Monospace
                )
                Text(
                    text = activePreset?.isoLabel ?: "400",
                    color = LumiColors.WarmAmber,
                    fontSize = 11.sp,
                    fontFamily = FontFamily.Monospace
                )
            }

            // Live Camera2 Telemetry + Clickable ProRAW Burst Mode Badge
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(5.dp)
            ) {
                val isProRawOn = telemetry.isRawActive && settings.proRawBurstMode != ProRawBurstMode.SINGLE
                val modeBadgeText = when {
                    !telemetry.isRawActive -> "STD"
                    settings.proRawBurstMode == ProRawBurstMode.SINGLE -> "RAW 1帧"
                    settings.proRawBurstMode == ProRawBurstMode.MAX_12 -> "ProRAW 12"
                    else -> "ProRAW ${telemetry.estimatedBurstFrames}"
                }
                Box(
                    modifier = Modifier
                        .clip(RoundedCornerShape(5.dp))
                        .background(
                            if (isProRawOn) LumiColors.WarmAmber.copy(alpha = 0.22f)
                            else if (telemetry.isRawActive) LumiColors.Anodized
                            else LumiColors.Charcoal
                        )
                        .border(
                            1.dp,
                            if (isProRawOn) LumiColors.WarmAmber.copy(alpha = 0.65f) else LumiColors.Hairline,
                            RoundedCornerShape(5.dp)
                        )
                        .clickable(enabled = telemetry.isRawActive) {
                            view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                            onCycleBurstMode()
                        }
                        .padding(horizontal = 6.dp, vertical = 2.dp)
                ) {
                    Text(
                        text = modeBadgeText,
                        color = if (isProRawOn) LumiColors.WarmAmber else LumiColors.MutedSand,
                        fontSize = 9.sp,
                        fontFamily = FontFamily.Monospace,
                        fontWeight = FontWeight.Bold,
                        maxLines = 1,
                        softWrap = false
                    )
                }
                Text(
                    text = "${telemetry.shutterLabel} · ${telemetry.isoLabel}",
                    color = LumiColors.MutedSand,
                    fontSize = 10.sp,
                    fontFamily = FontFamily.Monospace,
                    maxLines = 1,
                    softWrap = false
                )
            }

            // Master Mode Companion + Negative Preview Toggle & Settings
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp)
            ) {
                Box(
                    modifier = Modifier
                        .clip(RoundedCornerShape(6.dp))
                        .background(LumiColors.WarmAmber.copy(alpha = 0.14f))
                        .border(1.dp, LumiColors.WarmAmber.copy(alpha = 0.55f), RoundedCornerShape(6.dp))
                        .clickable {
                            view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                            onLaunchNativeMasterCamera()
                        }
                        .padding(horizontal = 7.dp, vertical = 5.dp)
                ) {
                    Text(
                        text = "大师拍",
                        color = LumiColors.WarmAmber,
                        fontSize = 10.sp,
                        fontWeight = FontWeight.Medium,
                        maxLines = 1,
                        softWrap = false
                    )
                }

                Box(
                    modifier = Modifier
                        .clip(RoundedCornerShape(6.dp))
                        .background(
                            if (recipe.scanNegative) LumiColors.FilmBaseOrange.copy(alpha = 0.25f)
                            else LumiColors.Charcoal
                        )
                        .border(
                            1.dp,
                            if (recipe.scanNegative) LumiColors.FilmBaseOrange else LumiColors.Hairline,
                            RoundedCornerShape(6.dp)
                        )
                        .clickable {
                            view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                            onRecipeChange(recipe.copy(scanNegative = !recipe.scanNegative))
                        }
                        .padding(horizontal = 7.dp, vertical = 5.dp)
                ) {
                    Text(
                        text = if (recipe.scanNegative) "负片" else "正片",
                        color = if (recipe.scanNegative) LumiColors.FilmBaseOrange else LumiColors.MutedSand,
                        fontSize = 10.sp,
                        maxLines = 1,
                        softWrap = false
                    )
                }

                IconButton(
                    onClick = onOpenSettings,
                    modifier = Modifier.size(30.dp)
                ) {
                    Icon(
                        imageVector = Icons.Outlined.Tune,
                        contentDescription = "设置与诊断",
                        tint = LumiColors.MutedSand,
                        modifier = Modifier.size(18.dp)
                    )
                }
            }
        }

        // Precision 4:3 Optical Viewfinder with Real-Time spektrafilm-rs 3D LUT
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 8.dp)
                .aspectRatio(3f / 4f)
                .clip(RoundedCornerShape(14.dp))
                .background(Color.Black)
                .border(1.dp, LumiColors.Hairline, RoundedCornerShape(14.dp))
                .pointerInput(Unit) {
                    // Clean two-finger pinch-to-zoom without interfering with single-finger tap-to-focus
                    awaitEachGesture {
                        awaitFirstDown(requireUnconsumed = false)
                        do {
                            val event = awaitPointerEvent()
                            val pressedCount = event.changes.count { it.pressed }
                            if (pressedCount >= 2) {
                                val zoomDelta = event.calculateZoom()
                                if (abs(zoomDelta - 1f) > 0.004f) {
                                    val next = (latestDisplayZoom * zoomDelta)
                                        .coerceIn(latestMinZoom, 10.0f)
                                    onZoomChange(next)
                                    event.changes.forEach { it.consume() }
                                }
                            }
                        } while (event.changes.any { it.pressed })
                    }
                }
                .pointerInput(Unit) {
                    detectTapGestures { offset ->
                        focusReticle = offset
                        val nx = (offset.x / size.width.coerceAtLeast(1)).coerceIn(0f, 1f)
                        val ny = (offset.y / size.height.coerceAtLeast(1)).coerceIn(0f, 1f)
                        view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                        onFocusAt(nx, ny)
                    }
                }
        ) {
            AndroidView(
                factory = { ctx ->
                    FilmViewfinderGLView(ctx, onSurfaceTextureReady).apply {
                        setGrainAmount(recipe.grainStrength)
                        setDigitalZoom(digitalCropFactor)
                    }
                },
                update = { glView ->
                    glView.setPreviewBufferAspect(previewBufferSize.first, previewBufferSize.second)
                    glView.setGrainAmount(recipe.grainStrength)
                    glView.setDigitalZoom(digitalCropFactor)
                    if (lutBytes != null) {
                        glView.updateLut3d(lutBytes, lutSize)
                    }
                },
                modifier = Modifier.fillMaxSize()
            )

            // Subtle Rule-of-Thirds Grid
            if (settings.showGrid) {
                Canvas(modifier = Modifier.fillMaxSize()) {
                    val lineColor = Color.White.copy(alpha = 0.14f)
                    val sw = 0.7.dp.toPx()
                    drawLine(lineColor, Offset(size.width / 3f, 0f), Offset(size.width / 3f, size.height), sw)
                    drawLine(lineColor, Offset(size.width * 2f / 3f, 0f), Offset(size.width * 2f / 3f, size.height), sw)
                    drawLine(lineColor, Offset(0f, size.height / 3f), Offset(size.width, size.height / 3f), sw)
                    drawLine(lineColor, Offset(0f, size.height * 2f / 3f), Offset(size.width, size.height * 2f / 3f), sw)
                }
            }

            // Tap-to-focus Amber Optical Reticle
            focusReticle?.let { pt ->
                Canvas(modifier = Modifier.fillMaxSize()) {
                    val r = 28.dp.toPx()
                    val c = LumiColors.WarmAmber
                    val sw = 1.6.dp.toPx()
                    val corner = 10.dp.toPx()
                    // Four machined corner brackets
                    drawLine(c, Offset(pt.x - r, pt.y - r), Offset(pt.x - r + corner, pt.y - r), sw)
                    drawLine(c, Offset(pt.x - r, pt.y - r), Offset(pt.x - r, pt.y - r + corner), sw)
                    drawLine(c, Offset(pt.x + r, pt.y - r), Offset(pt.x + r - corner, pt.y - r), sw)
                    drawLine(c, Offset(pt.x + r, pt.y - r), Offset(pt.x + r, pt.y - r + corner), sw)
                    drawLine(c, Offset(pt.x - r, pt.y + r), Offset(pt.x - r + corner, pt.y + r), sw)
                    drawLine(c, Offset(pt.x - r, pt.y + r), Offset(pt.x - r, pt.y + r - corner), sw)
                    drawLine(c, Offset(pt.x + r, pt.y + r), Offset(pt.x + r - corner, pt.y + r), sw)
                    drawLine(c, Offset(pt.x + r, pt.y + r), Offset(pt.x + r, pt.y + r - corner), sw)
                }
            }

            // Authentic Warm Film-Base Shutter Curtain Flash
            androidx.compose.animation.AnimatedVisibility(
                visible = showShutterFlash,
                enter = fadeIn(tween(40)),
                exit = fadeOut(tween(180)),
                modifier = Modifier.fillMaxSize()
            ) {
                Box(
                    modifier = Modifier
                        .fillMaxSize()
                        .background(LumiColors.FilmBaseOrange.copy(alpha = 0.55f))
                )
            }

            // Burst Capture / Background Developing Status Pill
            if (burstProgress != null) {
                Row(
                    modifier = Modifier
                        .align(Alignment.TopCenter)
                        .padding(top = 10.dp)
                        .clip(RoundedCornerShape(20.dp))
                        .background(LumiColors.Obsidian.copy(alpha = 0.86f))
                        .border(1.dp, LumiColors.WarmAmber, RoundedCornerShape(20.dp))
                        .padding(horizontal = 12.dp, vertical = 5.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp)
                ) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(12.dp),
                        color = LumiColors.WarmAmber,
                        strokeWidth = 1.8.dp
                    )
                    Text(
                        text = "ProRAW 连拍 ${burstProgress.first}/${burstProgress.second} · 请稳持",
                        color = LumiColors.WarmAmber,
                        fontSize = 11.sp,
                        fontWeight = FontWeight.SemiBold
                    )
                }
            } else if (isDevelopingCount > 0) {
                Row(
                    modifier = Modifier
                        .align(Alignment.TopCenter)
                        .padding(top = 10.dp)
                        .clip(RoundedCornerShape(20.dp))
                        .background(LumiColors.Obsidian.copy(alpha = 0.78f))
                        .border(1.dp, LumiColors.WarmAmber.copy(alpha = 0.45f), RoundedCornerShape(20.dp))
                        .padding(horizontal = 10.dp, vertical = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp)
                ) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(11.dp),
                        color = LumiColors.WarmAmber,
                        strokeWidth = 1.6.dp
                    )
                    Text(
                        text = "ProRAW 融合显影中 ($isDevelopingCount)",
                        color = LumiColors.PaperIvory,
                        fontSize = 11.sp
                    )
                }
            }

            // Floating Live Zoom Badge while pinching or zoomed digitally
            if (showZoomHud && digitalCropFactor > 1.03f) {
                Text(
                    text = "${"%.1f".format(displayZoom)}x · 中心裁切",
                    color = LumiColors.WarmAmber,
                    fontSize = 11.sp,
                    fontFamily = FontFamily.Monospace,
                    fontWeight = FontWeight.SemiBold,
                    modifier = Modifier
                        .align(Alignment.TopStart)
                        .padding(start = 10.dp, top = 10.dp)
                        .clip(RoundedCornerShape(14.dp))
                        .background(LumiColors.Obsidian.copy(alpha = 0.72f))
                        .border(1.dp, LumiColors.WarmAmber.copy(alpha = 0.4f), RoundedCornerShape(14.dp))
                        .padding(horizontal = 8.dp, vertical = 3.dp)
                )
            }

            // Bottom-left Quick White Balance Lock Pill (AWB / 5500K / 6500K / 3200K)
            val wbColor = when (wbPreset) {
                WbPreset.AUTO -> LumiColors.PaperIvory
                WbPreset.DAYLIGHT -> LumiColors.WarmAmber
                WbPreset.CLOUDY -> Color(0xFFF2B63D)
                WbPreset.TUNGSTEN -> Color(0xFF7CB7E8)
            }
            Box(
                modifier = Modifier
                    .align(Alignment.BottomStart)
                    .padding(start = 10.dp, bottom = 10.dp)
                    .clip(RoundedCornerShape(16.dp))
                    .background(LumiColors.Obsidian.copy(alpha = 0.74f))
                    .border(
                        1.dp,
                        if (wbPreset == WbPreset.AUTO) Color.White.copy(alpha = 0.16f) else wbColor.copy(alpha = 0.65f),
                        RoundedCornerShape(16.dp)
                    )
                    .clickable {
                        view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                        onRecipeChange(recipe.copy(wbMode = wbPreset.next().code))
                    }
                    .padding(horizontal = 8.dp, vertical = 5.dp)
            ) {
                Text(
                    text = if (wbPreset == WbPreset.AUTO) "AWB" else "${wbPreset.shortLabel} ${wbPreset.fullLabel}",
                    color = wbColor,
                    fontSize = 10.sp,
                    fontFamily = FontFamily.Monospace,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 1,
                    softWrap = false
                )
            }

            // Optical + Digital Zoom Quick Switcher (0.6x / 1x / 2x / 3x / 6x + pinch live value)
            Row(
                modifier = Modifier
                    .align(Alignment.BottomEnd)
                    .padding(end = 10.dp, bottom = 10.dp)
                    .clip(RoundedCornerShape(20.dp))
                    .background(LumiColors.Obsidian.copy(alpha = 0.74f))
                    .border(1.dp, Color.White.copy(alpha = 0.12f), RoundedCornerShape(20.dp))
                    .padding(horizontal = 4.dp, vertical = 3.dp),
                horizontalArrangement = Arrangement.spacedBy(2.dp),
                verticalAlignment = Alignment.CenterVertically
            ) {
                val activeBucket = zoomPresets.minByOrNull { abs(it - displayZoom) } ?: 1.0f
                zoomPresets.forEach { presetZ ->
                    val isNearest = abs(presetZ - activeBucket) < 0.01f
                    val isExact = abs(displayZoom - presetZ) < 0.12f
                    val labelText = when {
                        isNearest && !isExact -> "${"%.1f".format(displayZoom)}x"
                        presetZ < 1f -> "0.6x"
                        else -> "${presetZ.toInt()}x"
                    }
                    val opticalMatch = lenses.any { abs(it.baseZoomRatio - presetZ) < 0.15f && it.supportsRaw }
                    Row(
                        modifier = Modifier
                            .clip(RoundedCornerShape(14.dp))
                            .background(if (isNearest) LumiColors.WarmAmber else Color.Transparent)
                            .clickable {
                                view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                                onZoomChange(presetZ)
                            }
                            .padding(horizontal = 8.dp, vertical = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(2.dp)
                    ) {
                        Text(
                            text = labelText,
                            color = if (isNearest) LumiColors.Obsidian else LumiColors.PaperIvory,
                            fontSize = 10.sp,
                            fontFamily = FontFamily.Monospace,
                            fontWeight = if (isNearest) FontWeight.Bold else FontWeight.Medium,
                            maxLines = 1,
                            softWrap = false
                        )
                        if (opticalMatch) {
                            Box(
                                modifier = Modifier
                                    .size(3.5.dp)
                                    .clip(CircleShape)
                                    .background(if (isNearest) LumiColors.Obsidian else LumiColors.WarmAmber)
                            )
                        }
                    }
                }
            }
        }

        Spacer(Modifier.height(10.dp))

        // Lumi 400 Tactile Single Mechanical Dial
        MechanicalSingleDial(
            recipe = recipe,
            modes = cameraDialModes,
            selectedMode = selectedDialMode,
            onSelectMode = { selectedDialMode = it },
            onValueChange = { mode, v ->
                onRecipeChange(recipe.withValue(mode, v))
            }
        )

        Spacer(Modifier.weight(1f))

        // Bottom Mechanical Shutter Deck
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 28.dp, vertical = 14.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween
        ) {
            // Left: Light Table Entry Thumbnail (with negative-to-print reveal!)
            LightTableThumbnailButton(
                photo = latestPhoto,
                showNegativeReveal = showNegativeReveal,
                isDeveloping = isDevelopingCount > 0,
                onClick = onOpenLightTable
            )

            // Center: Tactile Mechanical Shutter Release
            val shutterScale by animateFloatAsState(
                targetValue = if (isCapturing) 0.90f else 1f,
                animationSpec = tween(110),
                label = "shutterScale"
            )
            Box(
                modifier = Modifier
                    .size(74.dp)
                    .scale(shutterScale)
                    .clip(CircleShape)
                    .background(LumiColors.Anodized)
                    .border(2.5.dp, LumiColors.PaperIvory.copy(alpha = 0.85f), CircleShape)
                    .clickable(enabled = !isCapturing) {
                        view.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
                        onCapture()
                    },
                contentAlignment = Alignment.Center
            ) {
                Box(
                    modifier = Modifier
                        .size(56.dp)
                        .clip(CircleShape)
                        .background(if (isCapturing) LumiColors.WarmAmber else LumiColors.PaperIvory)
                        .border(2.dp, LumiColors.Obsidian, CircleShape),
                    contentAlignment = Alignment.Center
                ) {
                    Box(
                        modifier = Modifier
                            .size(10.dp)
                            .clip(CircleShape)
                            .background(LumiColors.WarmAmber.copy(alpha = if (isCapturing) 0.3f else 0.9f))
                    )
                }
            }

            // Right: Film Roll Drawer Button
            Column(
                modifier = Modifier
                    .size(54.dp)
                    .clip(RoundedCornerShape(12.dp))
                    .background(LumiColors.Charcoal)
                    .border(1.dp, LumiColors.Hairline, RoundedCornerShape(12.dp))
                    .clickable {
                        view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                        showFilmSheet = true
                    },
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.Center
            ) {
                Icon(
                    imageVector = Icons.Outlined.CameraRoll,
                    contentDescription = "更换胶卷",
                    tint = LumiColors.WarmAmber,
                    modifier = Modifier.size(22.dp)
                )
                Text(
                    text = "胶卷",
                    color = LumiColors.MutedSand,
                    fontSize = 10.sp
                )
            }
        }
    }

    if (showFilmSheet) {
        FilmRollBottomSheet(
            presets = presets,
            currentFilmStock = recipe.filmStock,
            currentPaperStock = recipe.paperStock,
            onSelect = onSelectPreset,
            onDismiss = { showFilmSheet = false }
        )
    }
}

@Composable
private fun LightTableThumbnailButton(
    photo: LightTablePhoto?,
    showNegativeReveal: Boolean,
    isDeveloping: Boolean,
    onClick: () -> Unit
) {
    val thumbPath = remember(photo, showNegativeReveal) {
        if (photo == null) null
        else if (showNegativeReveal && File(photo.negThumbPath).exists()) photo.negThumbPath
        else if (File(photo.thumbPath).exists()) photo.thumbPath
        else if (File(photo.developedPath).exists()) photo.developedPath
        else null
    }
    val bmp = remember(thumbPath) {
        thumbPath?.let { runCatching { BitmapFactory.decodeFile(it) }.getOrNull() }
    }

    Box(
        modifier = Modifier
            .size(54.dp)
            .clip(RoundedCornerShape(10.dp))
            .background(LumiColors.Charcoal)
            .border(
                width = if (showNegativeReveal) 1.5.dp else 1.dp,
                color = if (showNegativeReveal) LumiColors.FilmBaseOrange else LumiColors.Hairline,
                shape = RoundedCornerShape(10.dp)
            )
            .clickable(onClick = onClick),
        contentAlignment = Alignment.Center
    ) {
        if (bmp != null) {
            Image(
                bitmap = bmp.asImageBitmap(),
                contentDescription = "观片台",
                contentScale = ContentScale.Crop,
                modifier = Modifier.fillMaxSize()
            )
        } else {
            Column(horizontalAlignment = Alignment.CenterHorizontally) {
                Icon(
                    imageVector = Icons.Outlined.PhotoLibrary,
                    contentDescription = "观片台",
                    tint = LumiColors.MutedSand,
                    modifier = Modifier.size(20.dp)
                )
                Text("观片台", color = LumiColors.SubText, fontSize = 9.sp)
            }
        }

        if (isDeveloping) {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .background(LumiColors.Obsidian.copy(alpha = 0.45f)),
                contentAlignment = Alignment.Center
            ) {
                CircularProgressIndicator(
                    modifier = Modifier.size(20.dp),
                    color = LumiColors.WarmAmber,
                    strokeWidth = 2.dp
                )
            }
        }
    }
}
