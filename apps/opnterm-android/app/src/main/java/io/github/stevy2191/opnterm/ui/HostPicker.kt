// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Search
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import io.github.stevy2191.opnterm.session.SessionStatus
import uniffi.opnterm_mobile.HostInfo

/** Whether the host has the tool `feature` turned on in its editor (#103). */
fun HostInfo.hasFeature(feature: String): Boolean =
    protocol == "ssh" && about.features.any { it.key == feature && it.on }

/**
 * The hosts a tool can be opened on (#109): those with `feature` on, in
 * the account Home shows and the workspace picked (#99), matching `query`
 * by name or address.
 */
@Composable
fun pickableHosts(state: AppState, feature: String, query: String): List<HostInfo> {
    val hosts by state.hosts.collectAsStateWithLifecycle()
    val servers by state.servers.collectAsStateWithLifecycle()
    val scope by state.scope.collectAsStateWithLifecycle()
    val shownWs = shownWorkspaceNow(state)
    val q = query.trim()
    return hosts
        .filter { h ->
            h.hasFeature(feature) &&
                state.inScope(scope, h.workspaceId, h.synced, servers) &&
                (shownWs == null || h.workspaceId == shownWs)
        }
        .filter { h ->
            q.isEmpty() || h.name.contains(q, ignoreCase = true) || h.address.contains(q, ignoreCase = true)
        }
        .sortedBy { it.name.lowercase() }
}

/** `user@address`, or the address when it has no user name. */
fun HostInfo.userAtAddress(): String = username?.takeIf { it.isNotBlank() }?.let { "$it@$address" } ?: address

/**
 * "Pick a host" (#109): a search field, then the hosts that can use the
 * tool, those with an open session marked. Picking one calls `onPick`; the
 * tool connects first when it needs to.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun HostPickerSheet(state: AppState, tool: String, feature: String, onDismiss: () -> Unit, onPick: (HostInfo) -> Unit) {
    var query by rememberSaveable { mutableStateOf("") }
    val open by state.sessions.sessions.collectAsStateWithLifecycle()
    val connected = open.filter { it.status.value == SessionStatus.Connected }.map { it.host.id }.toSet()
    val all = pickableHosts(state, feature, "")
    val shown = pickableHosts(state, feature, query)
    ModalBottomSheet(onDismissRequest = onDismiss, modifier = Modifier.testTag("host-picker")) {
        Column(Modifier.padding(horizontal = 16.dp).padding(bottom = 16.dp)) {
            Text("Pick a host", style = MaterialTheme.typography.titleLarge)
            Text(tool, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            if (all.isEmpty()) {
                Text(
                    "No hosts can use this. Turn it on for a host in the host editor.",
                    modifier = Modifier.padding(vertical = 24.dp),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                return@Column
            }
            OutlinedTextField(
                value = query,
                onValueChange = { query = it },
                placeholder = { Text("Search hosts") },
                leadingIcon = { Icon(Icons.Filled.Search, null) },
                singleLine = true,
                modifier = Modifier.fillMaxWidth().padding(vertical = 8.dp).testTag("host-picker-search"),
            )
            if (shown.isEmpty()) {
                Text(
                    "No host matches “${query.trim()}”.",
                    modifier = Modifier.padding(vertical = 16.dp),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            LazyColumn(Modifier.heightIn(max = 480.dp)) {
                items(shown, key = { it.id }) { h ->
                    ListItem(
                        headlineContent = { Text(h.name) },
                        supportingContent = { Text(h.userAtAddress()) },
                        trailingContent = if (h.id in connected) {
                            { Text("Session open", style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.primary) }
                        } else {
                            null
                        },
                        modifier = Modifier.clickable { onPick(h) },
                    )
                }
            }
        }
    }
}
