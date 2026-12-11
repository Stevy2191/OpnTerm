// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import android.text.format.DateUtils
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import io.github.stevy2191.opnterm.Screen
import uniffi.opnterm_mobile.ServerAlert
import uniffi.opnterm_mobile.ServerInfo
import uniffi.opnterm_mobile.ServerStatusCard

/** One linked server's part of the Alerts screen. */
private sealed interface AlertsPart {
    val server: ServerInfo

    /** Signed in: its alerts, most urgent first (may be none). */
    data class Alerts(override val server: ServerInfo, val card: ServerStatusCard) : AlertsPart

    /** Not signed in, or a server that sends no status: why there is nothing. */
    data class Note(override val server: ServerInfo, val text: String) : AlertsPart
}

/** What each server shown on Home has to say about its monitored hosts. */
private fun alertsParts(servers: List<ServerInfo>, cards: Map<String, ServerStatusCard>, scope: String): List<AlertsPart> =
    servers
        .filter { scope == AppState.SCOPE_ALL || scope == it.id }
        .map { s ->
            val card = cards[s.id]
            when {
                card != null && card.monitoring -> AlertsPart.Alerts(s, card)
                card != null -> AlertsPart.Note(s, "This server does not check your hosts.")
                s.status == "signed_in" -> AlertsPart.Note(s, "This server does not send alerts. It needs OpnTerm server 0.4.9 or later.")
                s.status == "locked" -> AlertsPart.Note(s, "Unlock to see this server's alerts.")
                s.status == "offline" -> AlertsPart.Note(s, "The server cannot be reached.")
                s.status == "connecting" -> AlertsPart.Note(s, "Connecting…")
                else -> AlertsPart.Note(s, "Sign in to see this server's alerts.")
            }
        }

/** "5 minutes ago". */
private fun ago(ms: Long): String =
    DateUtils.getRelativeTimeSpanString(ms, System.currentTimeMillis(), DateUtils.MINUTE_IN_MILLIS).toString()

/**
 * Tools > Alerts (#109): the hosts the linked servers monitor that need
 * attention: host, what is wrong, since when. Refresh reads them again; a
 * tap opens the host's Metrics.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AlertsScreen(state: AppState) {
    val servers by state.servers.collectAsStateWithLifecycle()
    val cards by state.serverCards.collectAsStateWithLifecycle()
    val scope by state.scope.collectAsStateWithLifecycle()
    BackHandler { state.go(Screen.Tools) }
    // Read on open and every minute while shown, as Hosts does.
    LaunchedEffect(servers.map { it.id to it.status }) {
        while (true) {
            state.reloadServerCards()
            kotlinx.coroutines.delay(60_000)
        }
    }
    val parts = alertsParts(servers, cards, scope)
    val several = parts.size > 1
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Alerts") },
                navigationIcon = {
                    IconButton(onClick = { state.go(Screen.Tools) }) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back")
                    }
                },
                actions = {
                    IconButton(onClick = { state.reloadServerCards() }, modifier = Modifier.testTag("alerts-refresh")) {
                        Icon(Icons.Filled.Refresh, "Refresh")
                    }
                },
            )
        },
    ) { pad ->
        val none = parts.all { it is AlertsPart.Alerts && it.card.alerts.isEmpty() }
        if (parts.isEmpty() || none) {
            Column(
                Modifier.fillMaxSize().padding(pad).padding(32.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Text(
                    if (parts.isEmpty()) "Link a server to see its alerts." else "Nothing needs attention on the monitored hosts.",
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    textAlign = TextAlign.Center,
                )
            }
            return@Scaffold
        }
        LazyColumn(Modifier.fillMaxSize().padding(pad), contentPadding = PaddingValues(vertical = 8.dp)) {
            for (part in parts) {
                if (several) {
                    item(key = "title:${part.server.id}") {
                        Text(
                            AppState.serverLabel(part.server),
                            style = MaterialTheme.typography.titleSmall,
                            color = MaterialTheme.colorScheme.primary,
                            modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 16.dp, bottom = 4.dp),
                        )
                    }
                }
                when (part) {
                    is AlertsPart.Note -> item(key = "note:${part.server.id}") {
                        Text(
                            part.text,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                        )
                    }
                    is AlertsPart.Alerts -> if (part.card.alerts.isEmpty()) {
                        item(key = "none:${part.server.id}") {
                            Text(
                                "Nothing needs attention.",
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                            )
                        }
                    } else {
                        items(part.card.alerts) { a -> AlertRow(state, a) }
                    }
                }
            }
        }
    }
}

@Composable
private fun AlertRow(state: AppState, a: ServerAlert) {
    ListItem(
        leadingContent = { StatusDot(if (a.critical) MaterialTheme.colorScheme.error else Connecting) },
        headlineContent = { Text(a.host) },
        supportingContent = {
            Text(a.sinceMs?.let { "${a.text} · started ${ago(it)}" } ?: a.text)
        },
        // The host's Metrics when this phone has the host, else the host.
        modifier = Modifier.clickable {
            if (state.hosts.value.any { it.id == a.hostId }) state.go(Screen.Metrics(a.hostId)) else state.openLink("opnterm://host/${a.hostId}")
        },
    )
}
