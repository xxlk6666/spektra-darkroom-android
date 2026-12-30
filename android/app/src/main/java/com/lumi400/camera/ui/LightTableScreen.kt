package com.lumi400.camera.ui

import android.graphics.BitmapFactory
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.itemsIndexed
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.outlined.AddPhotoAlternate
import androidx.compose.material.icons.outlined.CameraAlt
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.GridView
import androidx.compose.material.icons.outlined.Sync
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.lumi400.camera.engine.LightTablePhoto
import com.lumi400.camera.ui.theme.LumiColors
import java.io.File
import java.text.SimpleDateFormat
import java.util.*

@Composable
fun LightTableScreen(
    photos: List<LightTablePhoto>,
    isImporting: Boolean,
    isSyncingMasterDng: Boolean,
    onBack: () -> Unit,
    onOpenDarkroom: (LightTablePhoto) -> Unit,
    onImportDngClick: () -> Unit,
    onSyncMasterDngClick: () -> Unit,
    onLaunchNativeMasterCamera: () -> Unit,
    onExportContactSheet: (List<LightTablePhoto>) -> Unit
) {
    var showNegatives by remember { mutableStateOf(false) }
    var selectMode by remember { mutableStateOf(false) }
    var selectedIds by remember { mutableStateOf(setOf<String>()) }

    val dateFormatter = remember { SimpleDateFormat("yyyy年MM月dd日", Locale.CHINA) }
    val grouped = remember(photos) {
        photos.groupBy { dateFormatter.format(Date(it.timestampMs)) }
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(if (showNegatives) LumiColors.LightBoxGlow else LumiColors.Obsidian)
            .statusBarsPadding()
            .navigationBarsPadding()
    ) {
        // Top Light Table Bar
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 8.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                IconButton(onClick = onBack) {
                    Icon(
                        imageVector = Icons.AutoMirrored.Filled.ArrowBack,
                        contentDescription = "返回拍摄",
                        tint = LumiColors.PaperIvory
                    )
                }
                Column {
                    Text(
                        text = "观片台",
                        color = LumiColors.PaperIvory,
                        fontSize = 16.sp,
                        fontWeight = FontWeight.SemiBold,
                        maxLines = 1,
                        softWrap = false
                    )
                    Text(
                        text = "LIGHT TABLE · ${photos.size} 格",
                        color = LumiColors.WarmAmber,
                        fontSize = 10.sp,
                        fontFamily = FontFamily.Monospace,
                        maxLines = 1,
                        softWrap = false
                    )
                }
            }

            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(5.dp)
            ) {
                Box(
                    modifier = Modifier
                        .clip(RoundedCornerShape(7.dp))
                        .background(
                            if (showNegatives) LumiColors.FilmBaseOrange.copy(alpha = 0.28f)
                            else LumiColors.Charcoal
                        )
                        .border(
                            1.dp,
                            if (showNegatives) LumiColors.FilmBaseOrange else LumiColors.Hairline,
                            RoundedCornerShape(7.dp)
                        )
                        .clickable { showNegatives = !showNegatives }
                        .padding(horizontal = 8.dp, vertical = 6.dp)
                ) {
                    Text(
                        text = if (showNegatives) "成片" else "负片",
                        color = if (showNegatives) LumiColors.FilmBaseOrange else LumiColors.MutedSand,
                        fontSize = 11.sp,
                        maxLines = 1,
                        softWrap = false
                    )
                }

                if (photos.isNotEmpty()) {
                    Box(
                        modifier = Modifier
                            .clip(RoundedCornerShape(7.dp))
                            .background(if (selectMode) LumiColors.WarmAmber else LumiColors.Charcoal)
                            .border(1.dp, LumiColors.Hairline, RoundedCornerShape(7.dp))
                            .clickable {
                                if (selectMode && selectedIds.isNotEmpty()) {
                                    val chosen = photos.filter { it.id in selectedIds }
                                    onExportContactSheet(chosen)
                                    selectMode = false
                                    selectedIds = emptySet()
                                } else {
                                    selectMode = !selectMode
                                    selectedIds = emptySet()
                                }
                            }
                            .padding(horizontal = 8.dp, vertical = 6.dp)
                    ) {
                        Text(
                            text = if (selectMode) {
                                if (selectedIds.isEmpty()) "取消" else "导出(${selectedIds.size})"
                            } else "联系表",
                            color = if (selectMode) LumiColors.Obsidian else LumiColors.PaperIvory,
                            fontSize = 11.sp,
                            fontWeight = if (selectMode) FontWeight.Bold else FontWeight.Normal,
                            maxLines = 1,
                            softWrap = false
                        )
                    }
                }

                Box(
                    modifier = Modifier
                        .clip(RoundedCornerShape(7.dp))
                        .background(LumiColors.Charcoal)
                        .border(1.dp, LumiColors.Hairline, RoundedCornerShape(7.dp))
                        .clickable(enabled = !isImporting) { onImportDngClick() }
                        .padding(horizontal = 8.dp, vertical = 6.dp)
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(3.dp)
                    ) {
                        if (isImporting) {
                            CircularProgressIndicator(
                                modifier = Modifier.size(11.dp),
                                color = LumiColors.WarmAmber,
                                strokeWidth = 1.6.dp
                            )
                        } else {
                            Icon(
                                imageVector = Icons.Outlined.AddPhotoAlternate,
                                contentDescription = "手动导入",
                                tint = LumiColors.MutedSand,
                                modifier = Modifier.size(14.dp)
                            )
                        }
                        Text(
                            text = "导入",
                            color = LumiColors.PaperIvory,
                            fontSize = 11.sp,
                            maxLines = 1,
                            softWrap = false
                        )
                    }
                }
            }
        }

        // OPPO Master Mode Companion Strip (One-tap Shoot in Native Master Mode -> Auto-Develop)
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 10.dp, vertical = 4.dp)
                .clip(RoundedCornerShape(10.dp))
                .background(LumiColors.Charcoal)
                .border(1.dp, LumiColors.WarmAmber.copy(alpha = 0.35f), RoundedCornerShape(10.dp))
                .padding(horizontal = 12.dp, vertical = 9.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween
        ) {
            Column(modifier = Modifier.weight(1f).padding(end = 8.dp)) {
                Text(
                    text = "OPPO 大师模式伴侣",
                    color = LumiColors.WarmAmber,
                    fontSize = 12.sp,
                    fontWeight = FontWeight.SemiBold
                )
                Text(
                    text = "用原生大师模式拍 RAW/RAW MAX，切回即自动显影",
                    color = LumiColors.MutedSand,
                    fontSize = 10.sp,
                    lineHeight = 14.sp
                )
            }

            Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Box(
                    modifier = Modifier
                        .clip(RoundedCornerShape(7.dp))
                        .background(LumiColors.Anodized)
                        .border(1.dp, LumiColors.Hairline, RoundedCornerShape(7.dp))
                        .clickable { onLaunchNativeMasterCamera() }
                        .padding(horizontal = 8.dp, vertical = 6.dp)
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(3.dp)
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.CameraAlt,
                            contentDescription = "原生大师拍",
                            tint = LumiColors.PaperIvory,
                            modifier = Modifier.size(13.dp)
                        )
                        Text(
                            text = "大师拍",
                            color = LumiColors.PaperIvory,
                            fontSize = 11.sp,
                            maxLines = 1,
                            softWrap = false
                        )
                    }
                }

                Box(
                    modifier = Modifier
                        .clip(RoundedCornerShape(7.dp))
                        .background(LumiColors.WarmAmber)
                        .clickable(enabled = !isSyncingMasterDng) { onSyncMasterDngClick() }
                        .padding(horizontal = 9.dp, vertical = 6.dp)
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(3.dp)
                    ) {
                        if (isSyncingMasterDng) {
                            CircularProgressIndicator(
                                modifier = Modifier.size(11.dp),
                                color = LumiColors.Obsidian,
                                strokeWidth = 1.8.dp
                            )
                        } else {
                            Icon(
                                imageVector = Icons.Outlined.Sync,
                                contentDescription = "同步 DNG",
                                tint = LumiColors.Obsidian,
                                modifier = Modifier.size(13.dp)
                            )
                        }
                        Text(
                            text = if (isSyncingMasterDng) "显影中" else "同步DNG",
                            color = LumiColors.Obsidian,
                            fontSize = 11.sp,
                            fontWeight = FontWeight.Bold,
                            maxLines = 1,
                            softWrap = false
                        )
                    }
                }
            }
        }

        if (photos.isEmpty()) {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(32.dp),
                contentAlignment = Alignment.Center
            ) {
                Column(
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(10.dp)
                ) {
                    Icon(
                        imageVector = Icons.Outlined.GridView,
                        contentDescription = null,
                        tint = LumiColors.SubText,
                        modifier = Modifier.size(44.dp)
                    )
                    Text(
                        text = "观片台还没有底片",
                        color = LumiColors.PaperIvory,
                        fontSize = 16.sp,
                        fontWeight = FontWeight.Medium
                    )
                    Text(
                        text = "点上方「大师拍」用 Find X8 原生大师模式拍 RAW/RAW MAX\n切回后点「同步DNG」自动转正并显影，也可在系统相册点分享到 Lumi 400",
                        color = LumiColors.MutedSand,
                        fontSize = 12.sp,
                        textAlign = TextAlign.Center,
                        lineHeight = 18.sp
                    )
                }
            }
        } else {
            LazyVerticalGrid(
                columns = GridCells.Fixed(3),
                contentPadding = PaddingValues(horizontal = 10.dp, vertical = 8.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
                modifier = Modifier.fillMaxSize()
            ) {
                grouped.forEach { (dateHeader, dayPhotos) ->
                    item(span = { GridItemSpan(3) }) {
                        Text(
                            text = "$dateHeader  ·  ${dayPhotos.size} FRAMES",
                            color = LumiColors.MutedSand,
                            fontSize = 11.sp,
                            fontFamily = FontFamily.Monospace,
                            modifier = Modifier.padding(top = 8.dp, bottom = 2.dp, start = 2.dp)
                        )
                    }
                    itemsIndexed(dayPhotos, key = { _, p -> p.id }) { idx, photo ->
                        val isSelected = photo.id in selectedIds
                        LightTableFrameCard(
                            photo = photo,
                            frameNumber = "%02dA".format(dayPhotos.size - idx),
                            showNegative = showNegatives,
                            selectMode = selectMode,
                            isSelected = isSelected,
                            onClick = {
                                if (selectMode) {
                                    selectedIds = if (isSelected) selectedIds - photo.id else selectedIds + photo.id
                                } else {
                                    onOpenDarkroom(photo)
                                }
                            }
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun LightTableFrameCard(
    photo: LightTablePhoto,
    frameNumber: String,
    showNegative: Boolean,
    selectMode: Boolean,
    isSelected: Boolean,
    onClick: () -> Unit
) {
    val imgPath = remember(photo, showNegative) {
        if (showNegative && File(photo.negThumbPath).exists()) photo.negThumbPath
        else if (File(photo.thumbPath).exists()) photo.thumbPath
        else photo.developedPath
    }
    val bmp = remember(imgPath, photo.recipe) {
        runCatching { BitmapFactory.decodeFile(imgPath) }.getOrNull()
    }

    Column(
        modifier = Modifier
            .clip(RoundedCornerShape(6.dp))
            .background(LumiColors.Charcoal)
            .border(
                width = if (isSelected) 2.dp else 1.dp,
                color = if (isSelected) LumiColors.WarmAmber else LumiColors.Hairline,
                shape = RoundedCornerShape(6.dp)
            )
            .clickable(onClick = onClick)
            .padding(4.dp)
    ) {
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .aspectRatio(3f / 4f)
                .clip(RoundedCornerShape(4.dp))
                .background(Color.Black),
            contentAlignment = Alignment.Center
        ) {
            if (bmp != null) {
                Image(
                    bitmap = bmp.asImageBitmap(),
                    contentDescription = frameNumber,
                    contentScale = ContentScale.Crop,
                    modifier = Modifier.fillMaxSize()
                )
            } else if (photo.isDeveloping) {
                CircularProgressIndicator(
                    modifier = Modifier.size(20.dp),
                    color = LumiColors.WarmAmber,
                    strokeWidth = 2.dp
                )
            }

            if (photo.sourceType.contains("RAW") || photo.sourceType.contains("DNG")) {
                val badge = when (photo.sourceType) {
                    "PRORAW_BURST" -> "ProRAW"
                    "MASTER_DNG" -> "大师DNG"
                    else -> "DNG"
                }
                Text(
                    text = badge,
                    color = LumiColors.WarmAmber,
                    fontSize = 8.sp,
                    fontFamily = FontFamily.Monospace,
                    fontWeight = FontWeight.Bold,
                    modifier = Modifier
                        .align(Alignment.TopStart)
                        .padding(4.dp)
                        .clip(RoundedCornerShape(3.dp))
                        .background(LumiColors.Obsidian.copy(alpha = 0.72f))
                        .padding(horizontal = 4.dp, vertical = 1.dp)
                )
            }

            if (selectMode) {
                Box(
                    modifier = Modifier
                        .align(Alignment.TopEnd)
                        .padding(4.dp)
                        .size(20.dp)
                        .clip(CircleShape)
                        .background(
                            if (isSelected) LumiColors.WarmAmber else LumiColors.Obsidian.copy(alpha = 0.65f)
                        ),
                    contentAlignment = Alignment.Center
                ) {
                    if (isSelected) {
                        Icon(
                            imageVector = Icons.Outlined.CheckCircle,
                            contentDescription = null,
                            tint = LumiColors.Obsidian,
                            modifier = Modifier.size(16.dp)
                        )
                    }
                }
            }
        }

        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(top = 4.dp, start = 2.dp, end = 2.dp),
            horizontalArrangement = Arrangement.SpaceBetween
        ) {
            Text(
                text = frameNumber,
                color = LumiColors.WarmAmber,
                fontSize = 9.sp,
                fontFamily = FontFamily.Monospace
            )
            Text(
                text = photo.lensLabel,
                color = LumiColors.SubText,
                fontSize = 9.sp,
                fontFamily = FontFamily.Monospace
            )
        }
    }
}
