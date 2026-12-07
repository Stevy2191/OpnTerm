// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.MaterialTheme
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import io.github.stevy2191.opnterm.Screen

@Composable
fun AppRoot(state: AppState, screen: Screen, activity: FragmentActivity) {
    Surface(Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.background) {
        when (screen) {
            Screen.Setup -> SetupScreen(state)
            is Screen.Recovery -> RecoveryScreen(state, screen, activity)
            Screen.Unlock -> UnlockScreen(state, activity)
            Screen.Hosts -> {
                LaunchedEffect(Unit) { state.reloadHosts() }
                HostsScreen(state)
            }
            Screen.Snippets -> SnippetsScreen(state)
            Screen.Networks -> NetworksScreen(state)
            Screen.Servers -> ServersScreen(state)
            is Screen.Tmux -> {
                val hosts by state.hosts.collectAsStateWithLifecycle()
                val host = hosts.find { it.id == screen.hostId }
                if (host != null) {
                    TmuxScreen(state, host, screen.pick)
                } else {
                    LaunchedEffect(Unit) { state.go(Screen.Hosts) }
                }
            }
            is Screen.Terminal -> {
                val sessions by state.sessions.sessions.collectAsStateWithLifecycle()
                val open = sessions.find { it.id == screen.sessionId }
                if (open != null) {
                    TerminalScreen(state, open)
                } else {
                    LaunchedEffect(Unit) { state.go(if (state.core.isUnlocked()) Screen.Hosts else Screen.Unlock) }
                }
            }
        }
    }
}
