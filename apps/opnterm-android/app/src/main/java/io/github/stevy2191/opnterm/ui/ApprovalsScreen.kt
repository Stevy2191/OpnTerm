// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import android.text.format.DateUtils
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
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
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import io.github.stevy2191.opnterm.Screen
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.opnterm_mobile.ApprovalKeys
import uniffi.opnterm_mobile.ApprovalRow
import uniffi.opnterm_mobile.ApprovalRuleRow
import uniffi.opnterm_mobile.ApprovalsInfo
import uniffi.opnterm_mobile.ApproverKey
import uniffi.opnterm_mobile.ApproverKeyState

/** One linked server's keys: its id, its email (the account) and what the phone knows. */
private data class AccountKeys(val accountId: String, val email: String, val keys: ApprovalKeys?, val error: String?)

/** "in 40 min", as the desktop shows when a request expires. */
private fun expiresText(nowMs: Long, atMs: Long): String {
    val left = atMs - nowMs
    return when {
        left <= 0 -> "now"
        left < 60_000 -> "in under a minute"
        left < 3_600_000 -> "in ${left / 60_000} min"
        left < 86_400_000 -> "in ${left / 3_600_000} h"
        else -> (left / 86_400_000).let { "in $it day" + if (it == 1L) "" else "s" }
    }
}

@Composable
private fun toneColor(tone: String): Color = when (tone) {
    "ok" -> MaterialTheme.colorScheme.primary
    "bad" -> MaterialTheme.colorScheme.error
    else -> MaterialTheme.colorScheme.onSurfaceVariant
}

