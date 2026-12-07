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
import kotlinx.coroutines.withContext

@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)
@Composable
fun HostsScreen(state: AppState) {
    val hosts by state.hosts.collectAsStateWithLifecycle()
    val open by state.sessions.sessions.collectAsStateWithLifecycle()
    val error by state.error.collectAsStateWithLifecycle()
    var query by rememberSaveable { mutableStateOf("") }
    // Saveable (the id, not the record), so an open editor survives Android
    // recreating the activity (a configuration change).
    var editingId by rememberSaveable { mutableStateOf<String?>(null) }
    val editing = editingId?.let { id -> hosts.find { it.id == id } }
    var adding by rememberSaveable { mutableStateOf(false) }
    var deleting by remember { mutableStateOf<HostInfo?>(null) }
    var overflow by remember { mutableStateOf(false) }
    var collapsed by rememberSaveable { mutableStateOf(setOf<String>()) }
    var choosingAutoLock by remember { mutableStateOf(false) }
    val autoLock by state.autoLockMinutes.collectAsStateWithLifecycle()
    val pasteImages by state.pasteImages.collectAsStateWithLifecycle()
    val update by state.updater.state.collectAsStateWithLifecycle()
    val networksLine by state.networksLine.collectAsStateWithLifecycle()
    val servers by state.servers.collectAsStateWithLifecycle()
    LaunchedEffect(Unit) { state.checkForUpdates(force = false) }
    // The networks that are up, and their traffic, as on the desktop's status bar.
    LaunchedEffect(Unit) {
        while (true) {
            state.reloadNetworksLine()
            kotlinx.coroutines.delay(2000)
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = {
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        AppMark()
                        Text("OpnTerm", fontWeight = androidx.compose.ui.text.font.FontWeight.SemiBold)
                    }
                },
                actions = {
                    IconButton(onClick = { state.lock() }) { Icon(Icons.Filled.Lock, "Lock") }
                    Box {
                        IconButton(onClick = { overflow = true }) { Icon(Icons.Filled.MoreVert, "More") }
                        DropdownMenu(expanded = overflow, onDismissRequest = { overflow = false }) {
                            DropdownMenuItem(text = { Text("Snippets") }, onClick = {
                                overflow = false
                                state.go(Screen.Snippets)
                            })
                            DropdownMenuItem(text = { Text("Networks") }, onClick = {
                                overflow = false
                                state.go(Screen.Networks)
                            })
                            DropdownMenuItem(text = { Text("Servers") }, onClick = {
                                overflow = false
                                state.go(Screen.Servers)
                            }, modifier = Modifier.testTag("menu-servers"))
                            DropdownMenuItem(text = { Text("Lock now") }, onClick = {
                                overflow = false
                                state.lock()
                            })
                            DropdownMenuItem(
                                text = { Text("Auto-lock: " + AppState.autoLockLabel(autoLock).lowercase()) },
                                onClick = { overflow = false; choosingAutoLock = true },
                            )
                            DropdownMenuItem(
                                text = { Text("Paste images: " + if (pasteImages) "on" else "off") },
                                onClick = { overflow = false; state.setPasteImages(!pasteImages) },
                            )
                            HorizontalDivider()
                            if (state.updater.supported) {
                                DropdownMenuItem(text = { Text("Check for updates") }, onClick = {
                                    overflow = false
                                    state.checkForUpdates(force = true)
                                })
                            }
                            DropdownMenuItem(
                                text = { Text("OpnTerm ${BuildConfig.VERSION_NAME}" + if (BuildConfig.DEBUG) " (debug)" else "") },
                                onClick = { overflow = false },
                            )
                        }
                    }
                },
            )
        },
        floatingActionButton = {
            if (hosts.isNotEmpty()) {
                ExtendedFloatingActionButton(
                    onClick = { adding = true },
                    icon = { Icon(Icons.Filled.Add, null) },
                    text = { Text("New host") },
                )
            }
        },
    ) { pad ->
        LazyColumn(Modifier.fillMaxSize().padding(pad), contentPadding = PaddingValues(bottom = 88.dp)) {
            item {
                OutlinedTextField(
                    value = query,
                    onValueChange = { query = it },
                    leadingIcon = { Icon(Icons.Filled.Search, null) },
                    placeholder = { Text("Search hosts") },
                    singleLine = true,
                    shape = RoundedCornerShape(28.dp),
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp),
                )
            }
            error?.let { item { Text(it, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(16.dp)) } }
            item { UpdateBanner(state, update) }
            networksLine?.let { line ->
                item {
                    Row(
                        Modifier.fillMaxWidth().clickable { state.go(Screen.Networks) }.padding(horizontal = 16.dp, vertical = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        StatusDot(Connected)
                        Text(
                            line,
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
            }
            // Linked servers that need attention (locked, signed out, offline).
            servers.filter { it.status != "signed_in" && it.status != "connecting" }.forEach { s ->
                item(key = "srv${s.id}") {
                    Row(
                        Modifier.fillMaxWidth().clickable { state.go(Screen.Servers) }.padding(horizontal = 16.dp, vertical = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        StatusDot(if (s.status == "offline") Connecting else ClosedGrey)
                        Text(
                            "${s.email}: " + when (s.status) {
                                "locked" -> "locked, tap to unlock"
                                "signed_out" -> "signed out, tap to sign in"
                                else -> "offline"
                            },
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
            }
            if (open.isNotEmpty()) {
                item { Section("Open sessions") }
                items(open, key = { "s${it.id}" }) { s ->
                    val status by s.status.collectAsStateWithLifecycle()
                    Card(
                        onClick = { state.go(Screen.Terminal(s.id)) },
                        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainerHigh),
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp),
                    ) {
                        Row(
                            Modifier.padding(horizontal = 14.dp, vertical = 12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            HostAvatar(s.host.name, 36.dp)
                            Column(Modifier.weight(1f)) {
                                Text(s.host.name, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                    StatusDot(
                                        when (status) {
                                            SessionStatus.Connected -> Connected
                                            SessionStatus.Connecting -> Connecting
                                            is SessionStatus.Closed -> ClosedGrey
                                        },
                                    )
                                    Text(
                                        when (val st = status) {
                                            SessionStatus.Connecting -> "Connecting\u2026"
                                            SessionStatus.Connected -> "Connected"
                                            is SessionStatus.Closed -> st.reason
                                        },
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                }
                            }
                            TextButton(onClick = { state.sessions.close(s.id) }) { Text("Close") }
                        }
                    }
                }
                item { Spacer(Modifier.height(4.dp)) }
            }
            val shown = hosts.filter { h ->
                query.isBlank() || listOf(h.name, h.address, h.folder ?: "").any { it.contains(query.trim(), ignoreCase = true) }
            }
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
            }
            val connectedHosts = open.filter { it.status.value == SessionStatus.Connected }.map { it.host.id }.toSet()
            // A section per workspace once a server is linked.
            val byWorkspace = shown.groupBy { it.workspaceId }
            byWorkspace.forEach { (wsId, inWorkspace) ->
                if (byWorkspace.size > 1 || inWorkspace.first().synced) {
                    item(key = "w$wsId") { Section(inWorkspace.first().workspace) }
                }
                inWorkspace.groupBy { it.folder }.forEach { (folder, inFolder) ->
                    val key = wsId + "/" + (folder ?: "")
                    val isCollapsed = key in collapsed && query.isBlank()
                    item(key = "f$key") {
                        FolderHeader(folder ?: "Hosts", inFolder.size, isCollapsed) {
                            collapsed = if (key in collapsed) collapsed - key else collapsed + key
                        }
                    }
                    if (!isCollapsed) {
                        items(inFolder, key = { it.id }) { h ->
                            HostRow(
                                h,
                                connected = h.id in connectedHosts,
                                onOpen = { state.connect(h) },
                                onTmux = { state.go(Screen.Tmux(h.id, pick = false)) },
                                onEdit = { editingId = h.id },
                                onDelete = { deleting = h },
                            )
                        }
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
            onSave = { input -> state.saveHost(input) { adding = false; editingId = null } },
        )
    }
    if (choosingAutoLock) {
        AutoLockDialog(autoLock, onChoose = { state.setAutoLock(it); choosingAutoLock = false }) { choosingAutoLock = false }
    }
    deleting?.let { h ->
        AlertDialog(
            onDismissRequest = { deleting = null },
            title = { Text("Delete ${h.name}?") },
            text = { Text("Its saved password is deleted too.") },
            confirmButton = {
                TextButton(onClick = { state.deleteHost(h.id); deleting = null }) { Text("Delete") }
            },
            dismissButton = { TextButton(onClick = { deleting = null }) { Text("Cancel") } },
        )
    }
}

@Composable
private fun Section(title: String) {
    Text(
        title.uppercase(),
        style = MaterialTheme.typography.labelMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(start = 16.dp, top = 16.dp, bottom = 4.dp),
    )
}

@Composable
private fun FolderHeader(name: String, count: Int, collapsed: Boolean, onToggle: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().clickable(onClick = onToggle).padding(start = 16.dp, end = 16.dp, top = 14.dp, bottom = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Icon(
            if (collapsed) Icons.Filled.ChevronRight else Icons.Filled.ExpandMore,
            contentDescription = if (collapsed) "Expand $name" else "Collapse $name",
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.size(18.dp),
        )
        Text(name, style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.weight(1f))
        Text("$count", style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun HostRow(
    h: HostInfo,
    connected: Boolean,
    onOpen: () -> Unit,
    onTmux: () -> Unit,
    onEdit: () -> Unit,
    onDelete: () -> Unit,
) {
    var menu by remember { mutableStateOf(false) }
    Box {
        Row(
            Modifier
                .fillMaxWidth()
                .combinedClickable(onClick = { if (h.canConnect) onOpen() else onEdit() }, onLongClick = { menu = true })
                .padding(horizontal = 16.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            HostAvatar(h.name)
            Column(Modifier.weight(1f)) {
                Text(h.name, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyLarge)
                val who = h.username?.let { "$it@" } ?: ""
                Text(
                    "$who${h.address}" + if (h.port.toInt() != defaultPort(h.protocol)) ":${h.port}" else "",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (connected) StatusDot(Connected)
            ProtocolPill(h.protocol)
        }
        DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
            if (h.canConnect) DropdownMenuItem(text = { Text("Connect") }, onClick = { menu = false; onOpen() })
            if (h.protocol == "ssh") DropdownMenuItem(text = { Text("tmux sessions") }, onClick = { menu = false; onTmux() })
            DropdownMenuItem(text = { Text("Edit") }, onClick = { menu = false; onEdit() })
            DropdownMenuItem(text = { Text("Delete") }, onClick = { menu = false; onDelete() })
        }
    }
}

private fun defaultPort(protocol: String) = when (protocol) {
    "ssh" -> 22
    "telnet" -> 23
    else -> -1
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun HostEditor(state: AppState, host: HostInfo?, onDismiss: () -> Unit, onSave: (HostInput) -> Unit) {
    var name by rememberSaveable { mutableStateOf(host?.name ?: "") }
    var address by rememberSaveable { mutableStateOf(host?.address ?: "") }
    var protocol by rememberSaveable { mutableStateOf(host?.protocol?.takeIf { it == "telnet" } ?: "ssh") }
    var port by rememberSaveable { mutableStateOf(host?.port?.toString() ?: "") }
    var username by rememberSaveable { mutableStateOf(host?.username ?: "") }
    var password by rememberSaveable { mutableStateOf("") }
    var network by remember { mutableStateOf(host?.network ?: NetworkChoice.Inherit) }
    var tmux by rememberSaveable { mutableStateOf(host?.tmux ?: false) }
    var tmuxChanged by rememberSaveable { mutableStateOf(false) }
    var picks by remember { mutableStateOf<List<NetworkPick>>(emptyList()) }
    var outcome by remember { mutableStateOf("") }
    val workspaces by state.workspaces.collectAsStateWithLifecycle()
    var workspaceId by rememberSaveable { mutableStateOf<String?>(null) }
    LaunchedEffect(Unit) {
        picks = runCatching { withContext(Dispatchers.Default) { state.core.hostNetworkChoices(host?.id) } }
            .getOrDefault(emptyList())
    }
    LaunchedEffect(network) {
        outcome = runCatching { withContext(Dispatchers.Default) { state.core.hostNetworkOutcome(host?.id, network) } }
            .getOrDefault("")
    }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(if (host == null) "New host" else "Edit host") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
                    listOf("ssh" to "SSH", "telnet" to "Telnet").forEachIndexed { i, (value, label) ->
                        SegmentedButton(
                            selected = protocol == value,
                            onClick = { protocol = value },
                            shape = SegmentedButtonDefaults.itemShape(i, 2),
                        ) { Text(label) }
                    }
                }
                // Where a new host goes, once a server is linked.
                if (host == null && workspaces.size > 1) {
                    Text("Workspace", style = MaterialTheme.typography.labelMedium)
                    val current = workspaces.firstOrNull { it.id == workspaceId } ?: workspaces.first()
                    Picker(
                        current.name + (current.server?.let { " (synced)" } ?: ""),
                        workspaces.map { (it.name + (it.server?.let { " (synced)" } ?: "")) to it.id },
                    ) { workspaceId = it }
                }
                OutlinedTextField(name, { name = it }, label = { Text("Name") }, singleLine = true, modifier = Modifier.fillMaxWidth())
                OutlinedTextField(
                    address, { address = it }, label = { Text("Address") }, singleLine = true,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri),
                    modifier = Modifier.fillMaxWidth(),
                )
                OutlinedTextField(
                    port, { port = it.filter(Char::isDigit).take(5) },
                    label = { Text("Port") }, placeholder = { Text(if (protocol == "ssh") "22" else "23") },
                    singleLine = true, keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                    modifier = Modifier.fillMaxWidth(),
                )
                if (protocol == "ssh") {
                    OutlinedTextField(username, { username = it }, label = { Text("Username") }, singleLine = true, modifier = Modifier.fillMaxWidth())
                    PasswordField(password, if (host == null) "Password (optional)" else "New password (blank keeps it)", { password = it })
                    Text(
                        "Without a password you're asked each time you connect.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Column(Modifier.weight(1f)) {
                            Text("Start in tmux")
                            Text(
                                "Programs keep running when the connection drops; running sessions are offered first.",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        Switch(checked = tmux, onCheckedChange = { tmux = it; tmuxChanged = true })
                    }
                }
                // Once the workspace has a network (or the host names one that was deleted):
                // a phone's editor stays short until then.
                if (picks.size > 2 || network is NetworkChoice.Through) {
                    Text("Network", style = MaterialTheme.typography.labelMedium)
                    Picker(
                        picks.firstOrNull { it.choice == network }?.label ?: "a deleted network",
                        picks.map { it.label to it.choice },
                    ) { network = it }
                    if (outcome.isNotEmpty()) {
                        Text(outcome, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
            }
        },
        confirmButton = {
            TextButton(
                enabled = address.isNotBlank(),
                onClick = {
                    onSave(
                        HostInput(
                            id = host?.id,
                            name = name,
                            address = address,
                            port = port.toIntOrNull()?.takeIf { it in 1..65535 }?.toUShort(),
                            protocol = protocol,
                            username = username,
                            password = if (host == null) password else password.ifEmpty { null },
                            network = network,
                            workspaceId = if (host == null) workspaceId else null,
                            tmux = if (tmuxChanged && protocol == "ssh") tmux else null,
                        ),
                    )
                },
            ) { Text("Save") }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}

@Composable
private fun UpdateBanner(state: AppState, update: UpdateState) {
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
private fun AutoLockDialog(current: Int, onChoose: (Int) -> Unit, onDismiss: () -> Unit) {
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
