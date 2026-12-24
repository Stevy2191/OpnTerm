// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.ui.res.painterResource
import io.github.stevy2191.opnterm.R
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.layout
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/** Host colours: oxidised metals, so the list reads as one family. */
private val hostColours = listOf(
    Color(0xFFC2491D), // rust
    Color(0xFF3F9D8F), // verdigris
    Color(0xFF5B7FA6), // steel blue
    Color(0xFFC98A2B), // brass
    Color(0xFF8C5A9E), // plum
    Color(0xFF6E8F3A), // moss
)

/** A stable colour for a host, from its name. */
fun hostColour(name: String): Color =
    hostColours[(name.lowercase().hashCode() and 0x7fffffff) % hostColours.size]

/** One or two letters for a host: "Media Server" -> MS, "10.1.20.30" -> 10. */
fun hostInitials(name: String): String {
    val words = name.trim().split(Regex("[\\s._-]+")).filter { it.isNotEmpty() }
    return when {
        words.isEmpty() -> "?"
        words[0].first().isDigit() -> words[0].take(2)
        words.size == 1 -> words[0].take(2).replaceFirstChar { it.uppercase() }
        else -> "${words[0].first()}${words[1].first()}".uppercase()
    }
}

/** A rounded tile with the host's initials on its colour. */
@Composable
fun HostAvatar(name: String, size: Dp = 40.dp, colour: Color? = null) {
    val c = colour ?: hostColour(name)
    Box(
        Modifier
            .size(size)
            .background(c.copy(alpha = 0.22f), RoundedCornerShape(size * 0.3f)),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            hostInitials(name),
            color = c.copy(red = (c.red + 0.25f).coerceAtMost(1f), green = (c.green + 0.25f).coerceAtMost(1f), blue = (c.blue + 0.25f).coerceAtMost(1f)),
            fontWeight = FontWeight.SemiBold,
            fontSize = (size.value * 0.38f).sp,
        )
    }
}

/** Session state as a small dot: green connected, amber connecting, grey closed. */
@Composable
fun StatusDot(colour: Color, size: Dp = 9.dp) {
    Box(Modifier.size(size).background(colour, CircleShape))
}

val Connected = Color(0xFF4CC38A)
val Connecting = Color(0xFFE0A83E)
val ClosedGrey = Color(0xFF6B7280)

/** The protocol as a small pill: SSH, TELNET. */
@Composable
fun ProtocolPill(protocol: String) {
    Text(
        protocol.uppercase(),
        fontSize = 11.sp,
        fontWeight = FontWeight.Medium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier
            .background(MaterialTheme.colorScheme.surfaceVariant, RoundedCornerShape(6.dp))
            .padding(horizontal = 7.dp, vertical = 3.dp),
    )
}

/** The OpnTerm logo (the "Torn" mark), from packaging/logo/generate.py. */
@Composable
fun AppMark(size: Dp = 30.dp) {
    Image(
        painterResource(R.drawable.ic_logo),
        contentDescription = null,
        modifier = Modifier.size(size),
    )
}

/**
 * Home's title: the logo and the app's name. The name shows whole or not at
 * all, never wrapped or cut off. `iconsToCome` is how many icons the bar will
 * still get: their room is kept, so the name does not show only to vanish
 * when they arrive.
 */
@Composable
fun AppTitle(iconsToCome: Int = 0) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        AppMark()
        Text(
            "OpnTerm",
            fontWeight = FontWeight.SemiBold,
            maxLines = 1,
            softWrap = false,
            modifier = Modifier.layout { measurable, constraints ->
                val name = measurable.measure(Constraints())
                val room = constraints.maxWidth - (BAR_ICON * iconsToCome).roundToPx()
                if (name.width <= room) {
                    layout(name.width, name.height) { name.placeRelative(0, 0) }
                } else {
                    layout(0, 0) {}
                }
            },
        )
    }
}

/** The width an icon button takes in a top bar. */
private val BAR_ICON = 48.dp
