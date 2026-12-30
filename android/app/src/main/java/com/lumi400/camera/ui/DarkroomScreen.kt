package com.lumi400.camera.ui

import android.graphics.Bitmap
import android.view.HapticFeedbackConstants
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.outlined.DeleteOutline
import androidx.compose.material.icons.outlined.SaveAlt
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.lumi400.camera.engine.*
import com.lumi400.camera.ui.components.MechanicalSingleDial
import com.lumi400.camera.ui.components.withValue
import com.lumi400.camera.ui.theme.LumiColors
import kotlinx.coroutines.delay

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun DarkroomScreen(
    photo: LightTablePhoto,
    presets: List<FilmPreset>,
    onBack: () -> Unit,
    onDelete: (LightTablePhoto) -> Unit,
    onSaveAndExport: (LightTablePhoto, LumiRecipe, String) -> Unit
) {
    val view = LocalView.current
    var recipe by remember(photo.id) { mutableStateOf(photo.recipe) }
    var selectedMode by remember { mutableStateOf(DialMode.EXPOSURE) }
    var previewBmp by remember { mutableStateOf<Bitmap?>(null) }
    var isRendering by remember { mutableStateOf(true) }
    var showExportSheet by remember { mutableStateOf(false) }
    var peekNegative by remember { mutableStateOf(false) }

    val darkroomModes = remember {
        listOf(
            DialMode.EXPOSURE,
            DialMode.WHITE_BALANCE,
            DialMode.TINT,
            DialMode.HIGHLIGHTS,
            DialMode.SKIN_TONE,
            DialMode.HALATION,
            DialMode.GRAIN
        )
    }

    // Re-develop interactive preview from cached linear DNG whenever recipe changes (debounced 90ms)
    LaunchedEffect(photo.id, recipe, peekNegative) {
        isRendering = true
        delay(90)
        val effRecipe = if (peekNegative) recipe.copy(scanNegative = true) else recipe
        val bmp = LumiEngine.developFilePreview(
            inputPath = photo.rawPath,
            metaPath = photo.metaPath,
            recipe = effRecipe,
            maxDim = 1440
        )
        if (bmp != null) {
            previewBmp = bmp
        }
        isRendering = false
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(LumiColors.Obsidian)
            .statusBarsPadding()
            .navigationBarsPadding()
    ) {
        // Top Darkroom Enlarger Bar
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 8.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                modifier = Modifier.weight(1f)
            ) {
                IconButton(onClick = onBack) {
                    Icon(
                        imageVector = Icons.AutoMirrored.Filled.ArrowBack,
                        contentDescription = "返回观片台",
                        tint = LumiColors.PaperIvory
                    )
                }
                Column {
                    Text(
                        text = "暗房 · DARKROOM",
                        color = LumiColors.PaperIvory,
                        fontSize = 14.sp,
                        fontWeight = FontWeight.SemiBold,
                        fontFamily = FontFamily.Monospace,
                        maxLines = 1,
                        softWrap = false
                    )
                    Text(
                        text = when {
                            photo.sourceType == "PRORAW_BURST" -> "SuperRes 多帧超分高动态底片 · ${photo.lensLabel}"
                            photo.sourceType == "MASTER_DNG" -> "OPPO 大师 DNG · ${photo.lensLabel}"
                            photo.sourceType.contains("DNG") || photo.sourceType.contains("RAW") ->
                                "无损 DNG 底片 · ${photo.lensLabel}"
                            else -> "照片底片 · ${photo.lensLabel}"
                        },
                        color = LumiColors.WarmAmber,
                        fontSize = 10.sp,
                        maxLines = 1,
                        softWrap = false
                    )
                }
            }

            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(2.dp)
            ) {
                IconButton(onClick = { onDelete(photo) }) {
                    Icon(
                        imageVector = Icons.Outlined.DeleteOutline,
                        contentDescription = "删除",
                        tint = LumiColors.SubText
                    )
                }
                Button(
                    onClick = { showExportSheet = true },
                    colors = ButtonDefaults.buttonColors(
                        containerColor = LumiColors.WarmAmber,
                        contentColor = LumiColors.Obsidian
                    ),
                    contentPadding = PaddingValues(horizontal = 12.dp, vertical = 6.dp),
                    shape = RoundedCornerShape(8.dp)
                ) {
                    Icon(
                        imageVector = Icons.Outlined.SaveAlt,
                        contentDescription = null,
                        modifier = Modifier.size(15.dp)
                    )
                    Spacer(Modifier.width(4.dp))
                    Text(
                        text = "导出",
                        fontSize = 12.sp,
                        fontWeight = FontWeight.Bold,
                        maxLines = 1,
                        softWrap = false
                    )
                }
            }
        }

        // Photo Enlarger Preview Canvas (press & hold to peek orange negative!)
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .weight(1f)
                .padding(horizontal = 12.dp, vertical = 4.dp)
                .clip(RoundedCornerShape(10.dp))
                .background(LumiColors.Charcoal)
                .border(1.dp, LumiColors.Hairline, RoundedCornerShape(10.dp))
                .pointerInput(Unit) {
                    detectTapGestures(
                        onPress = {
                            peekNegative = true
                            tryAwaitRelease()
                            peekNegative = false
                        }
                    )
                },
            contentAlignment = Alignment.Center
        ) {
            previewBmp?.let { bmp ->
                Image(
                    bitmap = bmp.asImageBitmap(),
                    contentDescription = "暗房预览",
                    contentScale = ContentScale.Fit,
                    modifier = Modifier.fillMaxSize()
                )
            }

            if (isRendering) {
                Box(
                    modifier = Modifier
                        .align(Alignment.TopEnd)
                        .padding(10.dp)
                        .clip(RoundedCornerShape(14.dp))
                        .background(LumiColors.Obsidian.copy(alpha = 0.78f))
                        .padding(horizontal = 10.dp, vertical = 4.dp)
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp)
                    ) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(11.dp),
                            color = LumiColors.WarmAmber,
                            strokeWidth = 1.6.dp
                        )
                        Text("显影演算中", color = LumiColors.WarmAmber, fontSize = 10.sp)
                    }
                }
            }

            Text(
                text = if (peekNegative) "负片原底 · NEGATIVE" else "长按画面查看橙色负片",
                color = if (peekNegative) LumiColors.FilmBaseOrange else LumiColors.MutedSand.copy(alpha = 0.75f),
                fontSize = 10.sp,
                fontFamily = FontFamily.Monospace,
                modifier = Modifier
                    .align(Alignment.BottomCenter)
                    .padding(bottom = 8.dp)
                    .clip(RoundedCornerShape(12.dp))
                    .background(LumiColors.Obsidian.copy(alpha = 0.7f))
                    .padding(horizontal = 10.dp, vertical = 3.dp)
            )
        }

        // Quick Film Stock Switcher + Auto Exposure Toggle
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .horizontalScroll(rememberScrollState())
                .padding(horizontal = 12.dp, vertical = 8.dp),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalAlignment = Alignment.CenterVertically
        ) {
            // White Balance Mode Lock Pill (AWB / 5500K / 6500K / 3200K)
            val wbPreset = WbPreset.fromCode(recipe.wbMode)
            val wbTintColor = when (wbPreset) {
                WbPreset.AUTO -> LumiColors.MutedSand
                WbPreset.DAYLIGHT -> LumiColors.WarmAmber
                WbPreset.CLOUDY -> Color(0xFFF2B63D)
                WbPreset.TUNGSTEN -> Color(0xFF7CB7E8)
            }
            Box(
                modifier = Modifier
                    .clip(RoundedCornerShape(8.dp))
                    .background(
                        if (wbPreset != WbPreset.AUTO) wbTintColor.copy(alpha = 0.18f)
                        else LumiColors.Charcoal
                    )
                    .border(
                        1.dp,
                        if (wbPreset != WbPreset.AUTO) wbTintColor else LumiColors.Hairline,
                        RoundedCornerShape(8.dp)
                    )
                    .clickable {
                        view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                        recipe = recipe.copy(wbMode = wbPreset.next().code)
                    }
                    .padding(horizontal = 10.dp, vertical = 6.dp)
            ) {
                Text(
                    text = if (wbPreset == WbPreset.AUTO) "白平衡: 自动" else "${wbPreset.shortLabel} ${wbPreset.fullLabel}",
                    color = wbTintColor,
                    fontSize = 11.sp,
                    maxLines = 1,
                    softWrap = false
                )
            }

            // Auto-exposure toggle (handy for imported DNGs)
            Box(
                modifier = Modifier
                    .clip(RoundedCornerShape(8.dp))
                    .background(
                        if (recipe.autoExposure) LumiColors.WarmAmber.copy(alpha = 0.22f)
                        else LumiColors.Charcoal
                    )
                    .border(
                        1.dp,
                        if (recipe.autoExposure) LumiColors.WarmAmber else LumiColors.Hairline,
                        RoundedCornerShape(8.dp)
                    )
                    .clickable {
                        view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                        recipe = recipe.copy(autoExposure = !recipe.autoExposure)
                    }
                    .padding(horizontal = 10.dp, vertical = 6.dp)
            ) {
                Text(
                    text = if (recipe.autoExposure) "自动测光: 开" else "自动测光: 关",
                    color = if (recipe.autoExposure) LumiColors.WarmAmber else LumiColors.MutedSand,
                    fontSize = 11.sp
                )
            }

            presets.forEach { preset ->
                val active =
                    preset.filmStock == recipe.filmStock && preset.paperStock == recipe.paperStock
                Box(
                    modifier = Modifier
                        .clip(RoundedCornerShape(8.dp))
                        .background(if (active) LumiColors.WarmAmber else LumiColors.Charcoal)
                        .border(1.dp, LumiColors.Hairline, RoundedCornerShape(8.dp))
                        .clickable {
                            view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                            recipe = recipe.copy(
                                filmStock = preset.filmStock,
                                paperStock = preset.paperStock,
                                halationStrength = preset.defaultHalation,
                                grainStrength = preset.defaultGrain
                            )
                        }
                        .padding(horizontal = 10.dp, vertical = 6.dp)
                ) {
                    Text(
                        text = preset.displayName,
                        color = if (active) LumiColors.Obsidian else LumiColors.PaperIvory,
                        fontSize = 11.sp,
                        fontWeight = if (active) FontWeight.Bold else FontWeight.Normal,
                        fontFamily = FontFamily.Monospace
                    )
                }
            }
        }

        // Tactile Mechanical Single Dial (All 7 Darkroom Parameters)
        MechanicalSingleDial(
            recipe = recipe,
            modes = darkroomModes,
            selectedMode = selectedMode,
            onSelectMode = { selectedMode = it },
            onValueChange = { mode, v ->
                recipe = recipe.withValue(mode, v)
            },
            modifier = Modifier.padding(bottom = 14.dp)
        )
    }

    if (showExportSheet) {
        ModalBottomSheet(
            onDismissRequest = { showExportSheet = false },
            containerColor = LumiColors.Charcoal,
            contentColor = LumiColors.PaperIvory
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 18.dp)
                    .padding(bottom = 30.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp)
            ) {
                Text(
                    text = "暗房全分辨率印相导出",
                    color = LumiColors.WarmAmber,
                    fontSize = 13.sp,
                    fontFamily = FontFamily.Monospace
                )
                ExportOptionCard(
                    title = "保存高清成片到相册（JPEG 98% · Display P3）",
                    subtitle = "4:4:4 全色度 + 内嵌 Display P3 ICC 配置，同步写入 DCIM/Lumi400 相册",
                    onClick = {
                        showExportSheet = false
                        onSaveAndExport(photo, recipe, "jpeg")
                    }
                )
                ExportOptionCard(
                    title = "导出无损母版（16-bit TIFF）",
                    subtitle = "最高色彩精度，适合电脑进一步精修或冲印",
                    onClick = {
                        showExportSheet = false
                        onSaveAndExport(photo, recipe, "tiff16")
                    }
                )
                ExportOptionCard(
                    title = "导出无压缩 PNG",
                    subtitle = "无有损压缩痕迹，保留细微银盐颗粒",
                    onClick = {
                        showExportSheet = false
                        onSaveAndExport(photo, recipe, "png")
                    }
                )
            }
        }
    }
}

@Composable
private fun ExportOptionCard(title: String, subtitle: String, onClick: () -> Unit) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(10.dp))
            .background(LumiColors.Obsidian)
            .border(1.dp, LumiColors.Hairline, RoundedCornerShape(10.dp))
            .clickable(onClick = onClick)
            .padding(14.dp)
    ) {
        Text(title, color = LumiColors.PaperIvory, fontSize = 14.sp, fontWeight = FontWeight.Medium)
        Text(subtitle, color = LumiColors.MutedSand, fontSize = 11.sp, modifier = Modifier.padding(top = 2.dp))
    }
}
