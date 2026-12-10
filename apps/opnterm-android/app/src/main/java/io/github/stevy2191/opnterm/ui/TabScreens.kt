// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Cloud
import androidx.compose.material.icons.filled.CloudOff
import androidx.compose.material.icons.filled.Code
import androidx.compose.material.icons.filled.Description
import androidx.compose.material.icons.filled.Dns
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.ContentPaste
import androidx.compose.material.icons.filled.Info
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.Memory
import androidx.compose.material.icons.filled.Notifications
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Palette
import androidx.compose.material.icons.filled.Share
import androidx.compose.material.icons.filled.SystemUpdate
import androidx.compose.material.icons.filled.Timer
import androidx.compose.material.icons.filled.Widgets
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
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
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import io.github.stevy2191.opnterm.BuildConfig
import io.github.stevy2191.opnterm.Screen
import io.github.stevy2191.opnterm.session.SessionStatus

/** A row of a tab's list: icon, title, a line under it. */
@Composable
private fun Row(icon: ImageVector, title: String, detail: String? = null, trailing: (@Composable () -> Unit)? = null, onClick: (() -> Unit)? = null) {
    ListItem(
        leadingContent = { Icon(icon, null) },
        headlineContent = { Text(title) },
        supportingContent = detail?.let { { Text(it) } },
        trailingContent = trailing,
        modifier = if (onClick != null) Modifier.clickableRow(onClick) else Modifier,
    )
}

private fun Modifier.clickableRow(onClick: () -> Unit) = this.then(Modifier.clickable(onClick = onClick))

