// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import android.text.format.DateUtils
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Search
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import io.github.stevy2191.opnterm.Screen
import io.github.stevy2191.opnterm.session.OpenSession
import io.github.stevy2191.opnterm.session.SessionStatus
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.opnterm_mobile.KeyPage
import uniffi.opnterm_mobile.RunHistoryFilter
import uniffi.opnterm_mobile.SnippetInfo
import uniffi.opnterm_mobile.keyPageTitle
import uniffi.opnterm_mobile.keyPages

private enum class PlusTab(val title: String) { KEYBOARD("KEYBOARD"), SNIPPETS("SNIPPETS"), HISTORY("HISTORY") }

/**
 * The `+` panel, in the place of the soft keyboard: Keyboard (every page
 * of keys as a grid), Snippets (search, sent to this session or every
 * open one) and History (search, Clear).
 */
@Composable
fun PlusPanel(
    state: AppState,
    open: OpenSession,
    keysOf: (KeyPage) -> List<uniffi.opnterm_mobile.KeyDef>,
    handler: KeyHandler,
    modifier: Modifier = Modifier,
) {
    var tab by rememberSaveable { mutableStateOf(PlusTab.KEYBOARD) }
    Column(modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surfaceVariant)) {
        Row(Modifier.fillMaxWidth()) {
            for (t in PlusTab.entries) {
                val on = t == tab
                Box(
                    Modifier
                        .weight(1f)
                        .height(40.dp)
                        .clickable { tab = t },
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        t.title,
                        style = MaterialTheme.typography.labelMedium,
                        color = if (on) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    if (on) {
                        Box(Modifier.align(Alignment.BottomCenter).fillMaxWidth().height(2.dp).background(MaterialTheme.colorScheme.primary))
                    }
                }
            }
        }
        HorizontalDivider(color = MaterialTheme.colorScheme.outline)
        when (tab) {
            PlusTab.KEYBOARD -> KeyboardTab(state, keysOf, handler)
            PlusTab.SNIPPETS -> SnippetsTab(state, open)
            PlusTab.HISTORY -> HistoryTab(state)
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun KeyboardTab(state: AppState, keysOf: (KeyPage) -> List<uniffi.opnterm_mobile.KeyDef>, handler: KeyHandler) {
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(horizontal = 12.dp, vertical = 4.dp)) {
        for (page in keyPages()) {
            Text(
                keyPageTitle(page),
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(top = 10.dp, bottom = 6.dp),
            )
            FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                for (k in keysOf(page)) KeyTile(k, handler.active(k), height = 38.dp) { handler.press(k) }
            }
        }
        Text(
            "Change these keys in Settings › Keyboard",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.fillMaxWidth().padding(vertical = 10.dp).clickable { state.go(Screen.Settings) },
            textAlign = androidx.compose.ui.text.style.TextAlign.Center,
        )
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun SnippetsTab(state: AppState, open: OpenSession) {
    val snippets by state.snippets.collectAsStateWithLifecycle()
    val sessions by state.sessions.sessions.collectAsStateWithLifecycle()
    var query by rememberSaveable { mutableStateOf("") }
    var toAll by rememberSaveable { mutableStateOf(false) }
    var sending by remember { mutableStateOf<SnippetInfo?>(null) }
    LaunchedEffect(Unit) { state.reloadSnippets() }
    val connected = sessions.filter { it.status.value == SessionStatus.Connected }
    val others = connected.count { it.id != open.id }
    // Only the snippets for every host or for this one.
    val shown = snippets.filter { (it.hostIds.isEmpty() || open.host.id in it.hostIds) }.filter {
        val q = query.trim()
        q.isEmpty() || it.name.contains(q, true) || it.body.contains(q, true) || it.folder.contains(q, true)
    }
    fun targets() = if (toAll) connected else listOf(open)
    Column(Modifier.fillMaxSize().padding(horizontal = 12.dp)) {
        OutlinedTextField(
            value = query,
            onValueChange = { query = it },
            leadingIcon = { Icon(Icons.Filled.Search, null) },
            placeholder = { Text("Search snippets") },
            singleLine = true,
            modifier = Modifier.fillMaxWidth().padding(top = 6.dp),
        )
        Row(Modifier.padding(vertical = 4.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Text("Send to", style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            FilterChip(selected = !toAll, onClick = { toAll = false }, label = { Text("This session") })
            FilterChip(selected = toAll, onClick = { toAll = true }, label = { Text("All open" + if (others > 0) " (${connected.size})" else "") })
        }
        // Above the list: on a small screen the short panel clips whatever is below it.
        TextButton(onClick = { state.go(Screen.Snippets) }) { Text("Manage snippets") }
        if (shown.isEmpty()) {
            Text(
                if (snippets.isEmpty()) "No snippets yet. Add them under Snippets." else "No snippet matches.",
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(vertical = 12.dp),
            )
        }
        LazyColumn(Modifier.weight(1f)) {
            items(shown, key = { it.id }) { sn ->
                Column(
                    Modifier.fillMaxWidth().clickable {
                        if (sn.placeholders.isEmpty()) state.sendSnippet(sn, emptyMap(), targets()) else sending = sn
                    }.padding(vertical = 8.dp),
                ) {
                    Text(sn.name, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    Text(
                        sn.body.lineSequence().take(2).joinToString("\n"),
                        style = MaterialTheme.typography.bodySmall,
                        fontFamily = androidx.compose.ui.text.font.FontFamily.Monospace,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                HorizontalDivider(color = MaterialTheme.colorScheme.outline)
            }
        }
    }
    sending?.let { sn ->
        // Where it goes is the toggle's: the dialog only asks for the values.
        SendSnippetDialog(
            snippet = sn,
            otherSessions = 0,
            onDismiss = { sending = null },
            onSend = { values, _ ->
                state.sendSnippet(sn, values, targets())
                sending = null
            },
        )
    }
}

@Composable
private fun HistoryTab(state: AppState) {
    var query by rememberSaveable { mutableStateOf("") }
    var clearing by remember { mutableStateOf(false) }
    var revision by remember { mutableStateOf(0) }
    val scope = rememberCoroutineScope()
    val runs by produceState(emptyList<uniffi.opnterm_mobile.RunSummary>(), query, revision) {
        value = withContext(Dispatchers.IO) {
            runCatching { state.core.runHistory(RunHistoryFilter(null, null, null, false, query.trim())).runs }.getOrDefault(emptyList())
        }
    }
    Column(Modifier.fillMaxSize().padding(horizontal = 12.dp)) {
        Row(Modifier.padding(top = 6.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            OutlinedTextField(
                value = query,
                onValueChange = { query = it },
                leadingIcon = { Icon(Icons.Filled.Search, null) },
                placeholder = { Text("Search history") },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            TextButton(enabled = runs.isNotEmpty(), onClick = { clearing = true }) { Text("Clear") }
        }
        if (runs.isEmpty()) {
            Text("Nothing here yet.", color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(vertical = 12.dp))
        }
        LazyColumn(Modifier.weight(1f)) {
            items(runs, key = { it.id }) { r ->
                Column(Modifier.fillMaxWidth().padding(vertical = 8.dp)) {
                    Text(r.title, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    Text(
                        listOf(r.hosts, r.outcome, DateUtils.getRelativeTimeSpanString(r.startedMs, System.currentTimeMillis(), DateUtils.MINUTE_IN_MILLIS).toString())
                            .filter { it.isNotBlank() }.joinToString(" · "),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                HorizontalDivider(color = MaterialTheme.colorScheme.outline)
            }
        }
    }
    if (clearing) {
        AlertDialog(
            onDismissRequest = { clearing = false },
            title = { Text("Clear run history?") },
            text = {
                Text(
                    "Deletes every run on this phone and, for your server accounts, on the server and their other " +
                        "devices. Runs still going and scheduled runs stay. This can't be undone.",
                )
            },
            confirmButton = {
                TextButton(onClick = {
                    clearing = false
                    scope.launch {
                        withContext(Dispatchers.IO) { runCatching { state.core.clearRunHistory() } }
                        revision++
                    }
                }) { Text("Clear") }
            },
            dismissButton = { TextButton(onClick = { clearing = false }) { Text("Cancel") } },
        )
    }
}
