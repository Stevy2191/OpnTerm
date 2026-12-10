// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ArrowDropDown
import androidx.compose.material.icons.filled.Check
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
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState

/**
 * The workspace Hosts and Snippets show (#99), or null for all of them:
 * the last one picked, while what Home shows still includes it.
 */
@Composable
fun shownWorkspaceNow(state: AppState): String? {
    val servers by state.servers.collectAsStateWithLifecycle()
    val scope by state.scope.collectAsStateWithLifecycle()
    val workspaces by state.workspaces.collectAsStateWithLifecycle()
    val pick by state.workspacePick.collectAsStateWithLifecycle()
    val groups = remember(scope, servers, workspaces) { state.workspaceGroups(scope, servers, workspaces) }
    return state.shownWorkspace(groups, pick)
}

/**
 * A screen's title with the workspace switcher (#99): the screen's name
 * over the shown workspace's, opening a list of every workspace, grouped
 * by where it lives, and "All workspaces". With one workspace, just the
 * screen's name.
 */
@Composable
fun WorkspaceTitle(state: AppState, title: String) {
    val servers by state.servers.collectAsStateWithLifecycle()
    val scope by state.scope.collectAsStateWithLifecycle()
    val workspaces by state.workspaces.collectAsStateWithLifecycle()
    val pick by state.workspacePick.collectAsStateWithLifecycle()
    val groups = remember(scope, servers, workspaces) { state.workspaceGroups(scope, servers, workspaces) }
    if (groups.sumOf { it.workspaces.size } < 2) {
        Text(title)
        return
    }
    val shown = state.shownWorkspace(groups, pick)
    val name = groups.flatMap { it.workspaces }.firstOrNull { it.id == shown }?.name ?: "All workspaces"
    var open by remember { mutableStateOf(false) }
    Box {
        Row(
            Modifier.clickable { open = true }.testTag("workspace"),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column(Modifier.widthIn(max = 200.dp)) {
                Text(title, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                Text(name, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            Icon(Icons.Filled.ArrowDropDown, "Pick a workspace")
        }
        DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
            DropdownMenuItem(
                text = { Text("All workspaces") },
                leadingIcon = { Mark(shown == null) },
                onClick = { open = false; state.setWorkspacePick(null) },
            )
            for (g in groups) {
                HorizontalDivider()
                if (groups.size > 1) {
                    Text(
                        g.title,
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.primary,
                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp),
                    )
                }
                for (w in g.workspaces) {
                    DropdownMenuItem(
                        text = { Text(w.name) },
                        leadingIcon = { Mark(shown == w.id) },
                        onClick = { open = false; state.setWorkspacePick(w.id) },
                    )
                }
            }
        }
    }
}

/** A check beside the shown choice; the same space beside the others. */
@Composable
private fun Mark(on: Boolean) {
    if (on) Icon(Icons.Filled.Check, "Shown") else Spacer(Modifier.size(24.dp))
}
