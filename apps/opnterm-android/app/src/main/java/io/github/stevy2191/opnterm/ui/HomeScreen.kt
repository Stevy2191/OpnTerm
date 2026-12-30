// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.TextAutoSize
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.List
import androidx.compose.material.icons.filled.ArrowDropDown
import androidx.compose.material.icons.filled.Bolt
import androidx.compose.material.icons.filled.Build
import androidx.compose.material.icons.filled.Cloud
import androidx.compose.material.icons.filled.Code
import androidx.compose.material.icons.filled.Dashboard
import androidx.compose.material.icons.filled.Home
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Notifications
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.Share
import androidx.compose.material.icons.filled.Terminal
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import io.github.stevy2191.opnterm.BuildConfig
import io.github.stevy2191.opnterm.Screen
import io.github.stevy2191.opnterm.session.SessionStatus
import uniffi.opnterm_mobile.HostInfo

/** The screens on the bottom bar. */
private val tabs: List<Triple<Screen, String, ImageVector>> = listOf(
    Triple(Screen.Home, "Home", Icons.Filled.Home),
    Triple(Screen.Dashboard, "Dashboard", Icons.Filled.Dashboard),
    Triple(Screen.Hosts, "Hosts", Icons.AutoMirrored.Filled.List),
    Triple(Screen.Sessions, "Sessions", Icons.Filled.Terminal),
    Triple(Screen.Tools, "Tools", Icons.Filled.Build),
    Triple(Screen.Settings, "Settings", Icons.Filled.Settings),
)

/** The tab a screen belongs to: Snippets is Tools'; Networks, Servers, Credentials and the Settings pages are Settings'. */
fun tabOf(screen: Screen): Screen? = when (screen) {
    Screen.Snippets -> Screen.Tools
    Screen.Networks, Screen.Servers, is Screen.Members, Screen.Credentials, is Screen.Credential, is Screen.SettingsPage -> Screen.Settings
    Screen.Search -> Screen.Home
    else -> tabs.firstOrNull { it.first == screen }?.first
}

/** Home's hosts when none is pinned: the last used first, then by name, at most [HOME_HOSTS]. */
internal fun homeHosts(hosts: List<HostInfo>, lastConnected: Map<String, Long>): List<HostInfo> =
    hosts.sortedWith(compareByDescending<HostInfo> { lastConnected[it.id] ?: 0L }.thenBy { it.name.lowercase() })
        .take(HOME_HOSTS)

private const val HOME_HOSTS = 8

/** Whether `screen` is drawn above the bottom bar. */
fun isTab(screen: Screen) = tabOf(screen) != null

/** The bottom bar: Home, Dashboard, Hosts, Sessions, Tools, Settings. */
@Composable
fun TabBar(state: AppState, screen: Screen) {
    val current = tabOf(screen)
    NavigationBar {
        for ((tab, label, icon) in tabs) {
            NavigationBarItem(
                selected = current == tab,
                onClick = { if (screen != tab) state.go(tab) },
                icon = { Icon(icon, null) },
                label = { TabLabel(label) },
            )
        }
    }
}

/**
 * A tab's name on one line. Six tabs leave little room each: a name too wide
 * for its tab ("Dashboard", or with a large font size) gets smaller instead
 * of being cut off.
 */
@Composable
private fun TabLabel(label: String) {
    val style = LocalTextStyle.current
    BasicText(
        label,
        style = style.copy(color = LocalContentColor.current, letterSpacing = 0.sp),
        maxLines = 1,
        softWrap = false,
        autoSize = TextAutoSize.StepBased(minFontSize = 7.sp, maxFontSize = style.fontSize, stepSize = 0.25.sp),
    )
}

/**
 * What is shown, once a server is linked: All, This phone, or one server
 * (Home only: Hosts and Snippets have the workspace in their title). Open sessions keep running.
 */
