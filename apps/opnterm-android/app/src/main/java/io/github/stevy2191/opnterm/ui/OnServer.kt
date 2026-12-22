// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.opnterm_mobile.KeptInfo
import uniffi.opnterm_mobile.ScheduleHost
import uniffi.opnterm_mobile.ScheduledInfo
import uniffi.opnterm_mobile.ScheduledList
import uniffi.opnterm_mobile.ServerPageInfo

/** Buttons a thumb can hit (#117). */
private val TOUCH = 44.dp

private fun fillColour(fill: String): Color = when (fill) {
    "full" -> Color(0xFFD9534F)
    "nearly" -> Connecting
    else -> Connected
}

/**
 * The Sessions tab's "On the server" (#117): the running server sessions
 * of one signed-in account, with the "n of 20" bar, a card per session
 * (End and Attach) and End all detached. End hides the card at once and
 * offers Undo for a few seconds.
 */
@Composable
fun ServerSessionsPane(state: AppState, snackbar: SnackbarHostState, modifier: Modifier = Modifier) {
    val servers by state.servers.collectAsStateWithLifecycle()
    val signedIn = servers.filter { it.status == "signed_in" }
    var accountId by rememberSaveable { mutableStateOf<String?>(null) }
    val account = signedIn.firstOrNull { it.id == accountId } ?: signedIn.firstOrNull()
    val ending by state.ending.collectAsStateWithLifecycle()
    val changed by state.serverChanged.collectAsStateWithLifecycle()
    var info by remember(account?.id) { mutableStateOf<ServerPageInfo?>(null) }
    var error by remember(account?.id) { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()
    if (account == null) {
        Text(
            "Sign in to a server (Settings, Servers) to see the sessions running there.",
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = modifier.padding(24.dp),
        )
        return
    }
    // Other devices' changes show up too: fetched again every 20 s.
    LaunchedEffect(account.id, changed) {
        while (true) {
            withContext(Dispatchers.IO) { runCatching { state.core.serverPage(account.id) } }
                .onSuccess { info = it; error = null }
                .onFailure { error = it.message ?: it.toString() }
            delay(20_000)
        }
    }
    fun end(ids: List<String>, text: String) {
        state.endOnServerLater(account.id, ids)
        scope.launch {
            val r = snackbar.showSnackbar(text, actionLabel = "Undo", duration = SnackbarDuration.Short)
            if (r == SnackbarResult.ActionPerformed) state.undoEnd(ids)
        }
    }
    val i = info
    val shown = i?.sessions?.filter { it.id !in ending }.orEmpty()
    val detached = shown.filter { it.detached }
    LazyColumn(modifier.fillMaxSize(), contentPadding = PaddingValues(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        if (signedIn.size > 1) {
            item(key = "account") {
                Picker(account.email, signedIn.map { it.email to it.id }) { accountId = it }
            }
        }
        error?.let { e -> item(key = "error") { Text(e, color = MaterialTheme.colorScheme.error) } }
        if (i != null) {
            item(key = "summary") {
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text(i.allowed, fontWeight = FontWeight.SemiBold)
                    LinearProgressIndicator(
                        progress = { i.share },
                        color = fillColour(i.fill),
                        modifier = Modifier.fillMaxWidth(),
                    )
                    Text(i.idleLine, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    if (detached.isNotEmpty()) {
                        OutlinedButton(
                            onClick = {
                                val n = detached.size
                                end(detached.map { it.id }, if (n == 1) "Ended 1 detached session" else "Ended $n detached sessions")
                            },
                            modifier = Modifier.heightIn(min = TOUCH),
                        ) { Text("End all detached (${detached.size})") }
                    }
                }
            }
            if (shown.isEmpty()) {
                item(key = "empty") { Text(i.empty, color = MaterialTheme.colorScheme.onSurfaceVariant) }
            }
            items(shown, key = { it.id }) { r ->
                Card(Modifier.fillMaxWidth()) {
                    Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Text(
                                r.host,
                                fontWeight = FontWeight.SemiBold,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f),
                            )
                            Box(Modifier.size(8.dp).background(if (r.detached) ClosedGrey else Connected, CircleShape))
                            Text(
                                " " + r.state,
                                style = MaterialTheme.typography.bodySmall,
                                color = if (r.detached) MaterialTheme.colorScheme.onSurfaceVariant else MaterialTheme.colorScheme.onSurface,
                            )
                        }
                        Text(
                            r.place,
                            fontFamily = FontFamily.Monospace,
                            style = MaterialTheme.typography.bodySmall,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        Text("Started ${r.started}", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.padding(top = 4.dp)) {
                            OutlinedButton(
                                onClick = { end(listOf(r.id), "Ended ${r.host} session") },
                                modifier = Modifier.heightIn(min = TOUCH).weight(1f),
                            ) { Text("End") }
                            r.attachHost?.let { host ->
                                Button(
                                    onClick = { state.attachOnServer(host, r.id) },
                                    modifier = Modifier.heightIn(min = TOUCH).weight(1f),
                                ) { Text("Attach") }
                            }
                        }
                    }
                }
            }
        } else if (error == null) {
            item(key = "asking") { Text("Asking the server…", color = MaterialTheme.colorScheme.onSurfaceVariant) }
        }
    }
}

