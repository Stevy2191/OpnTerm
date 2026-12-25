// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import uniffi.opnterm_mobile.HostInfo
import uniffi.opnterm_mobile.HostShareInfo
import uniffi.opnterm_mobile.HostSharesInfo
import uniffi.opnterm_mobile.hostSharedNote
import uniffi.opnterm_mobile.leaveHostQuestion

/** "Share host\u2026" (#131): who else uses one host of a server workspace. */
@Composable
internal fun ShareHostDialog(state: AppState, host: HostInfo, onDismiss: () -> Unit) {
    val busy by state.busy.collectAsStateWithLifecycle()
    val error by state.error.collectAsStateWithLifecycle()
    var page by remember { mutableStateOf<HostSharesInfo?>(null) }
    var note by remember { mutableStateOf<String?>(null) }
    var name by remember { mutableStateOf("") }
    // The share whose end waits for a yes.
    var ending by remember { mutableStateOf<HostShareInfo?>(null) }

    LaunchedEffect(host.id) { state.hostShares(host.id) { page = it } }

    fun end(s: HostShareInfo) {
        note = null
        state.endHostShare(host.id, s.id) { page = it }
    }

    val asked = ending
    val q = asked?.question
    if (asked != null && q != null) {
        AlertDialog(
            onDismissRequest = { ending = null },
            title = { Text(q.title) },
            text = { Text(q.body) },
            confirmButton = { TextButton(onClick = { ending = null; end(asked) }) { Text(q.yes) } },
            dismissButton = { TextButton(onClick = { ending = null }) { Text("Cancel") } },
        )
        return
    }
    val p = page
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Share ${host.name}") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                note?.let { Text(it, modifier = Modifier.testTag("share-host-note")) }
                if (p == null) {
                    if (busy) Text("Loading\u2026")
                    return@Column
                }
                p.empty?.let { Text(it) }
                p.shares.forEach { s ->
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Column(Modifier.weight(1f)) {
                            Text(s.name)
                            Text(s.note, style = MaterialTheme.typography.bodySmall)
                        }
                        TextButton(enabled = !busy, onClick = { if (s.question == null) end(s) else ending = s }) { Text(s.end) }
                    }
                }
                val why = p.whyNot
                if (why != null) {
                    Text(why, style = MaterialTheme.typography.bodySmall)
                } else {
                    OutlinedTextField(
                        name, { name = it.trim() },
                        label = { Text("User name or email") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth().testTag("share-host-name"),
                    )
                    Text(p.note, style = MaterialTheme.typography.bodySmall)
                }
            }
        },
        confirmButton = {
            if (p != null && p.whyNot == null) {
                TextButton(
                    enabled = !busy && name.isNotEmpty(),
                    onClick = {
                        note = null
                        state.shareHost(host.id, name) {
                            page = it
                            name = ""
                            note = hostSharedNote()
                        }
                    },
                    modifier = Modifier.testTag("share-host-send"),
                ) { Text("Share") }
            }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Done") } },
        modifier = Modifier.testTag("share-host"),
    )
}

/** Asks, then removes a host someone else shared from "Shared with me". */
@Composable
internal fun LeaveHostDialog(state: AppState, host: HostInfo, onDismiss: () -> Unit) {
    val q = remember(host.id) { leaveHostQuestion(host.name) }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(q.title) },
        text = { Text(q.body) },
        confirmButton = { TextButton(onClick = { onDismiss(); state.leaveHost(host.id) }) { Text(q.yes) } },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}
