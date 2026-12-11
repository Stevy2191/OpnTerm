// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import io.github.stevy2191.opnterm.AppState
import io.github.stevy2191.opnterm.Screen
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.opnterm_mobile.HostInfo
import uniffi.opnterm_mobile.TunnelInfo

/** How often the screen reads the tunnels' state. */
private const val POLL_MS = 2_000L

/**
 * Tunnels (#109): every tunnel running on this phone at the top, then the
 * picked host's saved port forwards, each with its state, and Start, Stop
 * and Restart. A tunnel runs on a connection of its own (no terminal) and
 * signs in again when the connection drops; it asks nothing while it
 * signs in, so the host's password or key must be saved and its host key
 * trusted. Forwards that open ports on the host's side or for other
 * devices are confirmed before they start.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun TunnelsScreen(state: AppState, host: HostInfo) {
    var running by remember { mutableStateOf<List<TunnelInfo>>(emptyList()) }
    var mine by remember { mutableStateOf<TunnelInfo?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var confirming by remember { mutableStateOf<List<String>?>(null) }
    // Bumped after an action, to read the state again at once.
    var tick by remember { mutableIntStateOf(0) }
    BackHandler { state.go(Screen.Tools) }

    LaunchedEffect(host.id, tick) {
        while (true) {
            withContext(Dispatchers.IO) {
                running = runCatching { state.core.tunnelsRunning() }.getOrDefault(emptyList())
                runCatching { state.core.hostTunnel(host.id) }
                    .onSuccess { mine = it; error = null }
                    .onFailure { error = it.message ?: it.toString() }
            }
            state.countTunnels()
            delay(POLL_MS)
        }
    }

    val scope = rememberCoroutineScope()

    fun start() {
        scope.launch {
            val ask = withContext(Dispatchers.IO) { runCatching { state.core.tunnelApprovals(host.id) } }
            ask.onFailure { error = it.message ?: it.toString() }
            ask.onSuccess { list ->
                if (list.isEmpty()) state.startTunnel(host, approved = false) { tick++ } else confirming = list
            }
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Tunnels", maxLines = 1, overflow = TextOverflow.Ellipsis) },
                navigationIcon = { IconButton(onClick = { state.go(Screen.Tools) }) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") } },
            )
        },
    ) { pad ->
        Column(
            Modifier.fillMaxSize().padding(pad).verticalScroll(rememberScrollState()).padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            val others = running.filter { it.hostId != host.id }
            if (others.isNotEmpty()) {
                Text("Running on this phone", style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.primary)
                for (t in others) {
                    TunnelCard(
                        t,
                        onStop = { state.stopTunnel(t.hostId) { tick++ } },
                        onRestart = { state.restartTunnel(t.hostId) { tick++ } },
                        onStart = null,
                    )
                }
            }
            Text(host.name, style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.primary)
            error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            mine?.let { t ->
                TunnelCard(
                    t,
                    onStop = { state.stopTunnel(t.hostId) { tick++ } },
                    onRestart = { state.restartTunnel(t.hostId) { tick++ } },
                    onStart = if (t.forwards.isNotEmpty()) ({ start() }) else null,
                )
            }
            Text(
                "A tunnel runs on a connection of its own and reconnects when it drops. It signs in on its own: " +
                    "save the host's password or key, and connect once to trust its host key.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }

    confirming?.let { list ->
        AlertDialog(
            onDismissRequest = { confirming = null },
            title = { Text("Start these forwards?") },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text("They open ports on the host's side or for other devices on your network:")
                    for (f in list) Text(f, fontWeight = FontWeight.Medium)
                }
            },
            confirmButton = {
                TextButton(onClick = {
                    confirming = null
                    state.startTunnel(host, approved = true) { tick++ }
                }) { Text("Start") }
            },
            dismissButton = { TextButton(onClick = { confirming = null }) { Text("Cancel") } },
        )
    }
}

/** A tunnel: host, state, its forwards, and what can be done. */
@Composable
private fun TunnelCard(t: TunnelInfo, onStop: () -> Unit, onRestart: () -> Unit, onStart: (() -> Unit)?) {
    Card(Modifier.fillMaxWidth().testTag("tunnel-${t.hostId}")) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                StatusDot(
                    when {
                        t.problem -> MaterialTheme.colorScheme.error
                        t.phase == "Connected" -> Connected
                        t.running -> Connecting
                        else -> MaterialTheme.colorScheme.outline
                    },
                )
                Column(Modifier.weight(1f)) {
                    Text(t.host, fontWeight = FontWeight.Medium)
                    Text(t.phase, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            for (f in t.forwards) {
                Text(f.title)
                Text(
                    f.detail,
                    style = MaterialTheme.typography.bodySmall,
                    color = if (f.failed) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
                )
                f.problem?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error) }
            }
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (t.running) {
                    OutlinedButton(onClick = onStop) { Text("Stop") }
                    OutlinedButton(onClick = onRestart) { Text("Restart") }
                } else {
                    onStart?.let { Button(onClick = it) { Text("Start") } }
                    // A tunnel that stopped by itself stays listed until taken off.
                    if (t.problem) OutlinedButton(onClick = onStop) { Text("Remove") }
                }
            }
        }
    }
}