/**
 * A host's "Kept on the server" part of its page (#117): shown when the
 * server keeps its credential, with its tunnels (Remove, Add tunnel) and
 * Forget.
 */
@Composable
fun KeptOnServerSection(state: AppState, hostId: String) {
    var kept by remember(hostId) { mutableStateOf<KeptInfo?>(null) }
    var error by remember(hostId) { mutableStateOf<String?>(null) }
    var busy by remember(hostId) { mutableStateOf(false) }
    var input by remember(hostId) { mutableStateOf("") }
    var forgetting by remember(hostId) { mutableStateOf(false) }
    var loads by remember(hostId) { mutableStateOf(0) }
    val scope = rememberCoroutineScope()
    LaunchedEffect(hostId, loads) {
        withContext(Dispatchers.IO) { runCatching { state.core.keptOnServer(hostId) } }
            .onSuccess { kept = it }
            .onFailure { error = it.message }
    }
    val k = kept ?: return
    fun call(f: () -> Unit) {
        busy = true
        scope.launch {
            val r = withContext(Dispatchers.IO) { runCatching { f() } }
            busy = false
            r.onSuccess { error = null; loads += 1; state.serverChanged() }
                .onFailure { error = it.message ?: it.toString() }
        }
    }
    // Kept tunnels, once approved when a rule holds them (#110); none
    // kept (stopping them) is never held.
    fun keep(targets: List<String>) {
        if (targets.isEmpty()) {
            call { state.core.setKeptTunnels(hostId, targets) }
            return
        }
        val what = "Keep tunnels on the server"
        val item = uniffi.opnterm_mobile.ApprovalItem(hostId, uniffi.opnterm_mobile.ApprovalAction.Tunnel, what, targets.joinToString(", "), null)
        // Runs on the server, so it does not need this screen.
        state.guard(listOf(item), what) {
            busy = true
            val r = withContext(Dispatchers.IO) { runCatching { state.core.setKeptTunnels(hostId, targets) } }
            busy = false
            r.onSuccess { error = null; loads += 1; state.serverChanged() }
                .onFailure { error = it.message ?: it.toString() }
            r.isSuccess
        }
    }
    HorizontalDivider()
    Text(k.line, style = MaterialTheme.typography.labelMedium)
    k.tunnels.forEach { t ->
        Row(verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text(t.target, fontFamily = FontFamily.Monospace)
                Text(
                    t.state,
                    style = MaterialTheme.typography.bodySmall,
                    color = if (t.failed) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            TextButton(
                enabled = !busy,
                onClick = {
                    val rest = k.tunnels.filter { it.target != t.target }.map { it.target }
                    keep(rest)
                },
            ) { Text("Remove") }
        }
    }
    if (k.ssh) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            OutlinedTextField(
                value = input,
                onValueChange = { input = it },
                placeholder = { Text("host:port") },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            TextButton(
                enabled = !busy && input.isNotBlank(),
                onClick = {
                    val all = k.tunnels.map { it.target } + input.trim()
                    keep(all)
                    input = ""
                },
            ) { Text("Add tunnel") }
        }
    }
    error?.let { Text(it, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall) }
    TextButton(enabled = !busy, onClick = { forgetting = true }) { Text("Forget on the server") }
    if (forgetting) {
        AlertDialog(
            onDismissRequest = { forgetting = false },
            title = { Text("Forget on the server?") },
            text = { Text("The server deletes this host’s credential, with its tunnels and scheduled snippets. Connecting again keeps it again.") },
            confirmButton = {
                TextButton(onClick = {
                    forgetting = false
                    call { state.core.forgetKept(hostId) }
                    kept = null
                }) { Text("Forget") }
            },
            dismissButton = { TextButton(onClick = { forgetting = false }) { Text("Cancel") } },
        )
    }
}

/**
 * Snippets' "On the server" part (#117): the scheduled snippets of every
 * signed-in account, with Run now, Edit, Delete and New scheduled snippet.
 */
