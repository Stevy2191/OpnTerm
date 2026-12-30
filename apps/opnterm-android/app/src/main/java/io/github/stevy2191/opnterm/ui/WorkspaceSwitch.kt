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
import io.github.stevy2191.opnterm.Screen
import uniffi.opnterm_mobile.WorkspaceMenuKind
import uniffi.opnterm_mobile.workspaceMenu

/**
 * The workspace Hosts and Snippets show (#99): the last one picked, while
 * the switcher still offers it, else the first the menu lists (the phone's
 * own). One workspace is open at a time; null only when there is none.
 */
@Composable
fun shownWorkspaceNow(state: AppState): String? {
    val servers by state.servers.collectAsStateWithLifecycle()
    val scope by state.scope.collectAsStateWithLifecycle()
    val workspaces by state.workspaces.collectAsStateWithLifecycle()
    val pick by state.workspacePick.collectAsStateWithLifecycle()
    return remember(scope, servers, workspaces, pick) {
        val groups = state.workspaceGroups(scope, servers, workspaces)
        state.shownWorkspace(groups, pick) ?: workspaceMenu(groups.flatMap { it.workspaces }).firstNotNullOfOrNull { it.workspaceId }
    }
}

/**
 * A screen's title with the workspace switcher: the screen's name over
 * the open workspace's, opening the core's menu (`workspace_menu`): this
 * phone's own workspace first, then the others, then "+ New workspace"
 * and "Manage\u2026" (which open the Servers screen, where workspaces are
 * linked and unlinked).
 */
@Composable
fun WorkspaceTitle(state: AppState, title: String) {
    val servers by state.servers.collectAsStateWithLifecycle()
    val workspaces by state.workspaces.collectAsStateWithLifecycle()
    val shown = shownWorkspaceNow(state)
    // Every workspace, whatever Home shows: this is the screen's only picker.
    val menu = remember(servers, workspaces) {
        workspaceMenu(state.workspaceGroups(AppState.SCOPE_ALL, servers, workspaces).flatMap { it.workspaces })
    }
    val name = workspaces.firstOrNull { it.id == shown }?.name
    if (name == null) {
        Text(title, maxLines = 1, overflow = TextOverflow.Ellipsis)
        return
    }
    var open by remember { mutableStateOf(false) }
    Box {
        Row(
            Modifier.clickable { open = true }.testTag("workspace"),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            // Takes what the arrow leaves, so a long name never pushes it out.
            Column(Modifier.weight(1f, fill = false).widthIn(max = 200.dp)) {
                Text(title, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(name, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            Icon(Icons.Filled.ArrowDropDown, "Pick a workspace")
        }
        DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
            for (entry in menu) {
                when (entry.kind) {
                    WorkspaceMenuKind.NEW_WORKSPACE -> {
                        HorizontalDivider()
                        DropdownMenuItem(text = { Text(entry.label) }, onClick = { open = false; state.go(Screen.Servers) })
                    }
                    WorkspaceMenuKind.MANAGE -> DropdownMenuItem(text = { Text(entry.label) }, onClick = { open = false; state.go(Screen.Servers) })
                    else -> DropdownMenuItem(
                        text = { Text(if (entry.kind == WorkspaceMenuKind.LOCAL) "${entry.label} \u00b7 ${workspaces.firstOrNull { it.id == entry.workspaceId }?.name ?: ""}" else AppState.workspaceLabel(entry.label, entry.workspaceId ?: "", servers)) },
                        leadingIcon = { Mark(shown == entry.workspaceId) },
                        onClick = { open = false; state.setWorkspacePick(entry.workspaceId) },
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
