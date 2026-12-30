package com.lumi400.camera.ui.components

import android.view.HapticFeedbackConstants
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.lumi400.camera.engine.DialMode
import com.lumi400.camera.engine.LumiRecipe
import com.lumi400.camera.ui.theme.LumiColors
import kotlin.math.abs
import kotlin.math.roundToInt

fun LumiRecipe.valueFor(mode: DialMode): Float = when (mode) {
    DialMode.EXPOSURE -> exposureEv
    DialMode.WHITE_BALANCE -> wbTemp
    DialMode.TINT -> wbTint
    DialMode.HIGHLIGHTS -> highlights
    DialMode.SKIN_TONE -> skinTone
    DialMode.HALATION -> halationStrength
    DialMode.GRAIN -> grainStrength
}

fun LumiRecipe.withValue(mode: DialMode, v: Float): LumiRecipe {
    val clamped = v.coerceIn(mode.minVal, mode.maxVal)
    return when (mode) {
        DialMode.EXPOSURE -> copy(exposureEv = clamped)
        DialMode.WHITE_BALANCE -> copy(wbTemp = clamped)
        DialMode.TINT -> copy(wbTint = clamped)
        DialMode.HIGHLIGHTS -> copy(highlights = clamped)
        DialMode.SKIN_TONE -> copy(skinTone = clamped)
        DialMode.HALATION -> copy(halationStrength = clamped)
        DialMode.GRAIN -> copy(grainStrength = clamped)
    }
}

fun DialMode.defaultValue(): Float = when (this) {
    DialMode.HALATION -> 0.75f
    DialMode.GRAIN -> 0.65f
    else -> 0.0f
}

fun formatDialValue(mode: DialMode, value: Float): String = when (mode) {
    DialMode.EXPOSURE -> if (value >= 0f) "+%.1f EV".format(value) else "%.1f EV".format(value)
    DialMode.WHITE_BALANCE -> {
        val pct = (value * 100f).roundToInt()
        when {
            pct > 0 -> "暖 +$pct"
            pct < 0 -> "冷 $pct"
            else -> "标准 0"
        }
    }
    DialMode.TINT -> {
        val pct = (value * 100f).roundToInt()
        when {
            pct > 0 -> "洋红 +$pct"
            pct < 0 -> "青绿 $pct"
            else -> "中性 0"
        }
    }
    DialMode.HIGHLIGHTS -> {
        val pct = (value * 100f).roundToInt()
        if (pct >= 0) "+$pct" else "$pct"
    }
    DialMode.SKIN_TONE -> {
        val pct = (value * 100f).roundToInt()
        if (pct >= 0) "+$pct" else "$pct"
    }
    DialMode.HALATION -> "${(value * 100f).roundToInt()}%"
    DialMode.GRAIN -> "${(value * 100f).roundToInt()}%"
}

/**
 * Lumi 400 inspired single mechanical dial with mode tabs, machined tick ruler,
 * haptic tick detents, and double-tap reset.
 */
