// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Code
import androidx.compose.material.icons.filled.Search
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import io.github.stevy2191.opnterm.Screen
import io.github.stevy2191.opnterm.session.SessionStatus

/** Whether every word of `query` is in one of `fields` (case ignored). */
internal fun matches(query: String, vararg fields: String?): Boolean {
    val words = query.trim().split(Regex("\\s+")).filter { it.isNotEmpty() }
    return words.isNotEmpty() && words.all { w -> fields.any { it?.contains(w, ignoreCase = true) == true } }
}

/**
 * Search: open sessions, hosts (name, address, user, folder) and snippets
 * (name, commands) of what the switcher shows. A session shows it, a host
 * connects, a snippet opens Snippets filtered to it.
 */
@Composable
fun SearchScreen(state: AppState) {
    val hosts by state.hosts.collectAsStateWithLifecycle()
    val snippets by state.snippets.collectAsStateWithLifecycle()
    val open by state.sessions.sessions.collectAsStateWithLifecycle()
    val servers by state.servers.collectAsStateWithLifecycle()
    val scope by state.scope.collectAsStateWithLifecycle()
    val pinned by state.pinned.collectAsStateWithLifecycle()
    var query by rememberSaveable { mutableStateOf("") }
    val focus = remember { FocusRequester() }
    BackHandler { state.go(Screen.Home) }
    LaunchedEffect(Unit) {
        state.reloadHosts()
        state.reloadSnippets()
        runCatching { focus.requestFocus() }
    }
    val sessionHits = open.filter { matches(query, it.host.name, it.host.address) }
    val hostHits = hosts.filter {
        state.inScope(scope, it.workspaceId, it.synced, servers) &&
            matches(query, it.name, it.address, it.username, it.folder)
    }
    val snippetHits = snippets.filter {
        state.inScope(scope, it.workspaceId, it.synced, servers) && matches(query, it.name, it.body)
    }
    val connected = open.filter { it.status.value == SessionStatus.Connected }.map { it.host.id }.toSet()

    Column(Modifier.fillMaxSize()) {
        OutlinedTextField(
            value = query,
            onValueChange = { query = it },
            leadingIcon = {
                IconButton(onClick = { state.go(Screen.Home) }) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") }
            },
            placeholder = { Text("Search hosts, sessions, snippets") },
            singleLine = true,
            modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 10.dp).focusRequester(focus).testTag("search"),
        )
        LazyColumn(Modifier.fillMaxSize()) {
            if (query.isBlank()) {
                item {
                    Column(Modifier.fillMaxWidth().padding(32.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                        Icon(Icons.Filled.Search, null, tint = MaterialTheme.colorScheme.onSurfaceVariant)
                        Text(
                            "Type a name, an address, a user or a command.",
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.padding(top = 8.dp),
                        )
                    }
                }
            } else if (sessionHits.isEmpty() && hostHits.isEmpty() && snippetHits.isEmpty()) {
                item {
                    Text("Nothing matches “${query.trim()}”.", color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(24.dp))
                }
            }
            if (sessionHits.isNotEmpty()) {
                item { Section("Open sessions") }
                items(sessionHits, key = { "s${it.id}" }) { s -> SessionCard(state, s) }
            }
            if (hostHits.isNotEmpty()) {
                item { Section("Hosts") }
                items(hostHits, key = { "h${it.id}" }) { h ->
                    HostRow(
                        h,
                        connected = h.id in connected,
                        onOpen = { state.connect(h) },
                        onTmux = { state.go(Screen.Tmux(h.id, pick = false)) },
                        pinned = h.id in pinned,
                        onPin = { state.setPinned(h.id, h.id !in pinned) },
                        onEdit = { state.go(Screen.Hosts) },
                        onDelete = { state.go(Screen.Hosts) },
                    )
                }
            }
            if (snippetHits.isNotEmpty()) {
                item { Section("Snippets") }
                items(snippetHits, key = { "n${it.id}" }) { sn ->
                    ListItem(
                        leadingContent = { Icon(Icons.Filled.Code, null) },
                        headlineContent = { Text(sn.name) },
                        supportingContent = { Text(sn.body.lineSequence().first(), maxLines = 1, overflow = TextOverflow.Ellipsis) },
                        modifier = Modifier.clickable { state.openSnippets(sn.name) },
                    )
                }
            }
        }
    }
}
