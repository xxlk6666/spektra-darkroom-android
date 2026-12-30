package com.lumi400.camera.ui.theme

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color

object LumiColors {
    val Obsidian = Color(0xFF0B0A09)
    val Charcoal = Color(0xFF151311)
    val Anodized = Color(0xFF1F1C19)
    val KnurlLine = Color(0xFF3A342E)
    val Hairline = Color(0xFF2B2622)
    val WarmAmber = Color(0xFFE8A24A)
    val AmberDim = Color(0xFF8F622C)
    val SafelightRed = Color(0xFFD94B38)
    val FilmBaseOrange = Color(0xFFC86A36)
    val PaperIvory = Color(0xFFF2ECE1)
    val MutedSand = Color(0xFF9E9487)
    val SubText = Color(0xFF70685E)
    val LightBoxGlow = Color(0xFF211C17)
}

private val LumiDarkScheme = darkColorScheme(
    primary = LumiColors.WarmAmber,
    onPrimary = LumiColors.Obsidian,
    secondary = LumiColors.SafelightRed,
    onSecondary = LumiColors.PaperIvory,
    background = LumiColors.Obsidian,
    onBackground = LumiColors.PaperIvory,
    surface = LumiColors.Charcoal,
    onSurface = LumiColors.PaperIvory,
    surfaceVariant = LumiColors.Anodized,
    onSurfaceVariant = LumiColors.MutedSand,
    outline = LumiColors.Hairline
)

@Composable
fun LumiTheme(content: @Composable () -> Unit) {
    MaterialTheme(
        colorScheme = LumiDarkScheme,
        content = content
    )
}