@Composable
fun MechanicalSingleDial(
    recipe: LumiRecipe,
    modes: List<DialMode>,
    selectedMode: DialMode,
    onSelectMode: (DialMode) -> Unit,
    onValueChange: (DialMode, Float) -> Unit,
    onDragFinished: () -> Unit = {},
    modifier: Modifier = Modifier
) {
    val view = LocalView.current
    val currentVal = recipe.valueFor(selectedMode)
    val latestVal by rememberUpdatedState(currentVal)
    val latestMode by rememberUpdatedState(selectedMode)

    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 12.dp),
        horizontalAlignment = Alignment.CenterHorizontally
    ) {
        // Mode Selector Strip + Current Readout
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .horizontalScroll(rememberScrollState())
                .padding(bottom = 8.dp),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalAlignment = Alignment.CenterVertically
        ) {
            modes.forEach { mode ->
                val isSelected = mode == selectedMode
                val modVal = recipe.valueFor(mode)
                val isModified = abs(modVal - mode.defaultValue()) > 0.03f
                Box(
                    modifier = Modifier
                        .clip(RoundedCornerShape(6.dp))
                        .background(
                            if (isSelected) LumiColors.WarmAmber.copy(alpha = 0.16f)
                            else Color.Transparent
                        )
                        .border(
                            width = 1.dp,
                            color = if (isSelected) LumiColors.WarmAmber.copy(alpha = 0.65f)
                            else LumiColors.Hairline,
                            shape = RoundedCornerShape(6.dp)
                        )
                        .clickable {
                            view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                            onSelectMode(mode)
                        }
                        .padding(horizontal = 10.dp, vertical = 5.dp)
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(4.dp)
                    ) {
                        Text(
                            text = mode.label,
                            color = if (isSelected) LumiColors.WarmAmber else LumiColors.MutedSand,
                            fontSize = 11.sp,
                            fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Normal
                        )
                        if (isModified) {
                            Box(
                                modifier = Modifier
                                    .size(4.dp)
                                    .clip(RoundedCornerShape(2.dp))
                                    .background(LumiColors.WarmAmber)
                            )
                        }
                    }
                }
            }
        }

        // Tactile Ruler Wheel
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .height(48.dp)
                .clip(RoundedCornerShape(10.dp))
                .background(
                    Brush.horizontalGradient(
                        listOf(
                            LumiColors.Obsidian,
                            LumiColors.Anodized,
                            LumiColors.Anodized,
                            LumiColors.Obsidian
                        )
                    )
                )
                .border(1.dp, LumiColors.Hairline, RoundedCornerShape(10.dp))
                .pointerInput(selectedMode) {
                    var accumVal = latestVal
                    var lastNotch = (latestVal / latestMode.step).roundToInt()
                    detectHorizontalDragGestures(
                        onDragStart = {
                            accumVal = latestVal
                            lastNotch = (latestVal / latestMode.step).roundToInt()
                        },
                        onDragEnd = { onDragFinished() },
                        onDragCancel = { onDragFinished() },
                        onHorizontalDrag = { change, dragAmount ->
                            change.consume()
                            val range = latestMode.maxVal - latestMode.minVal
                            // Dragging left increases value (like rotating a lens/camera wheel right-to-left)
                            val delta = (-dragAmount / size.width.coerceAtLeast(1)) * range * 1.15f
                            accumVal = (accumVal + delta).coerceIn(latestMode.minVal, latestMode.maxVal)
                            val snapped = (accumVal / latestMode.step).roundToInt() * latestMode.step
                            val notch = (snapped / latestMode.step).roundToInt()
                            if (notch != lastNotch) {
                                lastNotch = notch
                                view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                                onValueChange(latestMode, snapped.coerceIn(latestMode.minVal, latestMode.maxVal))
                            }
                        }
                    )
                }
                .pointerInput(selectedMode) {
                    detectTapGestures(
                        onDoubleTap = {
                            view.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
                            onValueChange(latestMode, latestMode.defaultValue())
                            onDragFinished()
                        }
                    )
                }
        ) {
            Canvas(modifier = Modifier.fillMaxSize()) {
                val cx = size.width / 2f
                val step = selectedMode.step
                val totalSteps = ((selectedMode.maxVal - selectedMode.minVal) / step).roundToInt()
                val currentStepF = (currentVal - selectedMode.minVal) / step
                val pxPerStep = 18.dp.toPx()

                for (i in 0..totalSteps) {
                    val x = cx + (i - currentStepF) * pxPerStep
                    if (x < -10f || x > size.width + 10f) continue

                    val distNorm = abs(x - cx) / (size.width * 0.5f)
                    val alpha = (1f - distNorm * distNorm).coerceIn(0.08f, 1f)

                    val stepVal = selectedMode.minVal + i * step
                    val isZero = abs(stepVal - selectedMode.defaultValue()) < step * 0.35f
                    val isMajor = i % 5 == 0 || isZero

                    val tickH = when {
                        isZero -> 22.dp.toPx()
                        isMajor -> 16.dp.toPx()
                        else -> 9.dp.toPx()
                    }
                    val tickColor = when {
                        isZero -> LumiColors.WarmAmber.copy(alpha = alpha)
                        isMajor -> LumiColors.PaperIvory.copy(alpha = alpha * 0.72f)
                        else -> LumiColors.MutedSand.copy(alpha = alpha * 0.42f)
                    }
                    val bottomY = size.height - 8.dp.toPx()
                    drawLine(
                        color = tickColor,
                        start = Offset(x, bottomY - tickH),
                        end = Offset(x, bottomY),
                        strokeWidth = if (isZero) 2.2.dp.toPx() else if (isMajor) 1.6.dp.toPx() else 1.dp.toPx(),
                        cap = StrokeCap.Round
                    )
                }

                // Fixed central amber reference needle
                drawLine(
                    color = LumiColors.WarmAmber,
                    start = Offset(cx, 4.dp.toPx()),
                    end = Offset(cx, 15.dp.toPx()),
                    strokeWidth = 2.4.dp.toPx(),
                    cap = StrokeCap.Round
                )
            }

            // Crisp monospace readout pill top-right inside dial
            Text(
                text = formatDialValue(selectedMode, currentVal),
                color = LumiColors.WarmAmber,
                fontSize = 10.sp,
                fontFamily = FontFamily.Monospace,
                fontWeight = FontWeight.Medium,
                modifier = Modifier
                    .align(Alignment.TopEnd)
                    .padding(horizontal = 8.dp, vertical = 3.dp)
            )

            Text(
                text = "双击归零",
                color = LumiColors.SubText,
                fontSize = 9.sp,
                modifier = Modifier
                    .align(Alignment.TopStart)
                    .padding(horizontal = 8.dp, vertical = 3.dp)
            )
        }
    }
}