@Composable
fun ScopeSwitch(state: AppState) {
    val servers by state.servers.collectAsStateWithLifecycle()
    val scope by state.scope.collectAsStateWithLifecycle()
    if (servers.isEmpty()) return
    var open by remember { mutableStateOf(false) }
    val label = when (scope) {
        AppState.SCOPE_ALL -> "All"
        AppState.SCOPE_LOCAL -> "This phone"
        else -> servers.firstOrNull { it.id == scope }?.let { AppState.serverLabel(it) } ?: "All"
    }
    Box {
        TextButton(onClick = { open = true }, modifier = Modifier.testTag("scope")) {
            Text(label, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.widthIn(max = 140.dp))
            Icon(Icons.Filled.ArrowDropDown, "Show")
        }
        DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
            DropdownMenuItem(text = { Text("All") }, onClick = { open = false; state.setScope(AppState.SCOPE_ALL) })
            DropdownMenuItem(text = { Text("This phone") }, onClick = { open = false; state.setScope(AppState.SCOPE_LOCAL) })
            HorizontalDivider()
            for (s in servers) {
                DropdownMenuItem(
                    text = {
                        Column {
                            Text(AppState.serverLabel(s))
                            Text(s.email, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                    },
                    onClick = { open = false; state.setScope(s.id) },
                )
            }
        }
    }
}

/** Lock the vault now (open sessions keep running). */
@Composable
fun LockButton(state: AppState) {
    IconButton(onClick = { state.lock() }) { Icon(Icons.Filled.Lock, "Lock") }
}

/**
 * Home: quick connect (`user@host:port`, not saved), the open sessions,
 * the pinned hosts, and what needs attention (an update, networks that
 * are up, linked servers that are locked or offline).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun HomeScreen(state: AppState) {
    val hosts by state.hosts.collectAsStateWithLifecycle()
    val open by state.sessions.sessions.collectAsStateWithLifecycle()
    val pinned by state.pinned.collectAsStateWithLifecycle()
    val error by state.error.collectAsStateWithLifecycle()
    val update by state.updater.state.collectAsStateWithLifecycle()
    val networksLine by state.networksLine.collectAsStateWithLifecycle()
    val servers by state.servers.collectAsStateWithLifecycle()
    var quick by rememberSaveable { mutableStateOf("") }
    LaunchedEffect(Unit) { state.checkForUpdates(force = false) }
    val approvalsWaiting by state.approvalsWaiting.collectAsStateWithLifecycle()
    LaunchedEffect(Unit) { state.reloadApprovalsWaiting() }
    // The networks that are up, and their traffic, as on the desktop's status bar.
    LaunchedEffect(Unit) {
        while (true) {
            state.reloadNetworksLine()
            kotlinx.coroutines.delay(2000)
        }
    }
    val cards by state.serverCards.collectAsStateWithLifecycle()
    var showAlerts by remember { mutableStateOf(false) }
    // Each server's status card, kept fresh while Home shows.
    LaunchedEffect(servers.map { it.id to it.status }) {
        while (true) {
            state.reloadServerCards()
            kotlinx.coroutines.delay(60_000)
        }
    }
    val quickHost = remember(quick) { state.quickHost(quick) }
    val connectQuick = { quickHost?.let { state.connect(it) } }
    val scope by state.scope.collectAsStateWithLifecycle()
    val inScope = hosts.filter { state.inScope(scope, it.workspaceId, it.synced, servers) }
    val pins = inScope.filter { it.id in pinned }
    // Nothing pinned: the hosts themselves, last used first (#158).
    val lastConnected by state.lastConnected.collectAsStateWithLifecycle()
    val listed = pins.ifEmpty { homeHosts(inScope, lastConnected) }
    val shownCards = servers.filter { scope == AppState.SCOPE_ALL || scope == it.id }.mapNotNull { cards[it.id] }
    val alerts = shownCards.flatMap { it.alerts }
    // The bell comes with the first status card, a moment after Home shows.
    val bellToCome = shownCards.isEmpty() && servers.any { scope == AppState.SCOPE_ALL || scope == it.id }
    val connectedHosts = open.filter { it.status.value == SessionStatus.Connected }.map { it.host.id }.toSet()

    Scaffold(
        topBar = {
            TopAppBar(
                title = { AppTitle(iconsToCome = if (bellToCome) 1 else 0) },
                actions = {
                    ScopeSwitch(state)
                    IconButton(onClick = { state.go(Screen.Search) }) { Icon(Icons.Filled.Search, "Search") }
                    if (shownCards.isNotEmpty()) {
                        IconButton(onClick = { showAlerts = true }) {
                            BadgedBox(badge = { if (alerts.isNotEmpty()) Badge { Text("${alerts.size}") } }) {
                                Icon(Icons.Filled.Notifications, "Alerts")
                            }
                        }
                    }
                    LockButton(state)
                },
            )
        },
    ) { pad ->
        LazyColumn(Modifier.fillMaxSize().padding(pad), contentPadding = PaddingValues(bottom = 24.dp)) {
            item {
                Row(
                    Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    OutlinedTextField(
                        value = quick,
                        onValueChange = { quick = it },
                        leadingIcon = { Icon(Icons.Filled.Bolt, null) },
                        placeholder = { Text("user@host:port") },
                        label = { Text("Quick connect") },
                        singleLine = true,
                        shape = RoundedCornerShape(28.dp),
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Go),
                        keyboardActions = KeyboardActions(onGo = { connectQuick() }),
                        modifier = Modifier.weight(1f),
                    )
                    Button(enabled = quickHost != null, onClick = { connectQuick() }) { Text("Connect") }
                }
            }
            error?.let { item { Text(it, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(16.dp)) } }
            item { UpdateBanner(state, update) }
            // Requests waiting for this person's vote (#110).
            if (approvalsWaiting > 0) {
                item(key = "approvals") {
                    androidx.compose.material3.Card(
                        onClick = { state.go(Screen.Approvals) },
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp),
                        colors = androidx.compose.material3.CardDefaults.cardColors(
                            containerColor = MaterialTheme.colorScheme.tertiaryContainer,
                        ),
                    ) {
                        Column(Modifier.padding(16.dp)) {
                            Text("Waiting for approval", style = MaterialTheme.typography.titleSmall)
                            Text(
                                if (approvalsWaiting == 1) "1 request waits for your vote." else "$approvalsWaiting requests wait for your vote.",
                                style = MaterialTheme.typography.bodySmall,
                            )
                        }
                    }
                }
            }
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
            for (card in shownCards) {
                val server = servers.firstOrNull { it.id == card.id } ?: continue
                item(key = "card${card.id}") {
                    ServerCard(server, card, multiple = servers.size > 1, onAlerts = { showAlerts = true })
                }
            }
            if (open.isNotEmpty()) {
                item { Section("Open sessions") }
                items(open, key = { "s${it.id}" }) { s -> SessionCard(state, s) }
                item { Spacer(Modifier.height(4.dp)) }
            }
            if (listed.isNotEmpty()) {
                item { Section(if (pins.isNotEmpty()) "Pinned" else "Hosts") }
                items(listed, key = { "p${it.id}" }) { h ->
                    HostRow(
                        h,
                        connected = h.id in connectedHosts,
                        onOpen = { state.connect(h) },
                        onTmux = { state.go(Screen.Tmux(h.id, pick = false)) },
                        pinned = h.id in pinned,
                        onPin = { state.setPinned(h.id, h.id !in pinned) },
                        onEdit = { state.go(Screen.Hosts) },
                        onDelete = { state.go(Screen.Hosts) },
                    )
                }
            }
            if (pins.isEmpty() && listed.size < inScope.size) {
                item {
                    TextButton(
                        onClick = { state.go(Screen.Hosts) },
                        modifier = Modifier.padding(horizontal = 8.dp),
                    ) { Text("All ${inScope.size} hosts") }
                }
            }
            if (open.isEmpty() && listed.isEmpty()) {
                item {
                    Column(
                        Modifier.fillMaxWidth().padding(horizontal = 32.dp, vertical = 40.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Text(
                            if (hosts.isEmpty()) {
                                "Type an address above to connect at once, or add your hosts."
                            } else {
                                "No hosts here. Choose another workspace above, or add one in Hosts."
                            },
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            textAlign = androidx.compose.ui.text.style.TextAlign.Center,
                        )
                        TextButton(onClick = { state.go(Screen.Hosts) }) { Text("Hosts") }
                    }
                }
            }
        }
    }
    if (showAlerts) AlertsDialog(alerts) { showAlerts = false }
}

/** An open session: its host, its state, Close. Tap to show it. */
@Composable
fun SessionCard(state: AppState, s: io.github.stevy2191.opnterm.session.OpenSession) {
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
            TextButton(onClick = { state.sessions.closeByUser(s.id) }) { Text("Close") }
        }
    }
}

