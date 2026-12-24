package io.github.brainage04.spotless.ui.theme

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.ReadOnlyComposable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance

/** Fills behind black content, in both modes. */
val Accent = Color(0xFF1ED760)

private val AccentOnLight = Color(0xFF0B6B2E)

/** Accent-coloured text and icons on the page: a darker green in light mode, where [Accent] is too pale to read. */
val AccentContent: Color
    @Composable @ReadOnlyComposable get() = MaterialTheme.colorScheme.primary

private const val LIGHT_BACKGROUND_LUMINANCE = 0.5f

val LightMode: Boolean
    @Composable @ReadOnlyComposable get() = Background.luminance() > LIGHT_BACKGROUND_LUMINANCE

val Background: Color
    @Composable @ReadOnlyComposable get() = MaterialTheme.colorScheme.background

val Surface: Color
    @Composable @ReadOnlyComposable get() = MaterialTheme.colorScheme.surfaceContainer

val SurfaceHigh: Color
    @Composable @ReadOnlyComposable get() = MaterialTheme.colorScheme.surfaceContainerHigh

val TextSecondary: Color
    @Composable @ReadOnlyComposable get() = MaterialTheme.colorScheme.onSurfaceVariant

private val DarkBackground = Color(0xFF121212)
private val DarkSurface = Color(0xFF181818)
private val DarkSurfaceHigh = Color(0xFF282828)
private val DarkTextSecondary = Color(0xFFB3B3B3)

private val DarkColors =
    darkColorScheme(
        primary = Accent,
        onPrimary = Color.Black,
        secondary = Accent,
        onSecondary = Color.Black,
        background = DarkBackground,
        onBackground = Color.White,
        surface = DarkBackground,
        onSurface = Color.White,
        surfaceVariant = DarkSurfaceHigh,
        onSurfaceVariant = DarkTextSecondary,
        surfaceContainerLowest = DarkBackground,
        surfaceContainerLow = DarkSurface,
        surfaceContainer = DarkSurface,
        surfaceContainerHigh = DarkSurfaceHigh,
        surfaceContainerHighest = Color(0xFF333333),
        outline = Color(0xFF535353),
        outlineVariant = Color(0xFF3E3E3E),
        error = Color(0xFFF15E6C),
        secondaryContainer = DarkSurfaceHigh,
        onSecondaryContainer = Color.White,
        primaryContainer = Color(0xFF1A3D27),
        onPrimaryContainer = Color.White,
    )

private val LightColors =
    lightColorScheme(
        primary = AccentOnLight,
        onPrimary = Color.White,
        secondary = AccentOnLight,
        onSecondary = Color.White,
        background = Color(0xFFFFFFFF),
        onBackground = Color(0xFF121212),
        surface = Color(0xFFFFFFFF),
        onSurface = Color(0xFF121212),
        surfaceVariant = Color(0xFFE8E8E8),
        onSurfaceVariant = Color(0xFF5E5E5E),
        surfaceContainerLowest = Color(0xFFFFFFFF),
        surfaceContainerLow = Color(0xFFF7F7F7),
        surfaceContainer = Color(0xFFF2F2F2),
        surfaceContainerHigh = Color(0xFFE8E8E8),
        surfaceContainerHighest = Color(0xFFDDDDDD),
        outline = Color(0xFF8A8A8A),
        outlineVariant = Color(0xFFD0D0D0),
        error = Color(0xFFC62828),
        secondaryContainer = Color(0xFFE8E8E8),
        onSecondaryContainer = Color(0xFF121212),
        primaryContainer = Color(0xFFC8F5D6),
        onPrimaryContainer = Color(0xFF121212),
    )

@Composable
fun AppTheme(darkTheme: Boolean = isSystemInDarkTheme(), content: @Composable () -> Unit) {
    val colors = if (darkTheme) DarkColors else LightColors
    MaterialTheme(colorScheme = colors) {
        CompositionLocalProvider(LocalContentColor provides colors.onBackground, content = content)
    }
}
