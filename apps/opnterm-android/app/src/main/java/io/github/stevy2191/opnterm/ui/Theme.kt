// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color

/** The desktop's Default Dark skin, in Material terms. */
private val colors = darkColorScheme(
    primary = Color(0xFF4FB3BF),
    onPrimary = Color(0xFF0B1316),
    primaryContainer = Color(0xFF1E4B52),
    onPrimaryContainer = Color(0xFFC3EEF3),
    secondaryContainer = Color(0xFF283A4A),
    onSecondaryContainer = Color(0xFFD3E4F4),
    tertiary = Color(0xFFD6A96B),
    secondary = Color(0xFF7FA6C9),
    background = Color(0xFF15171C),
    onBackground = Color(0xFFE3E6EB),
    surface = Color(0xFF1C1F26),
    onSurface = Color(0xFFE3E6EB),
    surfaceVariant = Color(0xFF252932),
    onSurfaceVariant = Color(0xFFA3A9B4),
    surfaceContainer = Color(0xFF1C1F26),
    surfaceContainerHigh = Color(0xFF232731),
    surfaceContainerHighest = Color(0xFF2A2F3A),
    outline = Color(0xFF3A404C),
    error = Color(0xFFE06C75),
)

@Composable
fun OpnTermTheme(content: @Composable () -> Unit) {
    MaterialTheme(colorScheme = colors, content = content)
}