/**
 * Approvals (#110): requests waiting for this person's vote, their own
 * (with Cancel), recent ones, and the rules (read-only, but for turning
 * one's own personal rules on or off and deleting them).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ApprovalsScreen(state: AppState) {
    val scope = rememberCoroutineScope()
    var info by remember { mutableStateOf<ApprovalsInfo?>(null) }
    var rules by remember { mutableStateOf<List<ApprovalRuleRow>>(emptyList()) }
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    var deleting by remember { mutableStateOf<ApprovalRuleRow?>(null) }
    var showKeys by rememberSaveable { mutableStateOf(false) }
    var keys by remember { mutableStateOf<List<AccountKeys>>(emptyList()) }
    var trusting by remember { mutableStateOf<Pair<String, ApproverKey>?>(null) }
    val syncing by state.syncing.collectAsStateWithLifecycle()
    val changed by state.approvalsChanged.collectAsStateWithLifecycle()

    fun load(fresh: Boolean) {
        scope.launch {
            val (i, r) = withContext(Dispatchers.IO) {
                if (fresh) runCatching { state.core.refreshApprovals() }
                state.core.approvals() to state.core.approvalRules()
            }
            info = i
            rules = r
            state.reloadApprovalsWaiting()
        }
    }

    /** Runs a blocking call, then reads the lists again. */
    fun act(call: () -> Unit) {
        busy = true
        scope.launch {
            val r = withContext(Dispatchers.IO) { runCatching { call() } }
            busy = false
            error = r.exceptionOrNull()?.let { it.message ?: it.toString() }
            load(fresh = false)
        }
    }

    /** Approvals > Keys: reads the approvers' keys from each signed-in server. */
    fun loadKeys() {
        scope.launch {
            keys = withContext(Dispatchers.IO) {
                state.core.linkedServers().filter { it.status == "signed_in" }.map { s ->
                    val r = runCatching { state.core.approvalKeys(s.id) }
                    AccountKeys(s.id, s.email, r.getOrNull(), r.exceptionOrNull()?.let { it.message ?: it.toString() })
                }
            }
        }
    }

    /** Runs a blocking key call, then reads the keys again. */
    fun keyAct(call: () -> Unit) {
        busy = true
        scope.launch {
            val r = withContext(Dispatchers.IO) { runCatching { call() } }
            busy = false
            error = r.exceptionOrNull()?.let { it.message ?: it.toString() }
            loadKeys()
        }
    }

    LaunchedEffect(Unit) { load(fresh = true) }
    // Again after each sync and each vote from a notification.
    LaunchedEffect(syncing, changed) { if (!syncing) load(fresh = false) }
    BackHandler { state.go(Screen.Tools) }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Approvals") },
                navigationIcon = {
                    IconButton(onClick = { state.go(Screen.Tools) }) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") }
                },
                actions = {
                    IconButton(onClick = { load(fresh = true) }) { Icon(Icons.Filled.Refresh, "Refresh") }
                },
            )
        },
    ) { pad ->
        val i = info
        LazyColumn(
            Modifier.fillMaxSize().padding(pad),
            contentPadding = androidx.compose.foundation.layout.PaddingValues(16.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            error?.let { e -> item(key = "error") { Text(e, color = MaterialTheme.colorScheme.error) } }
            if (i == null) return@LazyColumn
            if (!i.supported) {
                item(key = "unsupported") {
                    Text(
                        "Approvals need a linked server that has them.",
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                return@LazyColumn
            }
            if (i.waiting.isEmpty() && i.mine.isEmpty()) {
                item(key = "empty") {
                    Text(
                        "Nothing is waiting. Actions a rule holds for approval show up here.",
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            if (i.waiting.isNotEmpty()) {
                item(key = "h-waiting") { Heading("Waiting for you") }
                items(i.waiting, key = { "w" + it.accountId + it.id }) { r ->
                    WaitingCard(r, busy) { yes, reason ->
                        act { state.core.voteApproval(r.accountId, r.id, yes, reason) }
                    }
                }
            }
            if (i.mine.isNotEmpty()) {
                item(key = "h-mine") { Heading("Mine") }
                items(i.mine, key = { "m" + it.accountId + it.id }) { r ->
                    RequestCard(r) {
                        TextButton(enabled = !busy, onClick = {
                            // The action held on this phone stops waiting too.
                            if (state.held.value?.ids?.contains(r.id) == true) {
                                state.cancelHeld()
                                load(fresh = false)
                            } else {
                                act { state.core.cancelApprovals(listOf(r.id)) }
                            }
                        }) { Text("Cancel") }
                    }
                }
            }
            if (i.recent.isNotEmpty()) {
                item(key = "h-recent") { Heading("Recent") }
                items(i.recent, key = { "r" + it.accountId + it.id }) { r -> RequestCard(r) {} }
            }
            item(key = "h-rules") { Heading("Rules") }
            item(key = "rules-note") {
                Text(
                    "Rules are made on the desktop or the web page. Here you can turn your own personal rules on or off, or delete them.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            if (rules.isEmpty()) {
                item(key = "rules-empty") {
                    Text("No rules.", color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            items(rules, key = { "rule" + it.accountId + it.id }) { r ->
                ListItem(
                    headlineContent = { Text(r.name) },
                    supportingContent = {
                        Column {
                            Text(r.summary)
                            Text(
                                (if (r.personal) "Personal" else "For everyone") + " · " + r.server,
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    },
                    trailingContent = {
                        if (r.personal) {
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                Switch(
                                    checked = r.on,
                                    enabled = !busy,
                                    onCheckedChange = { on -> act { state.core.setApprovalRuleOn(r.accountId, r.id, on) } },
                                )
                                IconButton(enabled = !busy, onClick = { deleting = r }) { Icon(Icons.Filled.Delete, "Delete") }
                            }
                        } else {
                            Text(if (r.on) "On" else "Off", color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                    },
                )
            }
            item(key = "h-keys") {
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                    Heading("Keys")
                    androidx.compose.foundation.layout.Spacer(Modifier.weight(1f))
                    TextButton(onClick = {
                        showKeys = !showKeys
                        if (showKeys) loadKeys()
                    }) { Text(if (showKeys) "Hide" else "Show") }
                }
            }
            if (showKeys) {
                item(key = "keys-note") {
                    Text(
                        "Requests are sealed to these keys. Compare each fingerprint with its owner (in person or by phone); a key that changes without reason may mean the server was tampered with.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                for (a in keys) {
                    item(key = "keys-" + a.accountId) {
                        KeysCard(
                            a,
                            busy,
                            onCompared = { k, on -> keyAct { state.core.markKeyCompared(a.accountId, k.id, on) } },
                            onTrust = { k -> trusting = a.accountId to k },
                        )
                    }
                }
            }
        }
    }

    trusting?.let { (accountId, k) ->
        AlertDialog(
            onDismissRequest = { trusting = null },
            title = { Text("Trust the new key for ${k.email}?") },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text("Only if ${k.email} confirmed that their OpnTerm shows this fingerprint:")
                    Text(k.fingerprint, fontFamily = FontFamily.Monospace)
                    Text("Requests are then sealed to this key.")
                }
            },
            confirmButton = {
                TextButton(onClick = {
                    trusting = null
                    keyAct { state.core.trustNewKey(accountId, k.id, k.fingerprint) }
                }) { Text("Trust") }
            },
            dismissButton = { TextButton(onClick = { trusting = null }) { Text("Cancel") } },
        )
    }

    deleting?.let { r ->
        AlertDialog(
            onDismissRequest = { deleting = null },
            title = { Text("Delete “${r.name}”?") },
            text = { Text("Actions it holds run without asking again.") },
            confirmButton = {
                TextButton(onClick = {
                    deleting = null
                    act { state.core.deleteApprovalRule(r.accountId, r.id) }
                }) { Text("Delete") }
            },
            dismissButton = { TextButton(onClick = { deleting = null }) { Text("Cancel") } },
        )
    }
}

@Composable
private fun Heading(text: String) {
    Text(text, style = MaterialTheme.typography.titleMedium, modifier = Modifier.padding(top = 8.dp))
}

/** Who asked, from where and when; the rule; the votes; how many and when it expires. */
@Composable
private fun RequestFacts(r: ApprovalRow) {
    val small = MaterialTheme.typography.bodySmall
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    val asked = DateUtils.getRelativeTimeSpanString(r.askedAtMs, System.currentTimeMillis(), DateUtils.MINUTE_IN_MILLIS)
    Text("${r.kind} · ${r.server}", style = small, color = muted)
    Text("Asked by ${r.askedEmail} from ${r.askedFrom}, $asked", style = small, color = muted)
    Text("Rule: ${r.ruleName}", style = small, color = muted)
    r.votes.forEach { Text(it, style = small) }
    val expires = if (r.open) " · expires ${expiresText(System.currentTimeMillis(), r.expiresAtMs)}" else ""
    Text(r.progress + expires, style = small, color = muted)
}

@Composable
private fun Commands(r: ApprovalRow) {
    val text = r.text ?: return
    var shown by rememberSaveable(r.id) { mutableStateOf(false) }
    TextButton(onClick = { shown = !shown }) { Text(if (shown) "Hide the commands" else "Show the commands") }
    if (shown) {
        Text(text, fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodySmall)
    }
}

/** One request waiting for this person's vote: Approve or Deny, with a reason. */
@Composable
private fun WaitingCard(r: ApprovalRow, busy: Boolean, vote: (Boolean, String?) -> Unit) {
    var reason by rememberSaveable(r.id) { mutableStateOf("") }
    Card(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(r.title, style = MaterialTheme.typography.titleSmall)
            RequestFacts(r)
            if (!r.readable) {
                // Sealed for devices this one is not: deny only.
                Text(
                    "This request’s details do not open on this device",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.error,
                )
            }
            Commands(r)
            OutlinedTextField(
                value = reason,
                onValueChange = { reason = it },
                label = { Text("Reason (optional)") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (r.readable) {
                    Button(enabled = !busy, onClick = { vote(true, reason.trim().ifEmpty { null }) }) { Text("Approve") }
                }
                OutlinedButton(enabled = !busy, onClick = { vote(false, reason.trim().ifEmpty { null }) }) { Text("Deny") }
            }
        }
    }
}

/** One of this person's own requests, or a recent one; `actions`: Cancel for an open one. */
@Composable
private fun RequestCard(r: ApprovalRow, actions: @Composable () -> Unit) {
    Card(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(r.title, style = MaterialTheme.typography.titleSmall)
            Text(r.state, style = MaterialTheme.typography.bodyMedium, color = toneColor(r.tone))
            RequestFacts(r)
            Commands(r)
            if (r.open) actions()
        }
    }
}

/** One server's keys: this person's own, then each approver's. */
@Composable
private fun KeysCard(
    a: AccountKeys,
    busy: Boolean,
    onCompared: (ApproverKey, Boolean) -> Unit,
    onTrust: (ApproverKey) -> Unit,
) {
    Card(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(a.email, style = MaterialTheme.typography.titleSmall)
            a.error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            val k = a.keys ?: return@Column
            Text("Your approval key", style = MaterialTheme.typography.labelLarge)
            if (k.mine.isEmpty()) {
                Text("Not opened yet: it shows after the next sync.", color = MaterialTheme.colorScheme.onSurfaceVariant)
            } else {
                Text(k.mine, fontFamily = FontFamily.Monospace)
            }
            Text(
                "Others compare this with what their OpnTerm shows for you.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            if (k.people.isEmpty()) {
                Text("Nobody approves your requests here.", color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            for (p in k.people) {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(p.email, style = MaterialTheme.typography.labelLarge)
                    if (p.fingerprint.isNotEmpty()) Text(p.fingerprint, fontFamily = FontFamily.Monospace)
                    when (val st = p.state) {
                        is ApproverKeyState.New -> Text("Not used yet", color = MaterialTheme.colorScheme.onSurfaceVariant)
                        is ApproverKeyState.Seen -> Row(verticalAlignment = Alignment.CenterVertically) {
                            Text("Seen on this device", Modifier.weight(1f), color = MaterialTheme.colorScheme.onSurfaceVariant)
                            TextButton(enabled = !busy, onClick = { onCompared(p, true) }) { Text("Mark as compared") }
                        }
                        is ApproverKeyState.Compared -> Row(verticalAlignment = Alignment.CenterVertically) {
                            Text("Compared", Modifier.weight(1f))
                            TextButton(enabled = !busy, onClick = { onCompared(p, false) }) { Text("Unmark") }
                        }
                        is ApproverKeyState.Changed -> Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            Text(
                                "This key changed: it was ${st.pinned}, the server now shows ${p.fingerprint}. Compare with ${p.email} before trusting it.",
                                color = MaterialTheme.colorScheme.error,
                            )
                            OutlinedButton(enabled = !busy, onClick = { onTrust(p) }) { Text("Trust the new key") }
                        }
                        is ApproverKeyState.NoKey -> Text("Has not set up approvals yet", color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
            }
        }
    }
}
