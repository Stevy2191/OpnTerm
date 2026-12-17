// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.compose.material3.ColorScheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.compositeOver
import uniffi.opnterm_mobile.UiColors

/** An ARGB colour from the core. */
fun argb(c: UInt): Color = Color(c.toInt())

/**
 * A skin's or colour theme's interface colours (#112) in Material terms:
 * the accent is the primary colour, panels are surfaces, borders outlines.
 */
fun colorScheme(c: UiColors): ColorScheme {
    val bg = argb(c.bg)
    val accent = argb(c.accent)
    val soft = argb(c.accentSoft).copy(alpha = 0.35f).compositeOver(argb(c.panel))
    val base = if (c.dark) darkColorScheme() else lightColorScheme()
    return base.copy(
        primary = accent,
        onPrimary = argb(c.accentText),
        primaryContainer = soft,
        onPrimaryContainer = argb(c.text),
        secondary = accent,
        onSecondary = argb(c.accentText),
        secondaryContainer = soft,
        onSecondaryContainer = argb(c.text),
        tertiary = argb(c.warning),
        background = bg,
        onBackground = argb(c.text),
        surface = argb(c.sidebar),
        onSurface = argb(c.text),
        surfaceVariant = argb(c.panel),
        onSurfaceVariant = argb(c.muted),
        surfaceContainerLowest = bg,
        surfaceContainerLow = argb(c.sidebar),
        surfaceContainer = argb(c.sidebar),
        surfaceContainerHigh = argb(c.panel),
        surfaceContainerHighest = argb(c.input),
        surfaceTint = accent,
        outline = argb(c.border),
        outlineVariant = argb(c.border),
        error = argb(c.danger),
        errorContainer = argb(c.dangerBg),
        onErrorContainer = argb(c.text),
    )
}

@Composable
fun OpnTermTheme(colors: UiColors, content: @Composable () -> Unit) {
    CompositionLocalProvider(LocalMeter provides argb(colors.meter)) {
        MaterialTheme(colorScheme = colorScheme(colors), content = content)
    }
}

/** The colour of usage rings and bars: the skin's `meter`, else its accent. The error colour still overrides it over a threshold. */
val LocalMeter = staticCompositionLocalOf { Color.Unspecified }

/** [LocalMeter], falling back to the primary colour outside the theme. */
@Composable
fun meterColor(): Color = LocalMeter.current.takeIf { it != Color.Unspecified } ?: MaterialTheme.colorScheme.primary
