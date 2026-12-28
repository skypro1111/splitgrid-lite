package dev.splitgrid.remote.ui.theme

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.sp

object SgColors {
    val Background = Color(0xFF141414)
    val Surface = Color(0xFF1A1A1A)
    val SurfaceElevated = Color(0xFF222222)
    val SurfaceHighlight = Color(0xFF2A2A2A)
    val Border = Color(0xFF2E2E2E)
    val TextPrimary = Color(0xFFECECEC)
    val TextSecondary = Color(0xFF9A9A9A)
    val TextTertiary = Color(0xFF6B6B6B)

    val Accent = Color(0xFF5B9BF8)
    val Working = Color(0xFF3B82F6)
    val Waiting = Color(0xFFF59E0B)
    val Done = Color(0xFF22C55E)
    val Ready = Color(0xFF14B8A6)
    val Ended = Color(0xFF737373)
    val Error = Color(0xFFEF4444)
    val Purple = Color(0xFFA855F7)

    val Claude = Color(0xFFD97757)
    val Antigravity = Color(0xFF4285F4)
    val Codex = Color(0xFFECECEC)

    fun sessionState(state: String): Color = when (state) {
        "working" -> Working
        "waiting" -> Waiting
        "done" -> Done
        "ready" -> Ready
        "ended" -> Ended
        else -> TextSecondary
    }

    fun sshState(state: String): Color = when (state) {
        "connected" -> Done
        "connecting" -> Waiting
        "failed" -> Error
        else -> TextSecondary
    }

    fun agentColor(agent: String): Color = when (agent) {
        "claude" -> Claude
        "antigravity" -> Antigravity
        "codex" -> Codex
        else -> TextSecondary
    }
}

private val SplitGridDarkScheme = darkColorScheme(
    primary = SgColors.Accent,
    onPrimary = Color(0xFF0A192F),
    primaryContainer = Color(0xFF1D3557),
    onPrimaryContainer = SgColors.TextPrimary,
    secondary = SgColors.Waiting,
    onSecondary = Color(0xFF1C1300),
    secondaryContainer = Color(0xFF33260C),
    onSecondaryContainer = Color(0xFFFDE68A),
    tertiary = SgColors.Ready,
    onTertiary = Color(0xFF00201D),
    background = SgColors.Background,
    onBackground = SgColors.TextPrimary,
    surface = SgColors.Surface,
    onSurface = SgColors.TextPrimary,
    surfaceVariant = SgColors.SurfaceElevated,
    onSurfaceVariant = SgColors.TextSecondary,
    surfaceContainerLowest = SgColors.Background,
    surfaceContainerLow = SgColors.Surface,
    surfaceContainer = SgColors.SurfaceElevated,
    surfaceContainerHigh = SgColors.SurfaceHighlight,
    surfaceContainerHighest = Color(0xFF333333),
    outline = SgColors.Border,
    outlineVariant = Color(0xFF242424),
    error = SgColors.Error,
    onError = Color.White,
    errorContainer = Color(0xFF3B1515),
    onErrorContainer = Color(0xFFFECACA),
)

private val SplitGridTypography = Typography(
    titleLarge = TextStyle(
        fontWeight = FontWeight.SemiBold,
        fontSize = 20.sp,
        lineHeight = 26.sp,
        color = SgColors.TextPrimary,
    ),
    titleMedium = TextStyle(
        fontWeight = FontWeight.SemiBold,
        fontSize = 16.sp,
        lineHeight = 22.sp,
        color = SgColors.TextPrimary,
    ),
    titleSmall = TextStyle(
        fontWeight = FontWeight.Medium,
        fontSize = 14.sp,
        lineHeight = 20.sp,
        color = SgColors.TextPrimary,
    ),
    bodyLarge = TextStyle(
        fontWeight = FontWeight.Normal,
        fontSize = 15.sp,
        lineHeight = 22.sp,
        color = SgColors.TextPrimary,
    ),
    bodyMedium = TextStyle(
        fontWeight = FontWeight.Normal,
        fontSize = 14.sp,
        lineHeight = 20.sp,
        color = SgColors.TextPrimary,
    ),
    bodySmall = TextStyle(
        fontWeight = FontWeight.Normal,
        fontSize = 12.sp,
        lineHeight = 16.sp,
        color = SgColors.TextSecondary,
    ),
    labelMedium = TextStyle(
        fontWeight = FontWeight.Medium,
        fontSize = 12.sp,
        lineHeight = 16.sp,
        color = SgColors.TextSecondary,
    ),
    labelSmall = TextStyle(
        fontWeight = FontWeight.SemiBold,
        fontSize = 11.sp,
        lineHeight = 14.sp,
        color = SgColors.TextSecondary,
    ),
)

val MonoFontFamily: FontFamily = FontFamily.Monospace

@Composable
fun SplitGridTheme(content: @Composable () -> Unit) {
    MaterialTheme(
        colorScheme = SplitGridDarkScheme,
        typography = SplitGridTypography,
        content = content,
    )
}
