package com.lumi400.camera.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.widget.Toast
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.lumi400.camera.engine.AppSettings
import com.lumi400.camera.engine.ProRawBurstMode
import com.lumi400.camera.ui.theme.LumiColors

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun DiagnosticsAndSettingsSheet(
    settings: AppSettings,
    backendInfo: String,
    diagnosticReport: String,
    onUpdateSettings: (AppSettings) -> Unit,
    onDismiss: () -> Unit
) {
    val context = LocalContext.current

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = LumiColors.Charcoal,
        contentColor = LumiColors.PaperIvory,
        dragHandle = { BottomSheetDefaults.DragHandle(color = LumiColors.KnurlLine) }
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 18.dp)
                .padding(bottom = 32.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            Text(
                text = "暗房设置与 Find X8 硬件自检",
                color = LumiColors.WarmAmber,
                fontSize = 13.sp,
                fontFamily = FontFamily.Monospace,
                fontWeight = FontWeight.SemiBold,
                letterSpacing = 1.sp
            )

            // Engine status pill
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(8.dp))
                    .background(LumiColors.Obsidian)
                    .border(1.dp, LumiColors.Hairline, RoundedCornerShape(8.dp))
                    .padding(12.dp)
            ) {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text("物理光谱引擎状态", color = LumiColors.MutedSand, fontSize = 11.sp)
                    Text(
                        text = backendInfo,
                        color = LumiColors.WarmAmber,
                        fontSize = 13.sp,
                        fontFamily = FontFamily.Monospace
                    )
                }
            }

            // ProRAW Multi-Frame Burst Mode Selector
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(
                    text = "内置相机 ProRAW 多帧频域融合",
                    color = LumiColors.PaperIvory,
                    fontSize = 14.sp,
                    fontWeight = FontWeight.Medium
                )
                Text(
                    text = "v0.6 SuperRes 旗舰光学：全分辨率光流 (<0.03px) + Wronski 多帧超分联合去马赛克（2x/6x 自动物理超分）+ 双档 -2.5EV 高光融合 + 镜头畸变矫正 + ProPhoto→Display P3 全链路广色域",
                    color = LumiColors.SubText,
                    fontSize = 11.sp,
                    lineHeight = 15.sp
                )
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(6.dp)
                ) {
                    ProRawBurstMode.entries.forEach { mode ->
                        val selected = settings.proRawBurstMode == mode
                        Column(
                            modifier = Modifier
                                .weight(1f)
                                .clip(RoundedCornerShape(8.dp))
                                .background(
                                    if (selected) LumiColors.WarmAmber.copy(alpha = 0.2f)
                                    else LumiColors.Obsidian
                                )
                                .border(
                                    1.dp,
                                    if (selected) LumiColors.WarmAmber else LumiColors.Hairline,
                                    RoundedCornerShape(8.dp)
                                )
                                .clickable {
                                    onUpdateSettings(settings.copy(proRawBurstMode = mode))
                                }
                                .padding(horizontal = 8.dp, vertical = 8.dp),
                            horizontalAlignment = Alignment.CenterHorizontally
                        ) {
                            Text(
                                text = mode.shortLabel,
                                color = if (selected) LumiColors.WarmAmber else LumiColors.PaperIvory,
                                fontSize = 12.sp,
                                fontWeight = FontWeight.SemiBold,
                                maxLines = 1,
                                softWrap = false
                            )
                            Text(
                                text = when (mode) {
                                    ProRawBurstMode.AUTO -> "智能5~12帧"
                                    ProRawBurstMode.MAX_12 -> "极限12帧"
                                    ProRawBurstMode.SINGLE -> "1帧极速"
                                },
                                color = LumiColors.MutedSand,
                                fontSize = 9.sp,
                                maxLines = 1,
                                softWrap = false
                            )
                        }
                    }
                }
            }

            SettingSwitchRow(
                title = "广色域 Display P3 输出（内嵌 ICC）",
                subtitle = "对标 iPhone Lumi 400：释放 Find X8 ProXDR 屏幕额外 25% 胶片色彩容积（日落/霓虹/人像更通透）",
                checked = settings.displayP3,
                onCheckedChange = { onUpdateSettings(settings.copy(displayP3 = it)) }
            )
            SettingSwitchRow(
                title = "中画幅 6×7 细腻画幅（55mm）",
                subtitle = "开启使用中画幅细微银盐颗粒与高解析力；关闭切回经典 135（35mm）粗犷颗粒质感",
                checked = settings.mediumFormat,
                onCheckedChange = { onUpdateSettings(settings.copy(mediumFormat = it)) }
            )
            SettingSwitchRow(
                title = "自动同步 OPPO 原生大师模式 DNG",
                subtitle = "用原生相机大师模式拍完 RAW / RAW MAX 后，切回本 App 自动按当前胶卷显影并存相册",
                checked = settings.autoSyncMasterDng,
                onCheckedChange = { onUpdateSettings(settings.copy(autoSyncMasterDng = it)) }
            )
            SettingSwitchRow(
                title = "内置相机 RAW 高光保护 (-0.3 EV)",
                subtitle = "极强逆光/大太阳时开启可防高光死白；日常室内建议关闭以保留明亮通透感",
                checked = settings.highlightProtectionEv,
                onCheckedChange = { onUpdateSettings(settings.copy(highlightProtectionEv = it)) }
            )
            SettingSwitchRow(
                title = "保留原始 DNG 负片",
                subtitle = "可在观片台随时切换胶卷、无损重新显影",
                checked = settings.keepRawDng,
                onCheckedChange = { onUpdateSettings(settings.copy(keepRawDng = it)) }
            )
            SettingSwitchRow(
                title = "显影完成自动保存到系统相册",
                subtitle = "自动存入 DCIM/Lumi400 相册目录",
                checked = settings.autoSaveToGallery,
                onCheckedChange = { onUpdateSettings(settings.copy(autoSaveToGallery = it)) }
            )
            SettingSwitchRow(
                title = "取景框九宫格辅助线",
                subtitle = "细线构图辅助网格",
                checked = settings.showGrid,
                onCheckedChange = { onUpdateSettings(settings.copy(showGrid = it)) }
            )
            SettingSwitchRow(
                title = "优先高像素 RAW（如 50MP）",
                subtitle = "开启后显影更慢、文件更大；日常建议关闭以使用 12.5MP 快速纯净 RAW",
                checked = settings.preferHighResRaw,
                onCheckedChange = { onUpdateSettings(settings.copy(preferHighResRaw = it)) }
            )

            HorizontalDivider(color = LumiColors.Hairline)

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically
            ) {
                Text(
                    text = "Camera2 镜头探测报告",
                    color = LumiColors.MutedSand,
                    fontSize = 12.sp,
                    fontFamily = FontFamily.Monospace
                )
                TextButton(onClick = {
                    val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                    val fullReport = "引擎: $backendInfo\n\n$diagnosticReport"
                    cm.setPrimaryClip(ClipData.newPlainText("Lumi400_Diagnostics", fullReport))
                    Toast.makeText(context, "已复制硬件诊断报告", Toast.LENGTH_SHORT).show()
                }) {
                    Text("复制诊断信息", color = LumiColors.WarmAmber, fontSize = 12.sp)
                }
            }

            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(8.dp))
                    .background(LumiColors.Obsidian)
                    .border(1.dp, LumiColors.Hairline, RoundedCornerShape(8.dp))
                    .padding(10.dp)
            ) {
                Text(
                    text = diagnosticReport,
                    color = LumiColors.MutedSand,
                    fontSize = 10.sp,
                    fontFamily = FontFamily.Monospace,
                    lineHeight = 14.sp
                )
            }
        }
    }
}

@Composable
private fun SettingSwitchRow(
    title: String,
    subtitle: String,
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically
    ) {
        Column(modifier = Modifier.weight(1f).padding(end = 12.dp)) {
            Text(title, color = LumiColors.PaperIvory, fontSize = 14.sp)
            Text(subtitle, color = LumiColors.SubText, fontSize = 11.sp, lineHeight = 15.sp)
        }
        Switch(
            checked = checked,
            onCheckedChange = onCheckedChange,
            colors = SwitchDefaults.colors(
                checkedThumbColor = LumiColors.Obsidian,
                checkedTrackColor = LumiColors.WarmAmber,
                uncheckedThumbColor = LumiColors.MutedSand,
                uncheckedTrackColor = LumiColors.Anodized
            )
        )
    }
}
