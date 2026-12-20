// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.ViewList
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Keyboard
import androidx.compose.material.icons.filled.KeyboardHide
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Remove
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import io.github.stevy2191.opnterm.Screen
import io.github.stevy2191.opnterm.session.OpenSession
import io.github.stevy2191.opnterm.session.SessionStatus

/** A square 40dp button of the session bar. */
@Composable
private fun BarButton(icon: ImageVector, label: String, active: Boolean = false, onClick: () -> Unit) {
    val shape = RoundedCornerShape(8.dp)
    Box(
        Modifier
            .size(40.dp)
            .background(if (active) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.surfaceVariant, shape)
            .clickable(onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            icon,
            label,
            tint = if (active) MaterialTheme.colorScheme.onPrimary else MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

private fun statusColour(status: SessionStatus) = when (status) {
    SessionStatus.Connected -> Connected
    SessionStatus.Connecting -> Connecting
    is SessionStatus.Closed -> ClosedGrey
}

/**
 * Above the keys, left to right: the open sessions (with Close all), Back
 * (to the screen it was opened from), a tab for each session with its ×,
 * show or hide the soft keyboard, and `+` (the panel with every key, the
 * snippets and the history).
 */
@Composable
fun SessionBar(
    state: AppState,
    current: OpenSession,
    keyboardShown: Boolean,
    onToggleKeyboard: () -> Unit,
    plusOpen: Boolean,
    onTogglePlus: () -> Unit,
    onMenu: () -> Unit,
) {
    val sessions by state.sessions.sessions.collectAsStateWithLifecycle()
    var list by remember { mutableStateOf(false) }

    /** Closes session `s`; when it is the one shown, the next one takes its place (else the screen it was opened from). */
    fun close(s: OpenSession) {
        val i = sessions.indexOfFirst { it.id == s.id }
        val next = sessions.getOrNull(i + 1) ?: sessions.getOrNull(i - 1)
        if (s.id == current.id) {
            if (next != null) state.go(Screen.Terminal(next.id)) else state.leaveSession()
        }
        state.sessions.closeByUser(s.id)
    }

    Row(
        Modifier
            .fillMaxWidth()
            .background(MaterialTheme.colorScheme.surface)
            .padding(horizontal = 6.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Box {
            BarButton(Icons.AutoMirrored.Filled.ViewList, "All open sessions") { list = true }
            DropdownMenu(expanded = list, onDismissRequest = { list = false }) {
                for (s in sessions) {
                    val st by s.status.collectAsStateWithLifecycle()
                    DropdownMenuItem(
                        text = { Text(s.host.name + if (s.id == current.id) "  •" else "") },
                        leadingIcon = { StatusDot(statusColour(st), 8.dp) },
                        onClick = { list = false; state.go(Screen.Terminal(s.id)) },
                    )
                }
                HorizontalDivider()
                DropdownMenuItem(text = { Text("Close all") }, onClick = {
                    list = false
                    state.leaveSession()
                    sessions.toList().forEach { state.sessions.closeByUser(it.id) }
                })
            }
        }
        BarButton(Icons.AutoMirrored.Filled.ArrowBack, "Back") { state.leaveSession() }
        Row(Modifier.weight(1f).horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            for (s in sessions) {
                val st by s.status.collectAsStateWithLifecycle()
                val on = s.id == current.id
                val shape = RoundedCornerShape(topStart = 8.dp, topEnd = 8.dp)
                Row(
                    Modifier
                        .height(40.dp)
                        .background(if (on) MaterialTheme.colorScheme.surfaceVariant else Color.Transparent, shape)
                        .clickable { state.go(Screen.Terminal(s.id)) }
                        .padding(start = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    StatusDot(statusColour(st), 7.dp)
                    Text(
                        s.host.name,
                        style = MaterialTheme.typography.bodyMedium,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.widthIn(max = 120.dp),
                        color = if (on) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    Box(
                        Modifier.size(32.dp).clickable { close(s) },
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(Icons.Filled.Close, "Close ${s.host.name}", Modifier.size(14.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
            }
        }
        BarButton(if (keyboardShown) Icons.Filled.KeyboardHide else Icons.Filled.Keyboard, if (keyboardShown) "Hide keyboard" else "Show keyboard", onClick = onToggleKeyboard)
        BarButton(if (plusOpen) Icons.Filled.Remove else Icons.Filled.Add, "Keys, snippets and history", active = plusOpen, onClick = onTogglePlus)
        // The session menu (also on a long press in the terminal).
        BarButton(Icons.Filled.MoreVert, "Session menu", onClick = onMenu)
    }
}
