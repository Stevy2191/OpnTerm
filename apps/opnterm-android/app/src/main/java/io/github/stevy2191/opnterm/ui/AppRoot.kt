// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.ui.unit.dp
import androidx.compose.material3.MaterialTheme
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import io.github.stevy2191.opnterm.Screen

@Composable
fun AppRoot(state: AppState, screen: Screen, activity: FragmentActivity) {
    Surface(Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.background) {
        androidx.compose.foundation.layout.Box(Modifier.fillMaxSize()) {
            Screens(state, screen, activity)
            // An action a rule holds for approval (#110), over every screen.
            HeldBanner(state, Modifier.align(androidx.compose.ui.Alignment.TopCenter))
        }
    }
}

/** The tabs that open sessions. */
private val sessionTabs = listOf(Screen.Home, Screen.Dashboard, Screen.Hosts, Screen.Sessions, Screen.Search)

@Composable
private fun Screens(state: AppState, screen: Screen, activity: FragmentActivity) {
    val shared by state.shared.collectAsStateWithLifecycle()
    val pick = shared
    if (pick != null && pick.hostId == null && state.core.isUnlocked()) {
        ShareDialog(state)
    }
    ServerCloseDialogs(state)
    ReattachDialog(state)
    HandOverDialog(state)
    WentBackDialog(state)
    SharedDialogs(state)
    // The tab a session was opened from keeps its place (scroll, search)
    // while the session shows; another tab or the lock forgets it.
    val kept = androidx.compose.runtime.saveable.rememberSaveableStateHolder()
    LaunchedEffect(screen) {
        if (isTab(screen) || screen == Screen.Unlock) {
            sessionTabs.filter { it != screen }.forEach { kept.removeState(it.toString()) }
        }
    }
    // The bottom bar's screens draw above it.
    if (isTab(screen)) {
        androidx.compose.material3.Scaffold(bottomBar = { TabBar(state, screen) }) { pad ->
            androidx.compose.foundation.layout.Box(
                Modifier.padding(pad).consumeWindowInsets(pad),
            ) {
                if (screen in sessionTabs) {
                    kept.SaveableStateProvider(screen.toString()) { Tab(state, screen) }
                } else {
                    Tab(state, screen)
                }
            }
        }
        return
    }
    when (screen) {
        Screen.Setup -> SetupScreen(state)
        is Screen.Recovery -> RecoveryScreen(state, screen, activity)
        Screen.Unlock -> UnlockScreen(state, activity)
        Screen.Home, Screen.Dashboard, Screen.Hosts, Screen.Snippets, Screen.Networks, Screen.Servers, is Screen.Members,
        Screen.Credentials, is Screen.Credential, Screen.Sessions, Screen.Tools, Screen.Settings, is Screen.SettingsPage, Screen.Search -> {}
        is Screen.Tmux -> {
            val hosts by state.hosts.collectAsStateWithLifecycle()
            val host = hosts.find { it.id == screen.hostId }
            if (host != null) {
                TmuxScreen(state, host, screen.pick)
            } else {
                LaunchedEffect(Unit) { state.leaveSession() }
            }
        }
        is Screen.Services -> {
            val hosts by state.hosts.collectAsStateWithLifecycle()
            val host = hosts.find { it.id == screen.hostId }
            if (host != null) {
                ServicesScreen(state, host)
            } else {
                LaunchedEffect(Unit) { state.go(Screen.Tools) }
            }
        }
        is Screen.Docker -> {
            val hosts by state.hosts.collectAsStateWithLifecycle()
            val host = hosts.find { it.id == screen.hostId }
            if (host != null) {
                DockerScreen(state, host)
            } else {
                LaunchedEffect(Unit) { state.go(Screen.Tools) }
            }
        }
        Screen.Scripts -> ScriptsScreen(state)
        is Screen.Runs -> RunsScreen(state, screen.scriptId)
        Screen.Destinations -> DestinationsScreen(state)
        Screen.Notifications -> NotificationsScreen(state, activity)
        Screen.Notices -> NoticesScreen(state)
        Screen.Approvals -> ApprovalsScreen(state)
        Screen.Alerts -> AlertsScreen(state)
        is Screen.Tunnels -> {
            val hosts by state.hosts.collectAsStateWithLifecycle()
            val host = hosts.find { it.id == screen.hostId }
            if (host != null) {
                TunnelsScreen(state, host)
            } else {
                LaunchedEffect(Unit) { state.go(Screen.Tools) }
            }
        }
        is Screen.Metrics -> {
            val hosts by state.hosts.collectAsStateWithLifecycle()
            val host = hosts.find { it.id == screen.hostId }
            if (host != null) {
                MetricsScreen(state, host)
            } else {
                LaunchedEffect(Unit) { state.go(Screen.Tools) }
            }
        }
        is Screen.Files -> {
            val sessions by state.sessions.sessions.collectAsStateWithLifecycle()
            val open = sessions.find { it.id == screen.sessionId }
            if (open != null) {
                FilesScreen(state, open, screen.fromTools)
            } else {
                LaunchedEffect(Unit) { state.go(if (state.core.isUnlocked()) Screen.Tools else Screen.Unlock) }
            }
        }
        is Screen.Terminal -> {
            val sessions by state.sessions.sessions.collectAsStateWithLifecycle()
            val open = sessions.find { it.id == screen.sessionId }
            if (open != null) {
                TerminalScreen(state, open)
            } else {
                LaunchedEffect(Unit) { if (state.core.isUnlocked()) state.leaveSession() else state.go(Screen.Unlock) }
            }
        }
    }
}