/** Uptime as "5 min", "3 h", "2 d". */
private fun uptime(secs: Long): String = when {
    secs < 3600 -> "${secs / 60} min"
    secs < 86_400 -> "${secs / 3600} h"
    else -> "${secs / 86_400} d"
}

/**
 * A linked server's status card: version and uptime, the database check,
 * the monitored hosts, failed sign-ins in the last 24 hours, the worst
 * alerts.
 */
@Composable
private fun ServerCard(server: uniffi.opnterm_mobile.ServerInfo, card: uniffi.opnterm_mobile.ServerStatusCard, multiple: Boolean, onAlerts: () -> Unit) {
    val warn = MaterialTheme.colorScheme.error
    val dim = MaterialTheme.colorScheme.onSurfaceVariant
    Card(
        onClick = onAlerts,
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainerHigh),
        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp).testTag("server-card"),
    ) {
        Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                StatusDot(if (card.databaseOk && card.hostsDown == 0u) Connected else Connecting)
                Text(
                    if (multiple) AppState.serverLabel(server) else "Server",
                    fontWeight = FontWeight.SemiBold,
                    modifier = Modifier.weight(1f),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text("${card.version} \u00b7 up ${uptime(card.uptimeSecs.toLong())}", style = MaterialTheme.typography.bodySmall, color = dim)
            }
            Row(horizontalArrangement = Arrangement.spacedBy(16.dp)) {
                Stat("Database", if (card.databaseOk) "OK" else "Check failed", if (card.databaseOk) null else warn)
                if (card.monitoring) {
                    Stat("Hosts", "${card.hostsUp} up" + if (card.hostsDown > 0u) ", ${card.hostsDown} down" else "", if (card.hostsDown > 0u) warn else null)
                }
                Stat(
                    if (card.failedSignInsAll) "Failed sign-ins, 24 h" else "Your failed sign-ins, 24 h",
                    "${card.failedSignIns}",
                    if (card.failedSignIns > 0u) warn else null,
                )
            }
            for (a in card.alerts.take(3)) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    StatusDot(if (a.critical) warn else Connecting, 7.dp)
                    Text("${a.host}: ${a.text}", style = MaterialTheme.typography.bodySmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
            if (card.alerts.size > 3) {
                Text("${card.alerts.size - 3} more", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.primary)
            }
        }
    }
}

@Composable
private fun Stat(label: String, value: String, colour: androidx.compose.ui.graphics.Color?) {
    Column {
        Text(label, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(value, style = MaterialTheme.typography.bodyMedium, color = colour ?: MaterialTheme.colorScheme.onSurface)
    }
}

/** Every alert of the servers shown, most urgent first. */
@Composable
internal fun AlertsDialog(alerts: List<uniffi.opnterm_mobile.ServerAlert>, onClose: () -> Unit) {
    androidx.compose.material3.AlertDialog(
        onDismissRequest = onClose,
        title = { Text("Alerts") },
        text = {
            if (alerts.isEmpty()) {
                Text("Nothing needs attention on the servers' monitored hosts.")
            } else {
                LazyColumn(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    items(alerts) { a ->
                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                            StatusDot(if (a.critical) MaterialTheme.colorScheme.error else Connecting)
                            Column {
                                Text(a.host, fontWeight = FontWeight.Medium)
                                Text(a.text, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                        }
                    }
                }
            }
        },
        confirmButton = { TextButton(onClick = onClose) { Text("Close") } },
    )
}