@Composable
fun ScheduledSnippets(state: AppState, modifier: Modifier = Modifier) {
    var list by remember { mutableStateOf<ScheduledList?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var loads by remember { mutableStateOf(0) }
    var editing by remember { mutableStateOf<ScheduledInfo?>(null) }
    var adding by remember { mutableStateOf(false) }
    var deleting by remember { mutableStateOf<ScheduledInfo?>(null) }
    val scope = rememberCoroutineScope()
    LaunchedEffect(loads) {
        withContext(Dispatchers.IO) { runCatching { state.core.scheduledSnippets() } }
            .onSuccess { list = it; error = null }
            .onFailure { error = it.message ?: it.toString() }
    }
    fun call(done: String? = null, f: () -> Unit) {
        scope.launch {
            val r = withContext(Dispatchers.IO) { runCatching { f() } }
            r.onSuccess { done?.let { state.toast(it) }; loads += 1 }
                .onFailure { error = it.message ?: it.toString() }
        }
    }
    val l = list
    LazyColumn(modifier.fillMaxSize(), contentPadding = PaddingValues(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        error?.let { e -> item(key = "error") { Text(e, color = MaterialTheme.colorScheme.error) } }
        if (l == null) {
            if (error == null) item(key = "asking") { Text("Asking the server…", color = MaterialTheme.colorScheme.onSurfaceVariant) }
        } else {
            if (l.snippets.isEmpty()) {
                item(key = "empty") {
                    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Text(l.emptyTitle, fontWeight = FontWeight.SemiBold)
                        Text(l.emptyBody, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
            }
            items(l.snippets, key = { it.id }) { s ->
                Card(Modifier.fillMaxWidth()) {
                    Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Text(s.name, fontWeight = FontWeight.SemiBold)
                        Text("on ${s.host} · ${s.describe}", style = MaterialTheme.typography.bodySmall)
                        s.last?.let {
                            Text("last: $it", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                        Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                            TextButton(onClick = { call("Started on the server.") { state.core.runScheduledNow(s.accountId, s.id) } }) { Text("Run now") }
                            TextButton(onClick = { editing = s }) { Text("Edit") }
                            TextButton(onClick = { deleting = s }) { Text("Delete") }
                        }
                    }
                }
            }
            item(key = "new") {
                if (l.hosts.isEmpty()) {
                    Text(
                        l.needs,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                } else {
                    Button(onClick = { adding = true }, modifier = Modifier.heightIn(min = TOUCH)) { Text("New scheduled snippet") }
                }
            }
        }
    }
    if ((adding || editing != null) && l != null) {
        ScheduledEditor(
            existing = editing,
            hosts = l.hosts,
            onDismiss = { adding = false; editing = null },
            onSave = { host, snippetId, every, enabled, done ->
                scope.launch {
                    val r = withContext(Dispatchers.IO) {
                        runCatching { state.core.saveScheduled(host.accountId, editing?.id, host.hostId, snippetId, every, enabled) }
                    }
                    done(r.exceptionOrNull()?.let { it.message ?: it.toString() })
                    if (r.isSuccess) {
                        adding = false
                        editing = null
                        loads += 1
                    }
                }
            },
        )
    }
    deleting?.let { s ->
        AlertDialog(
            onDismissRequest = { deleting = null },
            title = { Text("Delete “${s.name}”?") },
            text = { Text("The server stops running it, and its runs are deleted.") },
            confirmButton = {
                TextButton(onClick = {
                    deleting = null
                    call { state.core.removeScheduled(s.accountId, s.id) }
                }) { Text("Delete") }
            },
            dismissButton = { TextButton(onClick = { deleting = null }) { Text("Cancel") } },
        )
    }
}

@Composable
private fun ScheduledEditor(
    existing: ScheduledInfo?,
    hosts: List<ScheduleHost>,
    onDismiss: () -> Unit,
    onSave: (ScheduleHost, String, String, Boolean, (String?) -> Unit) -> Unit,
) {
    // A deleted host or snippet has to be picked again.
    var host by remember { mutableStateOf(if (existing == null) hosts.first() else hosts.firstOrNull { it.hostId == existing.hostId }) }
    var snippet by remember {
        mutableStateOf(if (existing == null) hosts.first().snippets.first() else host?.snippets?.firstOrNull { it.id == existing.snippetId })
    }
    var every by remember { mutableStateOf(existing?.every ?: "daily 03:30") }
    var enabled by remember { mutableStateOf(existing == null || existing.enabled || existing.turnedOff) }
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(if (existing == null) "New scheduled snippet" else "Edit scheduled snippet") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text("Host", style = MaterialTheme.typography.labelMedium)
                Picker(host?.name ?: "Choose a host", hosts.map { it.name to it }) { h ->
                    host = h
                    snippet = h.snippets.firstOrNull { it.id == snippet?.id }
                }
                Text("Snippet", style = MaterialTheme.typography.labelMedium)
                Picker(snippet?.name ?: "Choose a snippet", (host?.snippets ?: emptyList()).map { it.name to it }) { snippet = it }
                OutlinedTextField(
                    every,
                    { every = it },
                    label = { Text("When") },
                    supportingText = { Text("“every 30m”, “every 2h” or “daily 03:30”") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("On", Modifier.weight(1f))
                    Switch(checked = enabled, onCheckedChange = { enabled = it })
                }
                error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            }
        },
        confirmButton = {
            TextButton(enabled = !busy, onClick = {
                val h = host
                val s = snippet
                if (h == null || s == null) {
                    error = if (h == null) "Choose a host." else "Choose a snippet."
                } else {
                    busy = true
                    onSave(h, s.id, every, enabled) { e -> busy = false; error = e }
                }
            }) { Text("Save") }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}
