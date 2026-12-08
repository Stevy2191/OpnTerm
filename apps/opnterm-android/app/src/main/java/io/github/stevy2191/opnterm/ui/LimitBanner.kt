// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import io.github.stevy2191.opnterm.AppState
import io.github.stevy2191.opnterm.session.OpenSession
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.opnterm_mobile.ServerSessionsInfo

/**
 * The server refused this terminal at the session limit (#116): the
 * account's sessions there, End for each and End all detached (then it
 * connects), Connect from this device, and Close.
 */
@Composable
fun LimitBanner(state: AppState, open: OpenSession, modifier: Modifier = Modifier) {
    var info by remember(open.id) { mutableStateOf<ServerSessionsInfo?>(null) }
    var error by remember(open.id) { mutableStateOf<String?>(null) }
    var busy by remember(open.id) { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    LaunchedEffect(open.id) {
        withContext(Dispatchers.IO) {
            runCatching { state.core.serverSessionsFor(open.host.id) }
        }.onSuccess { info = it }.onFailure { error = it.message }
    }
    fun end(ids: List<String>) {
        busy = true
        scope.launch {
            val r = withContext(Dispatchers.IO) {
                runCatching { state.core.endServerSessions(open.host.id, ids) }
            }
            busy = false
            r.onSuccess { state.reopen(open) }.onFailure { error = it.message }
        }
    }
    Surface(
        modifier.fillMaxWidth().padding(8.dp),
        shape = RoundedCornerShape(12.dp),
        tonalElevation = 6.dp,
    ) {
        Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            val i = info
            Text(
                i?.limitTitle ?: "You have as many sessions running on the server as it allows",
                fontWeight = FontWeight.SemiBold,
            )
            Text(
                error ?: i?.limitBody ?: "",
                style = MaterialTheme.typography.bodySmall,
                color = if (error != null) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
            )
            if (i == null && error == null) {
                CircularProgressIndicator(Modifier.padding(4.dp))
            }
            if (i != null) {
                LazyColumn(Modifier.heightIn(max = 220.dp)) {
                    items(i.sessions, key = { it.id }) { r ->
                        Row(
                            Modifier.fillMaxWidth().padding(vertical = 4.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Column(Modifier.weight(1f)) {
                                Text(r.host, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                Text(
                                    "${r.state} · Started ${r.started}",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = if (r.detached) MaterialTheme.colorScheme.onSurfaceVariant else MaterialTheme.colorScheme.primary,
                                )
                            }
                            OutlinedButton(onClick = { end(listOf(r.id)) }, enabled = !busy) { Text("End") }
                        }
                    }
                }
                i.endAllDetached?.let { label ->
                    Button(
                        onClick = { end(i.sessions.filter { it.detached }.map { it.id }) },
                        enabled = !busy,
                        modifier = Modifier.fillMaxWidth(),
                    ) { Text(label) }
                }
            }
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                TextButton(onClick = { state.reopen(open, direct = true) }, enabled = !busy) {
                    Text("Connect from this device")
                }
                TextButton(onClick = { state.sessions.close(open.id); state.go(io.github.stevy2191.opnterm.Screen.Home) }) {
                    Text("Close")
                }
            }
        }
    }
}
