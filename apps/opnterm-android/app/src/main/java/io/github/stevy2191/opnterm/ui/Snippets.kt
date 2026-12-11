// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.Sort
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.Search
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Checkbox
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Button
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import io.github.stevy2191.opnterm.Screen
import io.github.stevy2191.opnterm.session.OpenSession
import io.github.stevy2191.opnterm.session.SessionStatus
import uniffi.opnterm_mobile.SnippetInfo
import uniffi.opnterm_mobile.SnippetInput

private const val EMPTY_HINT =
    "No snippets yet. Tap New to save a command you send often. Use {name} for a value you're " +
        "asked for when sending, like  int {port}."

/** The full Snippets screen, from the host list's menu: add, edit, delete. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SnippetsScreen(state: AppState) {
    val all by state.snippets.collectAsStateWithLifecycle()
    val scope by state.scope.collectAsStateWithLifecycle()
    val servers by state.servers.collectAsStateWithLifecycle()
    // The switcher's choice (All, This phone, a server).
    val snippets = all.filter { state.inScope(scope, it.workspaceId, it.synced, servers) }
    val error by state.error.collectAsStateWithLifecycle()
    var query by rememberSaveable { mutableStateOf(state.takeSnippetQuery()) }
    // Saveable (the id, not the record), so an open editor survives Android
    // recreating the activity (a configuration change).
    var editingId by rememberSaveable { mutableStateOf<String?>(null) }
    val editing = editingId?.let { id -> snippets.find { it.id == id } }
    var adding by rememberSaveable { mutableStateOf(false) }
    var deleting by remember { mutableStateOf<SnippetInfo?>(null) }
    val sort by state.snippetSort.collectAsStateWithLifecycle()
    var sorting by remember { mutableStateOf(false) }
    // The folder shown (#109): null every snippet, "" those in no folder.
    var folder by rememberSaveable { mutableStateOf<String?>(null) }
    var picking by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) { state.reloadSnippets() }
    BackHandler { state.go(Screen.Tools) }
    // These, or the ones the server runs on a schedule (#117).
    var scheduled by rememberSaveable { mutableStateOf(false) }
    // One workspace when one is picked (#99), except while searching,
    // which looks across all of them.
    val shownWs = shownWorkspaceNow(state)
    val oneWs = shownWs != null && query.isBlank()
    val inWs = if (oneWs) snippets.filter { it.workspaceId == shownWs } else snippets
    val folders = folderNames(inWs)
    // A folder that is gone (its last snippet moved) shows everything again.
    val folderNow = folder?.takeIf { f -> f.isEmpty() || folders.any { it.equals(f, true) } }
    val listed = if (folderNow == null) inWs else inWs.filter { it.folder.equals(folderNow, true) }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { WorkspaceTitle(state, "Snippets") },
                navigationIcon = {
                    IconButton(onClick = { state.go(Screen.Tools) }) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") }
                },
                actions = {
                    ScopeSwitch(state)
                    if (!scheduled) {
                        Box {
                            IconButton(onClick = { sorting = true }) { Icon(Icons.AutoMirrored.Filled.Sort, "Sort") }
                            DropdownMenu(expanded = sorting, onDismissRequest = { sorting = false }) {
                                listOf("saved" to "Saved order", "name" to "Name").forEach { (key, label) ->
                                    DropdownMenuItem(
                                        text = { Text(label) },
                                        leadingIcon = { if (sort == key) Icon(Icons.Filled.Check, null) },
                                        onClick = { sorting = false; state.setSnippetSort(key) },
                                    )
                                }
                            }
                        }
                        if (folders.isNotEmpty()) {
                            Box {
                                IconButton(onClick = { picking = true }, modifier = Modifier.testTag("snippet-folders")) {
                                    Icon(Icons.Filled.Folder, "Folders")
                                }
                                DropdownMenu(expanded = picking, onDismissRequest = { picking = false }) {
                                    (listOf(null to "All folders", "" to "No folder") + folders.map { it to it }).forEach { (key, label) ->
                                        DropdownMenuItem(
                                            text = { Text(label) },
                                            leadingIcon = { if (folderNow == key) Icon(Icons.Filled.Check, null) },
                                            onClick = { picking = false; folder = key },
                                        )
                                    }
                                }
                            }
                        }
                        IconButton(onClick = { adding = true }) { Icon(Icons.Filled.Add, "New snippet") }
                    }
                },
            )
        },
    ) { pad ->
        Column(Modifier.fillMaxSize().padding(pad)) {
            if (servers.any { it.status == "signed_in" }) {
                SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp)) {
                    listOf(false to "Snippets", true to "Scheduled on the server").forEachIndexed { i, (value, label) ->
                        SegmentedButton(
                            selected = scheduled == value,
                            onClick = { scheduled = value },
                            shape = SegmentedButtonDefaults.itemShape(i, 2),
                        ) { Text(label) }
                    }
                }
            }
            if (scheduled) {
                ScheduledSnippets(state)
                return@Column
            }
            OutlinedTextField(
                value = query,
                onValueChange = { query = it },
                leadingIcon = { Icon(Icons.Filled.Search, null) },
                placeholder = { Text("Search snippets") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp),
            )
            error?.let { Text(it, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(horizontal = 16.dp)) }
            if (folderNow != null) {
                Text(
                    if (folderNow.isEmpty()) "In no folder" else "Folder: $folderNow",
                    style = MaterialTheme.typography.labelLarge,
                    color = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.padding(horizontal = 16.dp),
                )
            }
            if (inWs.isEmpty() && query.isBlank()) {
                // Nothing saved here yet (#109).
                Column(
                    Modifier.fillMaxWidth().padding(32.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Text("No snippets yet", style = MaterialTheme.typography.titleMedium)
                    Text(
                        "Save a command you send often. Use {name} for a value you're asked for when sending, like  int {port}.",
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        textAlign = TextAlign.Center,
                    )
                    Button(onClick = { adding = true }, modifier = Modifier.testTag("create-snippet")) { Text("Create snippet") }
                }
                return@Column
            }
            if (filtered(listed, query).isEmpty() && query.isBlank()) {
                Text("No snippets are in no folder.", color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(24.dp))
            } else if (filtered(listed, query).isEmpty()) {
                Text("No snippet matches \u201c${query.trim()}\u201d.", color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(24.dp))
            }
            Text(
                "Send them from a terminal with the </> button.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(horizontal = 16.dp),
            )
            LazyColumn(contentPadding = PaddingValues(bottom = 88.dp)) {
                // A section per workspace once a server is linked.
                val shown = filtered(listed, query).let { l -> if (sort == "name") l.sortedBy { it.name.lowercase() } else l }
                val byWorkspace = shown.groupBy { it.workspaceId }
                byWorkspace.forEach { (wsId, inWorkspace) ->
                    if (byWorkspace.size > 1 || (inWorkspace.first().synced && !oneWs)) {
                        item(key = "w$wsId") {
                            WorkspaceHeader(inWorkspace.first(), label = AppState.workspaceLabel(inWorkspace.first().workspace, wsId, servers))
                        }
                    }
                    items(inWorkspace, key = { it.id }) { sn ->
                        SnippetRow(
                            sn,
                            showFolder = folderNow == null,
                            onClick = { editingId = sn.id },
                            menu = listOf("Edit" to { editingId = sn.id }, "Delete" to { deleting = sn }),
                            modifier = Modifier.padding(horizontal = 16.dp),
                        )
                        HorizontalDivider(Modifier.padding(horizontal = 16.dp))
                    }
                }
            }
        }
    }
    if (adding || editing != null) {
        SnippetEditor(
            state = state,
            snippet = editing,
            onDismiss = { adding = false; editingId = null },
            onSave = { input -> state.saveSnippet(input) { adding = false; editingId = null } },
        )
    }
    deleting?.let { sn -> DeleteSnippetDialog(sn, onDelete = { state.deleteSnippet(sn.id) }) { deleting = null } }
}

/**
 * The snippet panel that slides in from the right over a terminal: tap a
 * snippet to send it (asking for `{placeholders}` first).
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun BoxScope.SnippetsPanel(state: AppState, current: OpenSession, visible: Boolean, onClose: () -> Unit) {
    val snippets by state.snippets.collectAsStateWithLifecycle()
    val open by state.sessions.sessions.collectAsStateWithLifecycle()
    val error by state.error.collectAsStateWithLifecycle()
    var query by rememberSaveable { mutableStateOf("") }
    var sending by remember { mutableStateOf<SnippetInfo?>(null) }
    // Saveable (the id, not the record), so an open editor survives Android
    // recreating the activity (a configuration change).
    var editingId by rememberSaveable { mutableStateOf<String?>(null) }
    val editing = editingId?.let { id -> snippets.find { it.id == id } }
    var adding by rememberSaveable { mutableStateOf(false) }
    var deleting by remember { mutableStateOf<SnippetInfo?>(null) }
    LaunchedEffect(visible) { if (visible) state.reloadSnippets() }
    if (visible) BackHandler { onClose() }
    val connected = open.filter { it.status.value == SessionStatus.Connected }

    fun send(sn: SnippetInfo) {
        if (sn.placeholders.isEmpty() && connected.count { it.id != current.id } == 0) {
            // Sent now, or once approved when a rule holds it (#110).
            state.sendSnippet(sn, emptyMap(), listOf(current))
            onClose()
        } else {
            sending = sn
        }
    }

    // Dim the terminal behind; a tap outside closes the panel.
    AnimatedVisibility(visible, enter = fadeIn(), exit = fadeOut(), modifier = Modifier.matchParentSize()) {
        Box(
            Modifier
                .fillMaxSize()
                .background(Color.Black.copy(alpha = 0.4f))
                .clickable(interactionSource = remember { MutableInteractionSource() }, indication = null) { onClose() },
        )
    }
    AnimatedVisibility(
        visible,
        enter = slideInHorizontally { it },
        exit = slideOutHorizontally { it },
        modifier = Modifier.align(Alignment.CenterEnd).fillMaxHeight(),
    ) {
        Surface(
            Modifier.fillMaxHeight().widthIn(min = 260.dp, max = 340.dp),
            tonalElevation = 4.dp,
            shadowElevation = 12.dp,
        ) {
            Column(Modifier.padding(horizontal = 14.dp, vertical = 8.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("Snippets", style = MaterialTheme.typography.titleMedium, modifier = Modifier.weight(1f))
                    TextButton(onClick = { adding = true }) {
                        Icon(Icons.Filled.Add, null)
                        Text("New")
                    }
                    IconButton(onClick = onClose) { Icon(Icons.Filled.Close, "Close snippets") }
                }
                if (snippets.size > 6) {
                    OutlinedTextField(
                        value = query,
                        onValueChange = { query = it },
                        leadingIcon = { Icon(Icons.Filled.Search, null) },
                        placeholder = { Text("Search") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp),
                    )
                }
                error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                if (snippets.isEmpty()) {
                    Text(EMPTY_HINT, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(vertical = 12.dp))
                }
                LazyColumn(Modifier.weight(1f)) {
                    // Only the snippets for every host or for this one (#103).
                    val forHost = snippets.filter { it.hostIds.isEmpty() || current.host.id in it.hostIds }
                    val byWorkspace = filtered(forHost, query).groupBy { it.workspaceId }
                    byWorkspace.forEach { (wsId, inWorkspace) ->
                        if (byWorkspace.size > 1 || inWorkspace.first().synced) {
                            item(key = "w$wsId") { WorkspaceHeader(inWorkspace.first(), start = 0.dp) }
                        }
                        items(inWorkspace, key = { it.id }) { sn ->
                            SnippetRow(
                                sn,
                                onClick = { send(sn) },
                                menu = listOf("Send" to { sending = sn }, "Edit" to { editingId = sn.id }, "Delete" to { deleting = sn }),
                            )
                            HorizontalDivider()
                        }
                    }
                }
                TextButton(onClick = { onClose(); state.go(Screen.Snippets) }) { Text("Manage snippets") }
            }
        }
    }

    sending?.let { sn ->
        SendSnippetDialog(
            snippet = sn,
            otherSessions = connected.count { it.id != current.id },
            onDismiss = { sending = null },
            onSend = { values, all ->
                val targets = if (all) connected else listOf(current)
                state.sendSnippet(sn, values, targets)
                sending = null
                onClose()
            },
        )
    }
    if (adding || editing != null) {
        SnippetEditor(
            state = state,
            snippet = editing,
            onDismiss = { adding = false; editingId = null },
            onSave = { input -> state.saveSnippet(input) { adding = false; editingId = null } },
        )
    }
    deleting?.let { sn -> DeleteSnippetDialog(sn, onDelete = { state.deleteSnippet(sn.id) }) { deleting = null } }
}

private fun filtered(list: List<SnippetInfo>, query: String) = list.filter {
    query.isBlank() || it.name.contains(query.trim(), true) || it.body.contains(query.trim(), true) ||
        it.folder.contains(query.trim(), true)
}

/** The folders in use (#109), each once whatever its case, by name. */
internal fun folderNames(list: List<SnippetInfo>): List<String> =
    list.map { it.folder.trim() }.filter { it.isNotEmpty() }.distinctBy { it.lowercase() }.sortedBy { it.lowercase() }

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun SnippetRow(
    sn: SnippetInfo,
    onClick: () -> Unit,
    menu: List<Pair<String, () -> Unit>>,
    modifier: Modifier = Modifier,
    showFolder: Boolean = true,
) {
    var open by remember { mutableStateOf(false) }
    Box(modifier) {
        Column(
            Modifier
                .fillMaxWidth()
                .combinedClickable(onClick = onClick, onLongClick = { open = true })
                .padding(vertical = 10.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(sn.name, modifier = Modifier.weight(1f, fill = false))
                if (showFolder && sn.folder.isNotBlank()) {
                    Text(
                        sn.folder,
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.primary,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            Text(
                sn.body.lineSequence().take(2).joinToString("\n"),
                fontFamily = FontFamily.Monospace,
                fontSize = 12.sp,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
            menu.forEach { (label, action) ->
                DropdownMenuItem(text = { Text(label) }, onClick = { open = false; action() })
            }
        }
    }
}

@Composable
private fun DeleteSnippetDialog(sn: SnippetInfo, onDelete: () -> Unit, onDismiss: () -> Unit) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Delete “${sn.name}”?") },
        confirmButton = { TextButton(onClick = { onDelete(); onDismiss() }) { Text("Delete") } },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}

@Composable
private fun SendSnippetDialog(
    snippet: SnippetInfo,
    otherSessions: Int,
    onDismiss: () -> Unit,
    onSend: (Map<String, String>, Boolean) -> Unit,
) {
    val values = remember(snippet.id) { snippet.placeholders.associateWith { mutableStateOf("") } }
    var all by remember { mutableStateOf(false) }
    val ready = values.values.all { it.value.isNotEmpty() }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(snippet.name) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text(
                    snippet.body,
                    fontFamily = FontFamily.Monospace,
                    fontSize = 12.sp,
                    maxLines = 6,
                    overflow = TextOverflow.Ellipsis,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                values.forEach { (name, v) ->
                    OutlinedTextField(v.value, { v.value = it }, label = { Text(name) }, singleLine = true, modifier = Modifier.fillMaxWidth())
                }
                if (otherSessions > 0) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Checkbox(checked = all, onCheckedChange = { all = it })
                        Text("Also send to the other $otherSessions open session" + if (otherSessions > 1) "s" else "")
                    }
                }
            }
        },
        confirmButton = {
            TextButton(enabled = ready, onClick = { onSend(values.mapValues { it.value.value }, all) }) { Text("Send") }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}

@Composable
private fun WorkspaceHeader(sn: SnippetInfo, start: androidx.compose.ui.unit.Dp = 16.dp, label: String = sn.workspace) {
    Text(
        (label + if (sn.synced) " · synced" else "").uppercase(),
        style = MaterialTheme.typography.labelMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(start = start, top = 16.dp, bottom = 4.dp),
    )
}

/**
 * A new snippet or changes to one. `forHost` (a new one from a host's
 * editor): it starts as only for that host, in its workspace.
 */
@OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)
@Composable
internal fun SnippetEditor(
    state: AppState,
    snippet: SnippetInfo?,
    onDismiss: () -> Unit,
    forHost: ForHost? = null,
    onSave: (SnippetInput) -> Unit,
) {
    var name by rememberSaveable { mutableStateOf(snippet?.name ?: "") }
    var body by rememberSaveable { mutableStateOf(snippet?.body ?: "") }
    val workspaces by state.workspaces.collectAsStateWithLifecycle()
    var workspaceId by rememberSaveable { mutableStateOf(forHost?.workspaceId ?: state.defaultWorkspace()) }
    val allHosts by state.hosts.collectAsStateWithLifecycle()
    var hostIds by rememberSaveable { mutableStateOf(snippet?.hostIds ?: listOfNotNull(forHost?.hostId)) }
    var folder by rememberSaveable { mutableStateOf(snippet?.folder ?: "") }
    val allSnippets by state.snippets.collectAsStateWithLifecycle()
    val ws = snippet?.workspaceId ?: workspaceId ?: workspaces.firstOrNull()?.id
    val wsHosts = allHosts.filter { it.workspaceId == ws }.sortedBy { it.name.lowercase() }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(if (snippet == null) "New snippet" else "Edit snippet") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                // Where a new snippet goes, once a server is linked: a synced
                // workspace's snippets are on the web and the desktop too.
                if (snippet == null && forHost == null && workspaces.size > 1) {
                    Text("Workspace", style = MaterialTheme.typography.labelMedium)
                    val current = workspaces.firstOrNull { it.id == workspaceId } ?: workspaces.first()
                    Picker(
                        current.name + (current.server?.let { " (synced)" } ?: ""),
                        workspaces.map { (it.name + (it.server?.let { " (synced)" } ?: "")) to it.id },
                    ) { workspaceId = it; hostIds = emptyList() }
                }
                OutlinedTextField(name, { name = it }, label = { Text("Name") }, singleLine = true, modifier = Modifier.fillMaxWidth())
                OutlinedTextField(
                    body, { body = it },
                    label = { Text("Commands") },
                    textStyle = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
                    minLines = 4,
                    maxLines = 12,
                    modifier = Modifier.fillMaxWidth(),
                )
                Text(
                    "One command per line; each is sent with Enter. {name} asks for a value when sending; " +
                        "{{name}} sends the braces as typed.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                // Its folder (#109): one in use, or a new name.
                OutlinedTextField(
                    folder, { folder = it },
                    label = { Text("Folder") },
                    placeholder = { Text("None") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth().testTag("snippet-folder"),
                )
                val inUse = folderNames(allSnippets.filter { it.workspaceId == ws })
                if (inUse.isNotEmpty()) {
                    androidx.compose.foundation.layout.FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        inUse.forEach { f ->
                            val on = folder.trim().equals(f, true)
                            androidx.compose.material3.FilterChip(
                                selected = on,
                                onClick = { folder = if (on) "" else f },
                                label = { Text(f) },
                            )
                        }
                    }
                }
                // For hosts (#103): offered only in their terminals.
                Text("For hosts", style = MaterialTheme.typography.labelMedium)
                androidx.compose.foundation.layout.FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    if (hostIds.isEmpty()) {
                        androidx.compose.material3.AssistChip(onClick = {}, label = { Text("Every host") })
                    }
                    hostIds.forEach { id ->
                        androidx.compose.material3.InputChip(
                            selected = true,
                            onClick = { hostIds = hostIds - id },
                            label = { Text(wsHosts.firstOrNull { it.id == id }?.name ?: "a deleted host") },
                            trailingIcon = { Icon(Icons.Filled.Close, "Remove") },
                        )
                    }
                }
                val more = wsHosts.filter { it.id !in hostIds }
                if (more.isNotEmpty()) {
                    Picker("Add a host\u2026", more.map { it.name to it.id }) { hostIds = hostIds + it }
                }
            }
        },
        confirmButton = {
            TextButton(enabled = name.isNotBlank() && body.isNotBlank(), onClick = {
                onSave(
                    SnippetInput(
                        id = snippet?.id,
                        name = name,
                        body = body,
                        workspaceId = if (snippet == null) workspaceId ?: workspaces.firstOrNull()?.id else null,
                        hostIds = hostIds,
                        folder = folder,
                    ),
                )
            }) { Text("Save") }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}
