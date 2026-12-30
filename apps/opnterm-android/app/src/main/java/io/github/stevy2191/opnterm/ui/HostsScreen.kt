// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.material.icons.automirrored.filled.DriveFileMove
import androidx.compose.material.icons.automirrored.filled.Sort
import androidx.compose.material.icons.filled.Bolt
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.FilterList
import androidx.compose.material.icons.filled.Notifications
import androidx.compose.material.icons.filled.PushPin
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.Tune
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.FilterChip
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.Terminal
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Card
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FloatingActionButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.RadioButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.ExtendedFloatingActionButton
import androidx.compose.material3.Button
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.filled.ChevronRight
import androidx.compose.material.icons.filled.ExpandMore
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import io.github.stevy2191.opnterm.BuildConfig
import io.github.stevy2191.opnterm.update.UpdateState
import io.github.stevy2191.opnterm.Screen
import io.github.stevy2191.opnterm.session.SessionStatus
import uniffi.opnterm_mobile.HostInfo
import uniffi.opnterm_mobile.HostInput
import uniffi.opnterm_mobile.NetworkChoice
import uniffi.opnterm_mobile.NetworkPick
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)
@Composable
fun HostsScreen(state: AppState) {
    val hosts by state.hosts.collectAsStateWithLifecycle()
    val folders by state.folders.collectAsStateWithLifecycle()
    val open by state.sessions.sessions.collectAsStateWithLifecycle()
    val error by state.error.collectAsStateWithLifecycle()
    var query by rememberSaveable { mutableStateOf("") }
    // Saveable (the id, not the record), so an open editor survives Android
    // recreating the activity (a configuration change).
    var editingId by rememberSaveable { mutableStateOf<String?>(null) }
    val editing = editingId?.let { id -> hosts.find { it.id == id } }
    var adding by rememberSaveable { mutableStateOf(false) }
    // A server notification's link (#111): open that host.
    val openHost by state.openHost.collectAsStateWithLifecycle()
    LaunchedEffect(openHost, hosts) {
        val id = openHost ?: return@LaunchedEffect
        if (hosts.isEmpty()) return@LaunchedEffect
        if (hosts.any { it.id == id }) editingId = id
        state.takeOpenHost()
    }
    var deleting by remember { mutableStateOf<List<HostInfo>>(emptyList()) }
    // The host whose sharing (or its end) is shown.
    var sharing by remember { mutableStateOf<HostInfo?>(null) }
    var collapsed by rememberSaveable { mutableStateOf(setOf<String>()) }
    val pinned by state.pinned.collectAsStateWithLifecycle()
    val scope by state.scope.collectAsStateWithLifecycle()
    val servers by state.servers.collectAsStateWithLifecycle()
    val statuses by state.hostStatus.collectAsStateWithLifecycle()
    val parts by state.rowParts.collectAsStateWithLifecycle()
    val sort by state.hostSort.collectAsStateWithLifecycle()
    val lastConnected by state.lastConnected.collectAsStateWithLifecycle()
    val cards by state.serverCards.collectAsStateWithLifecycle()
    var filter by remember { mutableStateOf(HostFilter()) }
    var menu by remember { mutableStateOf(false) }
    var showFilter by remember { mutableStateOf(false) }
    var showSort by remember { mutableStateOf(false) }
    var customizing by remember { mutableStateOf(false) }
    var showAlerts by remember { mutableStateOf(false) }
    var quick by remember { mutableStateOf(false) }
    // Select hosts: the chosen ids; Reorder hosts: arrows on each row.
    var selecting by rememberSaveable { mutableStateOf(false) }
    var selected by rememberSaveable { mutableStateOf(setOf<String>()) }
    var reordering by rememberSaveable { mutableStateOf(false) }
    var moving by remember { mutableStateOf(false) }
    // A folder's editor, and the one of the chosen hosts together.
    var editingFolder by rememberSaveable { mutableStateOf<String?>(null) }
    var editingMany by rememberSaveable { mutableStateOf(false) }
    // The server's view of each host, kept fresh while the list shows.
    LaunchedEffect(servers.map { it.id to it.status }) {
        while (true) {
            state.reloadHostStatus()
            state.reloadServerCards()
            kotlinx.coroutines.delay(60_000)
        }
    }
    val alerts = servers.filter { scope == AppState.SCOPE_ALL || scope == it.id }.mapNotNull { cards[it.id] }.flatMap { it.alerts }
    // One workspace when one is picked (#99), except while filtering,
    // which looks across all of them.
    val shownWs = shownWorkspaceNow(state)
    val oneWs = shownWs != null && query.isBlank()
    val inScope = hosts.filter { h -> !oneWs || h.workspaceId == shownWs }
    val workspaces by state.workspaces.collectAsStateWithLifecycle()
    val several = inScope.map { it.workspaceId }.distinct().size > 1
    val rows = buildHostRows(
        inScope, folders, query, filter, sort, pinned, statuses, lastConnected, collapsed,
    ) { h -> if (several || (h.synced && !oneWs)) AppState.workspaceLabel(h.workspace, h.workspaceId, servers) else null }
    val chosen = hosts.filter { it.id in selected }
    fun endSelect() {
        selecting = false
        selected = emptySet()
    }

    androidx.activity.compose.BackHandler {
        when {
            selecting -> endSelect()
            reordering -> reordering = false
            else -> state.go(Screen.Home)
        }
    }
    Scaffold(
        topBar = {
            if (selecting) {
                TopAppBar(
                    navigationIcon = { IconButton(onClick = { endSelect() }) { Icon(Icons.Filled.Close, "Stop selecting") } },
                    title = { Text("${selected.size} selected") },
                    actions = {
                        IconButton(enabled = chosen.any { it.canConnect }, onClick = {
                            chosen.filter { it.canConnect }.forEach { state.connect(it) }
                            endSelect()
                        }) { Icon(Icons.Filled.Terminal, "Connect") }
                        IconButton(enabled = chosen.isNotEmpty(), onClick = { moving = true }) { Icon(Icons.AutoMirrored.Filled.DriveFileMove, "Move to a folder or workspace") }
                        IconButton(enabled = chosen.isNotEmpty(), onClick = {
                            val on = chosen.any { it.id !in pinned }
                            chosen.forEach { state.setPinned(it.id, on) }
                        }) { Icon(Icons.Filled.PushPin, "Pin or unpin") }
                        IconButton(enabled = chosen.isNotEmpty(), onClick = {
                            if (chosen.size == 1) { editingId = chosen[0].id; endSelect() } else editingMany = true
                        }) { Icon(Icons.Filled.Edit, "Edit the chosen hosts") }
                        IconButton(enabled = chosen.isNotEmpty(), onClick = { deleting = chosen }) { Icon(Icons.Filled.Delete, "Delete") }
                    },
                )
            } else {
                TopAppBar(
                    title = { if (reordering) Text("Reorder hosts") else WorkspaceTitle(state, "Hosts") },
                    navigationIcon = {
                        if (reordering) IconButton(onClick = { reordering = false }) { Icon(Icons.Filled.Check, "Done reordering") }
                    },
                    actions = {
                        if (cards.isNotEmpty()) {
                            IconButton(onClick = { showAlerts = true }) {
                                BadgedBox(badge = { if (alerts.isNotEmpty()) Badge { Text("${alerts.size}") } }) {
                                    Icon(Icons.Filled.Notifications, "Notifications")
                                }
                            }
                        }
                        IconButton(onClick = { state.go(Screen.Search) }) { Icon(Icons.Filled.Search, "Search") }
                        IconButton(onClick = { quick = true }) { Icon(Icons.Filled.Bolt, "Quick connect") }
                        IconButton(onClick = { adding = true }) { Icon(Icons.Filled.Add, "New host") }
                        Box {
                            IconButton(onClick = { menu = true }) { Icon(Icons.Filled.MoreVert, "More") }
                            DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                                DropdownMenuItem(text = { Text("Select hosts") }, onClick = { menu = false; reordering = false; selecting = true })
                                DropdownMenuItem(text = { Text("Reorder hosts") }, onClick = {
                                    menu = false
                                    selecting = false
                                    reordering = true
                                    // The user's own order is what moves.
                                    state.setHostSort("custom")
                                })
                                DropdownMenuItem(text = { Text("Customize list") }, onClick = { menu = false; customizing = true })
                                DropdownMenuItem(text = { Text("Credentials") }, onClick = { menu = false; state.go(Screen.Credentials) })
                                DropdownMenuItem(text = { Text("Refresh") }, onClick = {
                                    menu = false
                                    state.reloadHosts()
                                    state.reloadHostStatus()
                                    state.syncNow()
                                })
                                DropdownMenuItem(text = { Text("Lock") }, onClick = { menu = false; state.lock() })
                            }
                        }
                    },
                )
            }
        },
    ) { pad ->
        LazyColumn(Modifier.fillMaxSize().padding(pad), contentPadding = PaddingValues(bottom = 88.dp)) {
            item {
                Row(
                    Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    OutlinedTextField(
                        value = query,
                        onValueChange = { query = it },
                        leadingIcon = { Icon(Icons.Filled.FilterList, null) },
                        placeholder = { Text("Filter hosts, or #tag") },
                        singleLine = true,
                        shape = RoundedCornerShape(28.dp),
                        modifier = Modifier.weight(1f),
                    )
                    IconButton(onClick = { showFilter = true }) {
                        BadgedBox(badge = { if (filter.active) Badge { Text("${filter.count}") } }) {
                            Icon(Icons.Filled.Tune, "Filter")
                        }
                    }
                    IconButton(onClick = { showSort = true }) { Icon(Icons.AutoMirrored.Filled.Sort, "Sort") }
                }
            }
            error?.let { item { Text(it, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(16.dp)) } }
            if (hosts.isEmpty()) {
                item {
                    Column(
                        Modifier.fillMaxWidth().padding(horizontal = 32.dp, vertical = 56.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        AppMark(64.dp)
                        Text("Add your first host", style = MaterialTheme.typography.titleLarge)
                        Text(
                            "Save a server, switch or router once and connect with a tap. Passwords stay encrypted in your vault.",
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            textAlign = androidx.compose.ui.text.style.TextAlign.Center,
                        )
                        Button(onClick = { adding = true }) {
                            Icon(Icons.Filled.Add, null)
                            Spacer(Modifier.width(6.dp))
                            Text("New host")
                        }
                    }
                }
            } else if (rows.isEmpty() && query.isBlank() && !filter.active) {
                item {
                    EmptyWorkspace(
                        name = workspaces.firstOrNull { it.id == shownWs }?.name,
                        others = otherWorkspaces(hosts, shownWs) { AppState.workspaceLabel(it.workspace, it.workspaceId, servers) },
                        onShow = { state.setWorkspacePick(it) },
                        onNew = { adding = true },
                    )
                }
            } else if (rows.isEmpty()) {
                item {
                    Column(Modifier.fillMaxWidth().padding(32.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                        Text("No host matches.", color = MaterialTheme.colorScheme.onSurfaceVariant)
                        if (filter.active) TextButton(onClick = { filter = HostFilter() }) { Text("Clear the filter") }
                    }
                }
            }
            val connectedHosts = open.filter { it.status.value == SessionStatus.Connected }.map { it.host.id }.toSet()
            items(rows, key = { it.key }) { row ->
                when (row) {
                    is ListRow.Workspace -> Section(row.label)
                    is ListRow.Folder -> FolderRow(row, onEdit = { editingFolder = row.id }) {
                        collapsed = if (row.key in collapsed) collapsed - row.key else collapsed + row.key
                    }
                    is ListRow.Host -> {
                        val h = row.host
                        HostRow(
                            h,
                            connected = h.id in connectedHosts,
                            onOpen = { state.connect(h) },
                            onTmux = { state.go(Screen.Tmux(h.id, pick = false)) },
                            pinned = h.id in pinned,
                            onPin = { state.setPinned(h.id, h.id !in pinned) },
                            onEdit = { editingId = h.id },
                            onDelete = { deleting = listOf(h) },
                            parts = parts,
                            status = statusOf(h, statuses),
                            depth = row.depth,
                            children = row.children,
                            collapsed = row.collapsed,
                            onToggle = { collapsed = if (row.key in collapsed) collapsed - row.key else collapsed + row.key },
                            onFeature = { f ->
                                when (f) {
                                    "terminal" -> state.connect(h)
                                    "files" -> state.openFiles(h)
                                    "tmux" -> state.go(Screen.Tmux(h.id, pick = false))
                                    "services" -> state.go(Screen.Services(h.id))
                                    "docker" -> state.go(Screen.Docker(h.id))
                                    "metrics" -> state.go(Screen.Metrics(h.id))
                                    "tunnels" -> state.go(Screen.Tunnels(h.id))
                                    else -> editingId = h.id
                                }
                            },
                            onMove = { selected = setOf(h.id); selecting = true; moving = true },
                            onNew = { adding = true },
                            onShare = { sharing = h },
                            selecting = selecting,
                            selected = h.id in selected,
                            onSelect = { selected = if (h.id in selected) selected - h.id else selected + h.id },
                            reorder = if (!reordering) null else Pair(
                                row.before?.let { _ -> { state.reorderHost(h.id, row.beforeThat) } },
                                row.after?.let { a -> { state.reorderHost(h.id, a) } },
                            ),
                        )
                    }
                }
            }
        }
    }

    if (adding || editing != null) {
        HostEditor(
            state = state,
            host = editing,
            onDismiss = { adding = false; editingId = null },
            onSave = { input, pin ->
                state.saveHost(input) { id ->
                    if (pin != (id in pinned)) state.setPinned(id, pin)
                    adding = false
                    editingId = null
                }
            },
        )
    }
    sharing?.let { h ->
        if (h.guest) LeaveHostDialog(state, h) { sharing = null } else ShareHostDialog(state, h) { sharing = null }
    }
    if (deleting.isNotEmpty()) {
        val list = deleting
        AlertDialog(
            onDismissRequest = { deleting = emptyList() },
            title = { Text(if (list.size == 1) "Delete ${list[0].name}?" else "Delete ${list.size} hosts?") },
            text = { Text(if (list.size == 1) "Its saved password is deleted too." else "Their saved passwords are deleted too.") },
            confirmButton = {
                TextButton(onClick = {
                    list.forEach { state.deleteHost(it.id) }
                    deleting = emptyList()
                    endSelect()
                }) { Text("Delete") }
            },
            dismissButton = { TextButton(onClick = { deleting = emptyList() }) { Text("Cancel") } },
        )
    }
    if (showAlerts) AlertsDialog(alerts) { showAlerts = false }
    if (showFilter) {
        HostFilterDialog(inScope, filter, { filter = it }) { showFilter = false }
    }
    if (showSort) {
        AlertDialog(
            onDismissRequest = { showSort = false },
            title = { Text("Sort hosts") },
            text = {
                Column {
                    listOf("name" to "Name", "address" to "Address", "last" to "Last connected", "custom" to "My order").forEach { (v, l) ->
                        Row(
                            Modifier.fillMaxWidth().clickable { state.setHostSort(v); showSort = false }.padding(vertical = 4.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            RadioButton(selected = sort == v, onClick = { state.setHostSort(v); showSort = false })
                            Text(l)
                        }
                    }
                    Text(
                        "Pinned hosts come first. My order is the order on the desktop; Reorder hosts changes it.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            },
            confirmButton = { TextButton(onClick = { showSort = false }) { Text("Close") } },
        )
    }
    if (customizing) {
        AlertDialog(
            onDismissRequest = { customizing = false },
            title = { Text("Customize list") },
            text = {
                Column {
                    Text("What each host row shows.", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    AppState.ROW_PARTS.forEach { (key, label) ->
                        Row(
                            Modifier.fillMaxWidth().clickable { state.setRowPart(key, key !in parts) }.padding(vertical = 2.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(label, modifier = Modifier.weight(1f))
                            Switch(checked = key in parts, onCheckedChange = { state.setRowPart(key, it) })
                        }
                    }
                }
            },
            confirmButton = { TextButton(onClick = { customizing = false }) { Text("Done") } },
        )
    }
    if (moving) {
        MoveHostsDialog(state, chosen, folders, onDismiss = { moving = false }) { ws, folder ->
            state.moveHosts(chosen.map { it.id }, ws, folder) { moving = false; endSelect() }
        }
    }
    if (editingFolder != null || editingMany) {
        SharedEditor(state, editingFolder, if (editingFolder == null) chosen.map { it.id } else emptyList()) {
            if (editingMany) endSelect()
            editingFolder = null
            editingMany = false
        }
    }
    if (quick) QuickConnectSheet(state) { quick = false }
}

/** The shown workspace has no hosts: says so, and offers those that have some. */
@Composable
private fun EmptyWorkspace(name: String?, others: List<WorkspaceHosts>, onShow: (String) -> Unit, onNew: () -> Unit) {
    Column(
        Modifier.fillMaxWidth().padding(horizontal = 32.dp, vertical = 40.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text(
            if (name == null) "No hosts here yet" else "No hosts in $name yet",
            style = MaterialTheme.typography.titleMedium,
            textAlign = androidx.compose.ui.text.style.TextAlign.Center,
        )
        if (others.isNotEmpty()) {
            Text("Your hosts are in another workspace:", color = MaterialTheme.colorScheme.onSurfaceVariant)
            for (w in others) {
                Button(onClick = { onShow(w.id) }) {
                    Text("Show ${w.label} (${w.count})", maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
        }
        TextButton(onClick = onNew) { Text("New host") }
    }
}

/** Filter by tag, protocol, the server's status and pinned. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun HostFilterDialog(hosts: List<HostInfo>, filter: HostFilter, onChange: (HostFilter) -> Unit, onDismiss: () -> Unit) {
    val tags = hosts.flatMap { it.about.tags }.distinct().sortedBy { it.lowercase() }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Filter hosts") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                if (tags.isNotEmpty()) {
                    Text("Tags", style = MaterialTheme.typography.labelMedium)
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        tags.forEach { t ->
                            FilterChip(
                                selected = t in filter.tags,
                                onClick = { onChange(filter.copy(tags = if (t in filter.tags) filter.tags - t else filter.tags + t)) },
                                label = { Text("#$t") },
                            )
                        }
                    }
                }
                Text("Protocol", style = MaterialTheme.typography.labelMedium)
                FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    listOf("ssh" to "SSH", "telnet" to "Telnet").forEach { (v, l) ->
                        FilterChip(
                            selected = v in filter.protocols,
                            onClick = { onChange(filter.copy(protocols = if (v in filter.protocols) filter.protocols - v else filter.protocols + v)) },
                            label = { Text(l) },
                        )
                    }
                }
                Text("Status (from the server's monitoring)", style = MaterialTheme.typography.labelMedium)
                FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    listOf("up" to "Up", "down" to "Down", "unchecked" to "Not checked").forEach { (v, l) ->
                        FilterChip(
                            selected = v in filter.status,
                            onClick = { onChange(filter.copy(status = if (v in filter.status) filter.status - v else filter.status + v)) },
                            label = { Text(l) },
                        )
                    }
                }
                FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    FilterChip(selected = filter.pinned, onClick = { onChange(filter.copy(pinned = !filter.pinned)) }, label = { Text("Pinned") })
                }
            }
        },
        confirmButton = { TextButton(onClick = onDismiss) { Text("Done") } },
        dismissButton = { if (filter.active) TextButton(onClick = { onChange(HostFilter()) }) { Text("Clear") } },
    )
}

/** Move the chosen hosts to a folder of a workspace (another workspace takes what they need along). */
@Composable
private fun MoveHostsDialog(
    state: AppState,
    chosen: List<HostInfo>,
    folders: List<uniffi.opnterm_mobile.FolderInfo>,
    onDismiss: () -> Unit,
    onMove: (String, String?) -> Unit,
) {
    val allWorkspaces by state.workspaces.collectAsStateWithLifecycle()
    val workspaces = allWorkspaces.filter { it.canEdit }
    var ws by remember { mutableStateOf(chosen.firstOrNull()?.workspaceId ?: workspaces.firstOrNull()?.id ?: "") }
    var folder by remember { mutableStateOf<String?>(null) }
    val inWs = folders.filter { it.workspaceId == ws }.sortedBy { it.path.lowercase() }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(if (chosen.size == 1) "Move ${chosen[0].name}" else "Move ${chosen.size} hosts") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                if (workspaces.size > 1) {
                    Text("Workspace", style = MaterialTheme.typography.labelMedium)
                    Picker(
                        workspaces.firstOrNull { it.id == ws }?.name ?: "Choose",
                        workspaces.map { it.name + (it.server?.let { " (synced)" } ?: "") to it.id },
                    ) { ws = it; folder = null }
                }
                Text("Folder", style = MaterialTheme.typography.labelMedium)
                Picker(
                    inWs.firstOrNull { it.id == folder }?.path ?: "Top of the workspace",
                    listOf<Pair<String, String?>>("Top of the workspace" to null) + inWs.map { it.path to it.id },
                ) { folder = it }
                if (chosen.any { it.workspaceId != ws }) {
                    Text(
                        "Hosts going to another workspace take their credentials, host keys and networks along, and are deleted here.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        },
        confirmButton = { TextButton(enabled = ws.isNotEmpty(), onClick = { onMove(ws, folder) }) { Text("Move") } },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}

@Composable
internal fun Section(title: String) {
    Text(
        title.uppercase(),
        style = MaterialTheme.typography.labelMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(start = 16.dp, top = 16.dp, bottom = 4.dp),
    )
}

@Composable
internal fun UpdateBanner(state: AppState, update: UpdateState) {
    val (title, sub) = when (update) {
        is UpdateState.Available -> "OpnTerm ${update.update.version} is available" to "Tap Update; Android asks you to confirm the install."
        is UpdateState.Downloading -> "Downloading ${update.update.version}… ${update.percent}%" to null
        is UpdateState.Failed -> update.message to null
        UpdateState.UpToDate -> "OpnTerm is up to date" to null
        UpdateState.Checking -> "Checking for updates…" to null
        UpdateState.Idle -> return
    }
    Card(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp)) {
        Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(title, style = MaterialTheme.typography.titleSmall)
            sub?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
            if (update is UpdateState.Downloading) {
                LinearProgressIndicator(progress = { update.percent / 100f }, modifier = Modifier.fillMaxWidth())
            }
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (update is UpdateState.Available) {
                    TextButton(onClick = { state.installUpdate(update.update) }) { Text("Update") }
                }
                if (update !is UpdateState.Downloading && update !is UpdateState.Checking) {
                    TextButton(onClick = { state.updater.dismiss() }) { Text("Dismiss") }
                }
            }
        }
    }
}

@Composable
internal fun AutoLockDialog(current: Int, onChoose: (Int) -> Unit, onDismiss: () -> Unit) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Lock the vault") },
        text = {
            Column {
                Text(
                    "When OpnTerm has been in the background this long. Open sessions keep running either way.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                AppState.AUTO_LOCK_CHOICES.forEach { minutes ->
                    Row(
                        Modifier.fillMaxWidth().clickable { onChoose(minutes) }.padding(vertical = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        RadioButton(selected = minutes == current, onClick = { onChoose(minutes) })
                        Text(AppState.autoLockLabel(minutes))
                    }
                }
                if (current == 0) {
                    Text(
                        "With auto-lock off, anyone who picks up your unlocked phone can open your hosts and saved " +
                            "passwords. Android may still close OpnTerm in the background; then it asks to unlock again.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.error,
                    )
                }
            }
        },
        confirmButton = { TextButton(onClick = onDismiss) { Text("Done") } },
    )
}
