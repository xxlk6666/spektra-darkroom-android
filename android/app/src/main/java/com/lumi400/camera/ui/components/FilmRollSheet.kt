package com.lumi400.camera.ui.components

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.lumi400.camera.engine.FilmPreset
import com.lumi400.camera.ui.theme.LumiColors

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun FilmRollBottomSheet(
    presets: List<FilmPreset>,
    currentFilmStock: String,
    currentPaperStock: String,
    onSelect: (FilmPreset) -> Unit,
    onDismiss: () -> Unit
) {
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = LumiColors.Charcoal,
        contentColor = LumiColors.PaperIvory,
        dragHandle = { BottomSheetDefaults.DragHandle(color = LumiColors.KnurlLine) }
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 18.dp)
                .padding(bottom = 28.dp)
        ) {
            Text(
                text = "更换胶卷 · FILM STOCK",
                color = LumiColors.WarmAmber,
                fontSize = 12.sp,
                fontFamily = FontFamily.Monospace,
                letterSpacing = 1.5.sp
            )
            Text(
                text = "基于真实胶片与相纸实测物理光谱数据",
                color = LumiColors.SubText,
                fontSize = 12.sp,
                modifier = Modifier.padding(top = 2.dp, bottom = 14.dp)
            )

            LazyColumn(
                verticalArrangement = Arrangement.spacedBy(8.dp),
                modifier = Modifier.heightIn(max = 460.dp)
            ) {
                items(presets, key = { it.id }) { preset ->
                    val selected =
                        preset.filmStock == currentFilmStock && preset.paperStock == currentPaperStock
                    val accent = runCatching {
                        Color(android.graphics.Color.parseColor(preset.accentHex))
                    }.getOrElse { LumiColors.WarmAmber }

                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clip(RoundedCornerShape(10.dp))
                            .background(
                                if (selected) LumiColors.Anodized else LumiColors.Obsidian.copy(alpha = 0.7f)
                            )
                            .border(
                                width = if (selected) 1.5.dp else 1.dp,
                                color = if (selected) accent else LumiColors.Hairline,
                                shape = RoundedCornerShape(10.dp)
                            )
                            .clickable {
                                onSelect(preset)
                                onDismiss()
                            }
                            .padding(horizontal = 12.dp, vertical = 11.dp),
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        // Mini film canister badge
                        Box(
                            modifier = Modifier
                                .width(44.dp)
                                .height(36.dp)
                                .clip(RoundedCornerShape(6.dp))
                                .background(accent.copy(alpha = 0.18f))
                                .border(1.dp, accent.copy(alpha = 0.7f), RoundedCornerShape(6.dp)),
                            contentAlignment = Alignment.Center
                        ) {
                            Text(
                                text = preset.isoLabel,
                                color = accent,
                                fontSize = 11.sp,
                                fontFamily = FontFamily.Monospace,
                                fontWeight = FontWeight.Bold
                            )
                        }

                        Spacer(Modifier.width(12.dp))

                        Column(modifier = Modifier.weight(1f)) {
                            Text(
                                text = preset.displayName,
                                color = LumiColors.PaperIvory,
                                fontSize = 15.sp,
                                fontWeight = FontWeight.SemiBold
                            )
                            Text(
                                text = preset.subtitle,
                                color = LumiColors.MutedSand,
                                fontSize = 12.sp
                            )
                        }

                        if (selected) {
                            Text(
                                text = "已装卷",
                                color = accent,
                                fontSize = 11.sp,
                                fontFamily = FontFamily.Monospace,
                                fontWeight = FontWeight.SemiBold
                            )
                        }
                    }
                }
            }
        }
    }
}