@Composable
private fun Tab(state: AppState, screen: Screen) {
    when (screen) {
        Screen.Home -> {
            LaunchedEffect(Unit) { state.reloadHosts() }
            HomeScreen(state)
        }
        Screen.Dashboard -> DashboardScreen(state)
        Screen.Hosts -> {
            LaunchedEffect(Unit) { state.reloadHosts() }
            HostsScreen(state)
        }
        Screen.Snippets -> SnippetsScreen(state)
        Screen.Networks -> NetworksScreen(state)
        Screen.Servers -> ServersScreen(state)
        is Screen.Members -> MembersScreen(state, screen.workspaceId)
        Screen.Credentials -> CredentialsScreen(state)
        is Screen.Credential -> CredentialDetailScreen(state, screen.id)
        Screen.Sessions -> SessionsScreen(state)
        Screen.Tools -> ToolsScreen(state)
        Screen.Settings -> SettingsScreen(state)
        is Screen.SettingsPage -> SettingsPageScreen(state, screen)
        Screen.Search -> SearchScreen(state)
        else -> {}
    }
}

/** "Paste into which host?" for images shared to OpnTerm (#94). */
@Composable
private fun ShareDialog(state: AppState) {
    val hosts by state.hosts.collectAsStateWithLifecycle()
    val open by state.sessions.sessions.collectAsStateWithLifecycle()
    LaunchedEffect(Unit) { state.reloadHosts() }
    val openIds = open.map { it.host.id }.toSet()
    val ssh = hosts.filter { it.protocol.equals("ssh", ignoreCase = true) }
        .sortedBy { if (it.id in openIds) 0 else 1 }
    androidx.compose.material3.AlertDialog(
        onDismissRequest = { state.dropShared() },
        title = { androidx.compose.material3.Text("Paste in which host?") },
        text = {
            androidx.compose.foundation.lazy.LazyColumn {
                items(ssh.size) { i ->
                    val h = ssh[i]
                    androidx.compose.material3.ListItem(
                        headlineContent = { androidx.compose.material3.Text(h.name) },
                        supportingContent = {
                            androidx.compose.material3.Text(if (h.id in openIds) "Open" else h.address)
                        },
                        modifier = Modifier.clickable { state.shareTo(h) },
                    )
                }
            }
        },
        confirmButton = {},
        dismissButton = {
            androidx.compose.material3.TextButton(onClick = { state.dropShared() }) {
                androidx.compose.material3.Text("Cancel")
            }
        },
    )
}

/** "Waiting for approval: <title>" with Cancel, while a held action waits (#110). */
@Composable
private fun HeldBanner(state: AppState, modifier: Modifier) {
    val held by state.held.collectAsStateWithLifecycle()
    val h = held ?: return
    androidx.compose.material3.Card(
        modifier
            .windowInsetsPadding(WindowInsets.statusBars)
            .padding(horizontal = 12.dp, vertical = 8.dp)
            .fillMaxWidth(),
        colors = androidx.compose.material3.CardDefaults.cardColors(
            containerColor = MaterialTheme.colorScheme.secondaryContainer,
        ),
        elevation = androidx.compose.material3.CardDefaults.cardElevation(defaultElevation = 6.dp),
    ) {
        androidx.compose.foundation.layout.Row(
            Modifier.padding(start = 16.dp, end = 8.dp, top = 4.dp, bottom = 4.dp),
            verticalAlignment = androidx.compose.ui.Alignment.CenterVertically,
        ) {
            androidx.compose.material3.Text(
                "Waiting for approval: ${h.title}",
                modifier = Modifier.weight(1f).clickable { state.go(Screen.Approvals) },
                style = MaterialTheme.typography.bodyMedium,
            )
            androidx.compose.material3.TextButton(onClick = { state.cancelHeld() }) {
                androidx.compose.material3.Text("Cancel")
            }
        }
    }
}