/**
 * Sessions: This phone (every open session, whichever host or server it is
 * on) or On the server (#117: what runs on a signed-in server).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SessionsScreen(state: AppState) {
    val open by state.sessions.sessions.collectAsStateWithLifecycle()
    val servers by state.servers.collectAsStateWithLifecycle()
    var onServer by androidx.compose.runtime.saveable.rememberSaveable { mutableStateOf(false) }
    val snackbar = remember { androidx.compose.material3.SnackbarHostState() }
    androidx.activity.compose.BackHandler { state.go(Screen.Home) }
    Scaffold(
        topBar = { TopAppBar(title = { Text("Sessions") }, actions = { LockButton(state) }) },
        snackbarHost = { androidx.compose.material3.SnackbarHost(snackbar) },
    ) { outer ->
        Column(Modifier.fillMaxSize().padding(outer)) {
            if (servers.isNotEmpty()) {
                SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp)) {
                    listOf(false to "This phone", true to "On the server").forEachIndexed { i, (value, label) ->
                        SegmentedButton(
                            selected = onServer == value,
                            onClick = { onServer = value },
                            shape = SegmentedButtonDefaults.itemShape(i, 2),
                        ) { Text(label) }
                    }
                }
            }
            if (onServer && servers.isNotEmpty()) {
                ServerSessionsPane(state, snackbar)
            } else if (open.isEmpty()) {
                Column(
                    Modifier.fillMaxSize().padding(32.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Text(
                        "No open sessions. Open a host from Hosts, or type an address on Home.",
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        textAlign = TextAlign.Center,
                    )
                    TextButton(onClick = { state.go(Screen.Hosts) }) { Text("Hosts") }
                }
            } else {
                LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(vertical = 8.dp)) {
                    items(open, key = { it.id }) { s -> SessionCard(state, s) }
                }
            }
        }
    }
}

/** Tools: files, snippets, networks. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ToolsScreen(state: AppState) {
    val networksLine by state.networksLine.collectAsStateWithLifecycle()
    val open by state.sessions.sessions.collectAsStateWithLifecycle()
    var picking by remember { mutableStateOf<List<io.github.stevy2191.opnterm.session.OpenSession>>(emptyList()) }
    val hosts by state.hosts.collectAsStateWithLifecycle()
    var pickingServices by remember { mutableStateOf(false) }
    var pickingDocker by remember { mutableStateOf(false) }
    val approvalsWaiting by state.approvalsWaiting.collectAsStateWithLifecycle()
    androidx.activity.compose.BackHandler { state.go(Screen.Home) }
    LaunchedEffect(Unit) {
        state.reloadNetworksLine()
        state.reloadApprovalsWaiting()
    }
    Scaffold(topBar = { TopAppBar(title = { Text("Tools") }, actions = { LockButton(state) }) }) { pad ->
        Column(Modifier.fillMaxSize().padding(pad)) {
            Row(Icons.Filled.Folder, "Files", "Browse, upload and download a host's files (SFTP)") {
                val ssh = open.filter { it.host.protocol.equals("ssh", ignoreCase = true) && it.status.value == SessionStatus.Connected }
                when (ssh.size) {
                    0 -> state.toast("Connect to an SSH host first: Files opens on an open session.")
                    1 -> state.openFilesOf(ssh[0], fromTools = true)
                    else -> picking = ssh
                }
            }
            Row(Icons.Filled.Code, "Snippets", "Commands to send to a session in one tap") { state.go(Screen.Snippets) }
            Row(Icons.Filled.Description, "Scripts", "Your script library: import, edit and export .sh, .ps1, .py and .rhai files") {
                state.go(Screen.Scripts)
            }
            Row(Icons.Filled.PlayArrow, "Runs", "Run a script on hosts; the runs and their output") {
                state.go(Screen.Runs(null))
            }
            // Requests a rule held for approval (#110), with how many wait for you.
            Row(
                Icons.Filled.CheckCircle,
                "Approvals",
                "Actions a rule holds until someone approves them, and the rules",
                trailing = if (approvalsWaiting > 0) {
                    { androidx.compose.material3.Badge { Text("$approvalsWaiting") } }
                } else {
                    null
                },
            ) { state.go(Screen.Approvals) }
            Row(Icons.Filled.Cloud, "Backup destinations", "Where Runs save files: SMB shares, SFTP folders, this phone") {
                state.go(Screen.Destinations)
            }
            Row(Icons.Filled.Share, "Networks", networksLine ?: "WireGuard networks to reach hosts through") { state.go(Screen.Networks) }
            Row(Icons.Filled.Dns, "Services", "Start, stop and read the logs of a host's systemd services") {
                val with = hosts.filter { it.hasServices() }
                when (with.size) {
                    0 -> state.toast("Turn on Services in a host's editor (Features) first.")
                    1 -> state.go(Screen.Services(with[0].id))
                    else -> pickingServices = true
                }
            }
            Row(Icons.Filled.Widgets, "Docker", "Containers, Compose projects, logs, images and volumes of a host") {
                val with = hosts.filter { it.hasDocker() }
                when (with.size) {
                    0 -> state.toast("Turn on Docker in a host's editor (Features) first.")
                    1 -> state.go(Screen.Docker(with[0].id))
                    else -> pickingDocker = true
                }
            }
        }
    }
    if (picking.isNotEmpty()) {
        androidx.compose.material3.AlertDialog(
            onDismissRequest = { picking = emptyList() },
            title = { Text("Files of which host?") },
            text = {
                Column {
                    for (o in picking) {
                        ListItem(
                            headlineContent = { Text(o.host.name) },
                            supportingContent = { Text(o.host.address) },
                            modifier = Modifier.clickable { picking = emptyList(); state.openFilesOf(o, fromTools = true) },
                        )
                    }
                }
            },
            confirmButton = {},
            dismissButton = { TextButton(onClick = { picking = emptyList() }) { Text("Cancel") } },
        )
    }
    if (pickingServices) {
        androidx.compose.material3.AlertDialog(
            onDismissRequest = { pickingServices = false },
            title = { Text("Services of which host?") },
            text = {
                Column {
                    for (h in hosts.filter { it.hasServices() }) {
                        ListItem(
                            headlineContent = { Text(h.name) },
                            supportingContent = { Text(h.address) },
                            modifier = Modifier.clickable { pickingServices = false; state.go(Screen.Services(h.id)) },
                        )
                    }
                }
            },
            confirmButton = {},
            dismissButton = { TextButton(onClick = { pickingServices = false }) { Text("Cancel") } },
        )
    }
    if (pickingDocker) {
        androidx.compose.material3.AlertDialog(
            onDismissRequest = { pickingDocker = false },
            title = { Text("Docker of which host?") },
            text = {
                Column {
                    for (h in hosts.filter { it.hasDocker() }) {
                        ListItem(
                            headlineContent = { Text(h.name) },
                            supportingContent = { Text(h.address) },
                            modifier = Modifier.clickable { pickingDocker = false; state.go(Screen.Docker(h.id)) },
                        )
                    }
                }
            },
            confirmButton = {},
            dismissButton = { TextButton(onClick = { pickingDocker = false }) { Text("Cancel") } },
        )
    }
}

/** Settings: linked servers and the phone's own settings. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SettingsScreen(state: AppState) {
    val servers by state.servers.collectAsStateWithLifecycle()
    val autoLock by state.autoLockMinutes.collectAsStateWithLifecycle()
    val pasteImages by state.pasteImages.collectAsStateWithLifecycle()
    val hostStats by state.hostStats.collectAsStateWithLifecycle()
    val closeServerTab by state.sessions.closeSetting.collectAsStateWithLifecycle()
    var choosingCloseServerTab by remember { mutableStateOf(false) }
    val update by state.updater.state.collectAsStateWithLifecycle()
    var choosingAutoLock by remember { mutableStateOf(false) }
    var appearance by remember { mutableStateOf(false) }
    var credits by remember { mutableStateOf(false) }
    var terminalTheme by remember { mutableStateOf(false) }
    val look by state.look.collectAsStateWithLifecycle()
    androidx.activity.compose.BackHandler { state.go(Screen.Home) }
    Scaffold(topBar = { TopAppBar(title = { Text("Settings") }) }) { pad ->
        LazyColumn(Modifier.fillMaxSize().padding(pad)) {
            item { UpdateBanner(state, update) }
            item {
                Row(
                    Icons.Filled.Cloud,
                    "Servers",
                    when (servers.size) {
                        0 -> "Sync hosts and snippets with an OpnTerm server"
                        1 -> AppState.serverLabel(servers[0])
                        else -> "${servers.size} servers"
                    },
                ) { state.go(Screen.Servers) }
            }
            item {
                val unread by state.unreadNotices.collectAsStateWithLifecycle()
                LaunchedEffect(Unit) { state.reloadUnreadNotices() }
                Row(
                    Icons.Filled.Notifications,
                    "Notifications",
                    if (unread > 0) "$unread new" else "Push from your servers through ntfy",
                ) { state.go(Screen.Notifications) }
            }
            item { Section("Security") }
            item { Row(Icons.Filled.Lock, "Lock now", "Open sessions keep running") { state.lock() } }
            item { Row(Icons.Filled.Timer, "Auto-lock", AppState.autoLockLabel(autoLock)) { choosingAutoLock = true } }
            item { Section("Appearance") }
            item {
                val name = remember(look, servers) { lookLabel(state) }
                Row(Icons.Filled.Palette, "Theme", name + if (look.accent != null) " \u00b7 own accent" else "") { appearance = true }
            }
            item { Section("Terminal") }
            item {
                val name = remember(look, servers) { terminalThemeLabel(state) }
                Row(Icons.Filled.Palette, "Terminal theme", "$name. A host can have its own, in its About.") { terminalTheme = true }
            }
            item {
                Row(
                    Icons.Filled.ContentPaste,
                    "Paste images",
                    "Copy a pasted or shared image to the host and type its path",
                    trailing = { Switch(checked = pasteImages, onCheckedChange = { state.setPasteImages(it) }) },
                ) { state.setPasteImages(!pasteImages) }
            }
            item {
                Row(
                    Icons.Filled.Memory,
                    "Host stats",
                    "Show the host's CPU, memory and root disk under its name, every 3 seconds",
                    trailing = { Switch(checked = hostStats, onCheckedChange = { state.setHostStats(it) }) },
                ) { state.setHostStats(!hostStats) }
            }
            item {
                Row(Icons.Filled.CloudOff, "When I close a server tab", closeServerTabLabel(closeServerTab)) {
                    choosingCloseServerTab = true
                }
            }
            item { Section("About") }
            if (state.updater.supported) {
                item { Row(Icons.Filled.SystemUpdate, "Check for updates") { state.checkForUpdates(force = true) } }
            }
            item {
                Row(Icons.Filled.Info, "OpnTerm ${BuildConfig.VERSION_NAME}" + if (BuildConfig.DEBUG) " (debug)" else "")
            }
            item { Row(Icons.Filled.Palette, "Colour themes", "Their authors and licences") { credits = true } }
        }
    }
    if (choosingCloseServerTab) {
        CloseServerTabDialog(
            closeServerTab,
            onChoose = { state.sessions.setCloseServerTab(it); choosingCloseServerTab = false },
        ) { choosingCloseServerTab = false }
    }
    if (appearance) AppearanceDialog(state) { appearance = false }
    if (credits) ThemeCreditsDialog { credits = false }
    if (terminalTheme) TerminalThemeDialog(state) { terminalTheme = false }
    if (choosingAutoLock) {
        AutoLockDialog(autoLock, onChoose = { state.setAutoLock(it); choosingAutoLock = false }) { choosingAutoLock = false }
    }
}
