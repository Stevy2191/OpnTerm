// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.graphics.vector.PathParser
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import io.github.stevy2191.opnterm.AppState
import uniffi.opnterm_mobile.HostInfo

/** A colour of the fixed set (#103), from its RGB. */
fun lookColour(rgb: UInt): Color = Color(0xFF000000L or rgb.toLong())

/** An icon of the fixed set (#103): its SVG path on a 16 × 16 grid, as strokes. */
@Composable
fun HostGlyph(path: String, colour: Color, size: Dp = 20.dp) {
    val parsed = remember(path) { PathParser().parsePathString(path).toPath() }
    Canvas(Modifier.size(size)) {
        val s = this.size.minDimension / 16f
        scale(s, s, pivot = Offset.Zero) {
            drawPath(parsed, colour, style = Stroke(width = 1.25f, cap = StrokeCap.Round, join = StrokeJoin.Round))
        }
    }
}

/** A host's mark: its icon on a tile of its colour, else its initials (on its colour when it has one). */
@Composable
fun HostMark(h: HostInfo, size: Dp = 40.dp) {
    val colour = h.about.colourRgb?.let { lookColour(it) }
    val path = h.about.iconPath
    if (path == null) {
        HostAvatar(h.name, size, colour)
        return
    }
    val c = colour ?: MaterialTheme.colorScheme.onSurfaceVariant
    Box(
        Modifier.size(size).background(c.copy(alpha = 0.18f), RoundedCornerShape(size * 0.3f)),
        contentAlignment = Alignment.Center,
    ) {
        HostGlyph(path, c, size * 0.55f)
    }
}

/** Colour swatches, then icons (none first in each), for a host or a folder. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun LookPicker(state: AppState, colour: String?, icon: String?, onChange: (String?, String?) -> Unit) {
    val colours = remember { state.core.colourChoices() }
    val icons = remember { state.core.iconChoices() }
    val tint = colours.firstOrNull { it.key == colour }?.rgb?.let { lookColour(it) } ?: MaterialTheme.colorScheme.onSurfaceVariant
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text("Colour", style = MaterialTheme.typography.labelMedium)
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Swatch(null, colour == null, "No colour") { onChange(null, icon) }
            colours.forEach { c ->
                Swatch(c.rgb?.let { lookColour(it) }, colour == c.key, c.title) { onChange(c.key, icon) }
            }
        }
        Text("Icon", style = MaterialTheme.typography.labelMedium)
        FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            IconChoice(null, icon == null, "No icon", tint) { onChange(colour, null) }
            icons.forEach { i -> IconChoice(i.path, icon == i.key, i.title, tint) { onChange(colour, i.key) } }
        }
    }
}

@Composable
private fun Swatch(c: Color?, on: Boolean, title: String, onClick: () -> Unit) {
    val ring = if (on) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.outlineVariant
    Box(
        Modifier
            .size(36.dp)
            .border(if (on) 3.dp else 1.dp, ring, CircleShape)
            .background(c ?: Color.Transparent, CircleShape)
            .clickable(onClick = onClick)
            .semantics { contentDescription = title + if (on) ", chosen" else "" },
        contentAlignment = Alignment.Center,
    ) {
        if (c == null) Text("∅", color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
private fun IconChoice(path: String?, on: Boolean, title: String, tint: Color, onClick: () -> Unit) {
    Box(
        Modifier
            .size(44.dp)
            .border(
                if (on) 2.dp else 1.dp,
                if (on) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outlineVariant,
                RoundedCornerShape(8.dp),
            )
            .clickable(onClick = onClick)
            .semantics { contentDescription = title + if (on) ", chosen" else "" },
        contentAlignment = Alignment.Center,
    ) {
        if (path == null) Text("∅", color = MaterialTheme.colorScheme.onSurfaceVariant) else HostGlyph(path, tint, 22.dp)
    }
}
