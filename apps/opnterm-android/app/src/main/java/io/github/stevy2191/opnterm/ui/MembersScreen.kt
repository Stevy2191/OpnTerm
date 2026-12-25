// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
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
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import io.github.stevy2191.opnterm.Screen
import uniffi.opnterm_mobile.MemberInfo
import uniffi.opnterm_mobile.MembersAct
import uniffi.opnterm_mobile.MembersInfo
import uniffi.opnterm_mobile.MembersQuestion
import uniffi.opnterm_mobile.memberRoles

/** Members of a server workspace (#131): who is in it, inviting, leaving. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun MembersScreen(state: AppState, workspaceId: String) {
    val workspaces by state.workspaces.collectAsStateWithLifecycle()
    val busy by state.busy.collectAsStateWithLifecycle()
    val error by state.error.collectAsStateWithLifecycle()
    val roles = remember { memberRoles() }
    var page by remember { mutableStateOf<MembersInfo?>(null) }
    var note by remember { mutableStateOf<String?>(null) }
    var name by rememberSaveable { mutableStateOf("") }
    var role by rememberSaveable { mutableStateOf("User") }
    var showLog by rememberSaveable { mutableStateOf(false) }
    // What waits for a yes: the question, the act, and whom it is about.
    var asking by remember { mutableStateOf<Triple<MembersQuestion, MembersAct, String>?>(null) }
    val back = { state.go(Screen.SettingsPage("workspaces")) }

    LaunchedEffect(workspaceId) { state.loadMembers(workspaceId) { page = it } }
    BackHandler { back() }

    fun act(what: MembersAct, member: String) {
        note = null
        state.membersAct(workspaceId, what, member) { done ->
            note = done.note
            if (what is MembersAct.Invite) name = ""
            val next = done.page
            if (next == null) back() else page = next
        }
    }

    fun ask(what: MembersAct, member: String = "") {
        state.membersQuestion(workspaceId, what, member) { q ->
            if (q == null) act(what, member) else asking = Triple(q, what, member)
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = {
                    Column {
                        Text("Members")
                        workspaces.firstOrNull { it.id == workspaceId }?.let {
                            Text(it.name, style = MaterialTheme.typography.bodySmall)
                        }
                    }
                },
                navigationIcon = {
                    IconButton(onClick = back) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") }
                },
            )
        },
    ) { pad ->
        LazyColumn(
            Modifier.fillMaxSize().padding(pad).testTag("members"),
            contentPadding = PaddingValues(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            error?.let { item { Text(it, color = MaterialTheme.colorScheme.error) } }
            note?.let { item { Text(it, modifier = Modifier.testTag("members-note")) } }
            val p = page
            if (p == null) {
                if (busy) item { Text("Loading\u2026", color = MaterialTheme.colorScheme.onSurfaceVariant) }
                return@LazyColumn
            }
            p.empty?.let { item { Text(it, color = MaterialTheme.colorScheme.onSurfaceVariant) } }
            items(p.members, key = { it.id }) { m ->
                MemberRow(
                    m,
                    busy,
                    onRole = { ask(MembersAct.SetRole(m.id, it), m.name) },
                    onRemove = { ask(MembersAct.Remove(m.id), m.name) },
                )
            }
            items(p.invites, key = { it.id }) { i ->
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f)) {
                        Text(i.name)
                        Quiet(i.note)
                    }
                    TextButton(enabled = !busy, onClick = { ask(MembersAct.Withdraw(i.id)) }) { Text("Withdraw") }
                }
            }
            p.notices?.let { on ->
                item {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Column(Modifier.weight(1f)) {
                            Text(p.noticesLabel)
                            Quiet(p.noticesNote)
                        }
                        Switch(on, { act(MembersAct.Notices(it), "") }, enabled = !busy, modifier = Modifier.testTag("members-notices"))
                    }
                }
            }
            if (p.canManage) {
                item {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text("Invite", style = MaterialTheme.typography.labelLarge)
                        OutlinedTextField(
                            name, { name = it.trim() },
                            label = { Text("User name or email") },
                            singleLine = true,
                            modifier = Modifier.fillMaxWidth().testTag("invite-name"),
                        )
                        Picker(role, roles.map { it.label to it.label }) { role = it }
                        roles.firstOrNull { it.label == role }?.let { Quiet(it.text) }
                        Button(
                            enabled = !busy && name.isNotEmpty(),
                            onClick = { ask(MembersAct.Invite(name, role)) },
                            modifier = Modifier.testTag("invite-send"),
                        ) { Text("Invite") }
                    }
                }
            }
            if (p.log.isNotEmpty()) {
                item {
                    TextButton(onClick = { showLog = !showLog }) { Text(if (showLog) "Hide activity" else "Show activity") }
                }
                if (showLog) items(p.log) { Quiet(it) }
            }
            if (p.canLeave) {
                item { TextButton(enabled = !busy, onClick = { ask(MembersAct.Leave) }) { Text("Leave\u2026") } }
            }
            if (p.canDelete) {
                item {
                    TextButton(enabled = !busy, onClick = { ask(MembersAct.Delete) }) {
                        Text("Delete workspace\u2026", color = MaterialTheme.colorScheme.error)
                    }
                }
            }
        }
    }

    asking?.let { (q, what, member) ->
        AlertDialog(
            onDismissRequest = { asking = null },
            title = { Text(q.title) },
            text = { Text(q.body) },
            confirmButton = {
                TextButton(onClick = { asking = null; act(what, member) }, modifier = Modifier.testTag("members-yes")) { Text(q.yes) }
            },
            dismissButton = { TextButton(onClick = { asking = null }) { Text("Cancel") } },
        )
    }
}

@Composable
private fun Quiet(text: String) {
    Text(text, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

@Composable
private fun MemberRow(m: MemberInfo, busy: Boolean, onRole: (String) -> Unit, onRemove: () -> Unit) {
    Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.testTag("member")) {
        Column(Modifier.weight(1f)) {
            Text(m.name)
            Quiet(if (m.canChangeRole) m.note else "${m.role} \u00b7 ${m.note}")
            if (m.canChangeRole) {
                Picker(m.role, memberRoles().map { it.label to it.label }) { if (it != m.role) onRole(it) }
            }
        }
        if (m.canRemove) TextButton(enabled = !busy, onClick = onRemove) { Text("Remove") }
    }
}

/** An invitation to a shared workspace, and what a sync removed here. */
@Composable
fun SharedDialogs(state: AppState) {
    val told by state.told.collectAsStateWithLifecycle()
    val invitation by state.invitation.collectAsStateWithLifecycle()
    val busy by state.busy.collectAsStateWithLifecycle()
    val gone = told
    if (gone != null) {
        AlertDialog(
            onDismissRequest = { state.clearTold() },
            text = { Text(gone) },
            confirmButton = { TextButton(onClick = { state.clearTold() }) { Text("OK") } },
        )
        return
    }
    val i = invitation ?: return
    AlertDialog(
        // Only the buttons answer: a stray tap or Back must not.
        onDismissRequest = {},
        title = { Text(i.title) },
        text = { Text(i.text) },
        confirmButton = {
            TextButton(enabled = !busy, onClick = { state.answerInvitation(i, true) }, modifier = Modifier.testTag("invitation-yes")) { Text("Accept") }
        },
        dismissButton = {
            Row {
                TextButton(enabled = !busy, onClick = { state.laterInvitation(i) }) { Text("Later") }
                TextButton(enabled = !busy, onClick = { state.answerInvitation(i, false) }) { Text("Decline") }
            }
        },
        modifier = Modifier.testTag("invitation"),
    )
}
