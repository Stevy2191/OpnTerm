// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExtendedFloatingActionButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import io.github.stevy2191.opnterm.Screen
import io.github.stevy2191.opnterm.session.SessionStatus
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.opnterm_mobile.HostInfo
import uniffi.opnterm_mobile.TmuxInfo
import uniffi.opnterm_mobile.TmuxListing

/** What the list shows. */
private sealed interface Listing {
    data object Loading : Listing
    data object NoTmux : Listing
    data class Ready(val sessions: List<TmuxInfo>) : Listing
}

/**
 * The host's tmux sessions, each with Connect, Rename and End, and New
 * session. From a host's menu (`pick` false), or before a terminal when the
 * host starts in tmux (`pick`): then Connect opens the terminal in place of
 * this screen, and with no session running a new one opens at once.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun TmuxScreen(state: AppState, host: HostInfo, pick: Boolean) {
    val conn = remember(host.id) { state.sessions.tmuxList(host) }
    DisposableEffect(conn) { onDispose { conn.session?.disconnect() } }
    val status by conn.status.collectAsStateWithLifecycle()
    val prompts by conn.prompts.collectAsStateWithLifecycle()
    var listing by remember { mutableStateOf<Listing>(Listing.Loading) }
    var problem by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    var renaming by remember { mutableStateOf<TmuxInfo?>(null) }
    var ending by remember { mutableStateOf<TmuxInfo?>(null) }
    val scope = rememberCoroutineScope()
    val back = { state.go(Screen.Hosts) }
    BackHandler { back() }

    fun names() = (listing as? Listing.Ready)?.sessions?.map { it.name } ?: emptyList()

    fun open(session: String?) {
        state.connectTmux(host, session, names())
    }

    /** Runs `work` off the main thread, then lists again. */
    fun act(work: () -> Unit) {
        busy = true
        problem = null
        scope.launch {
            val r = withContext(Dispatchers.IO) {
                runCatching {
                    work()
                    conn.session?.tmuxSessions()
                }
            }
            busy = false
            r.onSuccess { l ->
                listing = when (l) {
                    is TmuxListing.NoTmux -> Listing.NoTmux
                    is TmuxListing.Sessions -> Listing.Ready(l.list)
                    null -> listing
                }
            }.onFailure { problem = it.message ?: it.toString() }
        }
    }

    LaunchedEffect(status) {
        when (val st = status) {
            SessionStatus.Connected -> {
                val r = withContext(Dispatchers.IO) { runCatching { conn.session?.tmuxSessions() } }
                val l = r.getOrNull()
                when {
                    // Before a terminal: nothing to pick, so open one now.
                    pick && (l is TmuxListing.NoTmux || (l is TmuxListing.Sessions && l.list.isEmpty())) ->
                        open(null)
                    l is TmuxListing.NoTmux -> listing = Listing.NoTmux
                    l is TmuxListing.Sessions -> listing = Listing.Ready(l.list)
                    pick -> open(null)
                    else -> problem = r.exceptionOrNull()?.message ?: "Couldn't list the tmux sessions."
                }
            }
            is SessionStatus.Closed -> {
                // Picking is a convenience: the terminal then says what is wrong itself.
                if (pick) open(null) else problem = st.reason
            }
            SessionStatus.Connecting -> {}
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("tmux on ${host.name}", maxLines = 1, overflow = TextOverflow.Ellipsis) },
                navigationIcon = { IconButton(onClick = back) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") } },
                actions = {
                    if (!pick && listing !is Listing.Loading) {
                        IconButton(enabled = !busy, onClick = { act {} }) { Icon(Icons.Filled.Refresh, "Refresh") }
                    }
                },
            )
        },
        floatingActionButton = {
            if (listing is Listing.Ready) {
                ExtendedFloatingActionButton(
                    onClick = { if (!busy) open(null) },
                    icon = { Icon(Icons.Filled.Add, null) },
                    text = { Text("New session") },
                )
            }
        },
    ) { pad ->
        Column(Modifier.fillMaxSize().padding(pad)) {
            problem?.let {
                Text(it, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp))
            }
            when (val l = listing) {
                Listing.Loading -> if (problem == null) {
                    Row(
                        Modifier.fillMaxWidth().padding(24.dp),
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        CircularProgressIndicator(Modifier.padding(4.dp))
                        Text("Connecting to ${host.name}…")
                    }
                }
                Listing.NoTmux -> Text(
                    "tmux is not installed on ${host.name}.",
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(24.dp),
                )
                is Listing.Ready -> {
                    Text(
                        if (pick) {
                            "tmux sessions are running on ${host.name}. Connect to one, or start a new session."
                        } else if (l.sessions.isEmpty()) {
                            "No tmux sessions are running. New session starts one."
                        } else {
                            "The tmux sessions running on ${host.name}."
                        },
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                    )
                    LazyColumn(
                        contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 96.dp),
                        verticalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        items(l.sessions, key = { it.id }) { s ->
                            SessionCard(
                                s,
                                busy = busy,
                                onConnect = { open(s.name) },
                                onRename = { renaming = s },
                                onEnd = { ending = s },
                            )
                        }
                    }
                }
            }
        }
    }

    prompts.firstOrNull()?.let { p -> PromptDialog(conn, p) }
    renaming?.let { s ->
        var name by remember(s.id) { mutableStateOf(s.name) }
        AlertDialog(
            onDismissRequest = { renaming = null },
            title = { Text("Rename ${s.name}") },
            text = { OutlinedTextField(name, { name = it }, label = { Text("Name") }, singleLine = true) },
            confirmButton = {
                TextButton(enabled = name.isNotBlank(), onClick = {
                    renaming = null
                    act { conn.session?.tmuxRename(s.id, name) }
                }) { Text("Rename") }
            },
            dismissButton = { TextButton(onClick = { renaming = null }) { Text("Cancel") } },
        )
    }
    ending?.let { s ->
        AlertDialog(
            onDismissRequest = { ending = null },
            title = { Text("End the tmux session ${s.name}?") },
            text = { Text("Everything running in it stops.") },
            confirmButton = {
                TextButton(onClick = {
                    ending = null
                    act { conn.session?.tmuxEnd(s.id) }
                }) { Text("End") }
            },
            dismissButton = { TextButton(onClick = { ending = null }) { Text("Cancel") } },
        )
    }
}

@Composable
private fun SessionCard(s: TmuxInfo, busy: Boolean, onConnect: () -> Unit, onRename: () -> Unit, onEnd: () -> Unit) {
    Card(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(s.name, fontFamily = FontFamily.Monospace, fontWeight = FontWeight.SemiBold)
            Text(s.summary, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            if (s.windows.isNotEmpty()) {
                Text(
                    s.windows.joinToString(", "),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            Row(Modifier.padding(top = 6.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Button(enabled = !busy, onClick = onConnect) { Text("Connect") }
                OutlinedButton(enabled = !busy, onClick = onRename) { Text("Rename") }
                OutlinedButton(enabled = !busy, onClick = onEnd) { Text("End") }
            }
        }
    }
}
