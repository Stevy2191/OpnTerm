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
import kotlinx.coroutines.launch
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
    var collapsed by rememberSaveable { mutableStateOf(setOf<String>()) }
    val pinned by state.pinned.collectAsStateWithLifecycle()
    val scope by state.scope.collectAsStateWithLifecycle()
    val servers by state.servers.collectAsStateWithLifecycle()

    androidx.activity.compose.BackHandler { state.go(Screen.Home) }
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Hosts") },
                actions = {
                    ScopeSwitch(state)
                    LockButton(state)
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
            val shown = hosts.filter { h ->
                state.inScope(scope, h.workspaceId, h.synced, servers)
            }.filter { h ->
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
                    item(key = "w$wsId") { Section(AppState.workspaceLabel(inWorkspace.first().workspace, wsId, servers)) }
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
                                pinned = h.id in pinned,
                                onPin = { state.setPinned(h.id, h.id !in pinned) },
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
internal fun Section(title: String) {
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
internal fun HostRow(
    h: HostInfo,
    connected: Boolean,
    onOpen: () -> Unit,
    onTmux: () -> Unit,
    pinned: Boolean,
    onPin: () -> Unit,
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
            DropdownMenuItem(text = { Text(if (pinned) "Unpin from Home" else "Pin to Home") }, onClick = { menu = false; onPin() })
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
    // Sign in with a password or an SSH key (made here, or imported).
    var useKey by rememberSaveable { mutableStateOf(host?.publicKey != null) }
    var newKey by remember { mutableStateOf<String?>(null) }
    var shownKey by remember { mutableStateOf(host?.publicKey) }
    var passphrase by remember { mutableStateOf("") }
    var keyNote by remember { mutableStateOf<String?>(null) }
    val context = androidx.compose.ui.platform.LocalContext.current
    val scope = androidx.compose.runtime.rememberCoroutineScope()
    fun takeKey(text: String) {
        val r = runCatching { uniffi.opnterm_mobile.checkSshKey(text, passphrase.ifEmpty { null }) }
        newKey = text
        r.onSuccess { shownKey = it; keyNote = "Key imported." }
            .onFailure { shownKey = null; keyNote = it.message }
    }
    val importKey = androidx.activity.compose.rememberLauncherForActivityResult(
        androidx.activity.result.contract.ActivityResultContracts.OpenDocument(),
    ) { uri ->
        if (uri != null) {
            scope.launch {
                val text = withContext(Dispatchers.IO) {
                    runCatching { context.contentResolver.openInputStream(uri)!!.use { it.readBytes().take(64 * 1024).toByteArray().decodeToString() } }
                }
                text.onSuccess { takeKey(it) }.onFailure { keyNote = it.message }
            }
        }
    }
    var network by remember { mutableStateOf(host?.network ?: NetworkChoice.Inherit) }
    var jump by rememberSaveable { mutableStateOf(host?.jumpHostId ?: "") }
    var onServer by rememberSaveable { mutableStateOf(host?.onServer ?: false) }
    val allHosts by state.hosts.collectAsStateWithLifecycle()
    var tmux by rememberSaveable { mutableStateOf(host?.tmux ?: false) }
    var tmuxChanged by rememberSaveable { mutableStateOf(false) }
    var picks by remember { mutableStateOf<List<NetworkPick>>(emptyList()) }
    var outcome by remember { mutableStateOf("") }
    val workspaces by state.workspaces.collectAsStateWithLifecycle()
    var workspaceId by rememberSaveable { mutableStateOf(state.defaultWorkspace()) }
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
                    SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
                        listOf(false to "Password", true to "SSH key").forEachIndexed { i, (key, label) ->
                            SegmentedButton(
                                selected = useKey == key,
                                onClick = { useKey = key },
                                shape = SegmentedButtonDefaults.itemShape(i, 2),
                            ) { Text(label) }
                        }
                    }
                    if (!useKey) {
                        PasswordField(
                            password,
                            if (host == null || host.publicKey != null) "Password (optional)" else "New password (blank keeps it)",
                            { password = it },
                        )
                        Text(
                            "Without a password you're asked each time you connect.",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    } else {
                        shownKey?.let { pub ->
                            Text(
                                pub,
                                style = MaterialTheme.typography.bodySmall,
                                fontFamily = androidx.compose.ui.text.font.FontFamily.Monospace,
                                maxLines = 3,
                                overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis,
                            )
                            TextButton(onClick = {
                                context.getSystemService(android.content.ClipboardManager::class.java)
                                    .setPrimaryClip(android.content.ClipData.newPlainText("Public key", pub))
                                state.toast("Public key copied: add it to the host's ~/.ssh/authorized_keys")
                            }) { Text("Copy public key") }
                        }
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            TextButton(onClick = {
                                runCatching { uniffi.opnterm_mobile.generateSshKey("${username.ifBlank { "me" }}@phone") }
                                    .onSuccess {
                                        newKey = it.privateKey
                                        shownKey = it.publicKey
                                        passphrase = ""
                                        keyNote = "New key made. Copy its public key to the host's ~/.ssh/authorized_keys, then save."
                                    }
                                    .onFailure { keyNote = it.message }
                            }) { Text(if (shownKey == null) "Make a key" else "New key") }
                            TextButton(onClick = { importKey.launch(arrayOf("*/*")) }) { Text("Import file") }
                            TextButton(onClick = {
                                val clip = context.getSystemService(android.content.ClipboardManager::class.java).primaryClip
                                val text = clip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(context)?.toString()
                                if (text.isNullOrBlank()) keyNote = "Copy a private key first." else takeKey(text)
                            }) { Text("Paste") }
                        }
                        if (newKey != null && keyNote != null && !keyNote!!.startsWith("New key")) {
                            PasswordField(passphrase, "Key passphrase (if it has one)", {
                                passphrase = it
                                newKey?.let { k -> takeKey(k) }
                            })
                        }
                        keyNote?.let {
                            Text(it, style = MaterialTheme.typography.bodySmall, color = if (shownKey == null) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                        if (shownKey == null && newKey == null) {
                            Text(
                                "Make a key here, or import one (OpenSSH or PEM). It is kept in your vault.",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    }
                    // A host in a server's workspace can run there.
                    val synced = workspaces.firstOrNull { it.id == (host?.workspaceId ?: workspaceId) }?.server != null
                    if (synced || onServer) {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Column(Modifier.weight(1f)) {
                                Text("Run on the server")
                                Text(
                                    "Sessions keep going while the phone sleeps or changes network; the server signs in with the saved password or key.",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                            Switch(checked = onServer, onCheckedChange = { onServer = it })
                        }
                    }
                    // Through another SSH host of the same workspace.
                    val ws = host?.workspaceId ?: workspaceId
                    val jumps = allHosts.filter { it.workspaceId == ws && it.id != host?.id && it.protocol == "ssh" }
                    if (jumps.isNotEmpty() || jump.isNotEmpty()) {
                        Text("Jump host", style = MaterialTheme.typography.labelMedium)
                        Picker(
                            jumps.firstOrNull { it.id == jump }?.name ?: if (jump.isEmpty()) "None (connect directly)" else "a deleted host",
                            listOf("None (connect directly)" to "") + jumps.map { it.name to it.id },
                        ) { jump = it }
                    }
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
                // What the server keeps of it (#117).
                if (host != null) KeptOnServerSection(state, host.id)
            }
        },
        confirmButton = {
            TextButton(
                enabled = address.isNotBlank() && (protocol != "ssh" || !useKey || shownKey != null),
                onClick = {
                    onSave(
                        HostInput(
                            id = host?.id,
                            name = name,
                            address = address,
                            port = port.toIntOrNull()?.takeIf { it in 1..65535 }?.toUShort(),
                            protocol = protocol,
                            username = username,
                            password = when {
                                protocol == "ssh" && useKey -> null
                                host == null || host.publicKey != null -> password
                                else -> password.ifEmpty { null }
                            },
                            privateKey = when {
                                protocol != "ssh" -> null
                                useKey -> newKey
                                host?.publicKey != null -> ""
                                else -> null
                            },
                            keyPassphrase = if (useKey && newKey != null) passphrase else null,
                            jumpHostId = if (protocol == "ssh" && jump != (host?.jumpHostId ?: "")) jump else null,
                            onServer = if (onServer != (host?.onServer ?: false)) onServer else null,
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
