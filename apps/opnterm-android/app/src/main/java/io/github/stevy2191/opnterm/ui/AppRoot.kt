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
import androidx.compose.material3.MaterialTheme
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import io.github.stevy2191.opnterm.Screen

@Composable
fun AppRoot(state: AppState, screen: Screen, activity: FragmentActivity) {
    Surface(Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.background) {
        val shared by state.shared.collectAsStateWithLifecycle()
        val pick = shared
        if (pick != null && pick.hostId == null && state.core.isUnlocked()) {
            ShareDialog(state)
        }
        ServerCloseDialogs(state)
        ReattachDialog(state)
        // The bottom bar's screens draw above it.
        if (isTab(screen)) {
            androidx.compose.material3.Scaffold(bottomBar = { TabBar(state, screen) }) { pad ->
                androidx.compose.foundation.layout.Box(
                    Modifier.padding(pad).consumeWindowInsets(pad),
                ) { Tab(state, screen) }
            }
            return@Surface
        }
        when (screen) {
            Screen.Setup -> SetupScreen(state)
            is Screen.Recovery -> RecoveryScreen(state, screen, activity)
            Screen.Unlock -> UnlockScreen(state, activity)
            Screen.Home, Screen.Hosts, Screen.Snippets, Screen.Networks, Screen.Servers,
            Screen.Sessions, Screen.Tools, Screen.Settings, Screen.Search -> {}
            is Screen.Tmux -> {
                val hosts by state.hosts.collectAsStateWithLifecycle()
                val host = hosts.find { it.id == screen.hostId }
                if (host != null) {
                    TmuxScreen(state, host, screen.pick)
                } else {
                    LaunchedEffect(Unit) { state.go(Screen.Home) }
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
                    LaunchedEffect(Unit) { state.go(if (state.core.isUnlocked()) Screen.Home else Screen.Unlock) }
                }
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
        Screen.Hosts -> {
            LaunchedEffect(Unit) { state.reloadHosts() }
            HostsScreen(state)
        }
        Screen.Snippets -> SnippetsScreen(state)
        Screen.Networks -> NetworksScreen(state)
        Screen.Servers -> ServersScreen(state)
        Screen.Sessions -> SessionsScreen(state)
        Screen.Tools -> ToolsScreen(state)
        Screen.Settings -> SettingsScreen(state)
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
