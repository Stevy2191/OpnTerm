// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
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
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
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
fun HostAvatar(name: String, size: Dp = 40.dp) {
    val c = hostColour(name)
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

/** Stand-in mark for the top bar until the logo is chosen: >_ on rust. */
@Composable
fun AppMark(size: Dp = 30.dp) {
    Box(
        Modifier.size(size).background(Color(0xFFC2491D), RoundedCornerShape(size * 0.28f)),
        contentAlignment = Alignment.Center,
    ) {
        Text(">_", color = Color.White, fontFamily = FontFamily.Monospace, fontWeight = FontWeight.Bold, fontSize = (size.value * 0.42f).sp)
    }
}
