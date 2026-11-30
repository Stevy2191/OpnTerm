// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Search
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Checkbox
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import io.github.stevy2191.opnterm.session.OpenSession
import io.github.stevy2191.opnterm.session.SessionStatus
import uniffi.opnterm_mobile.SnippetInfo
import uniffi.opnterm_mobile.SnippetInput

/**
 * The snippets list for a terminal: tap to send (asking for `{placeholders}`
 * first), long-press to edit or delete, + to add.
 */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)
@Composable
fun SnippetsSheet(state: AppState, current: OpenSession, onDismiss: () -> Unit) {
    val snippets by state.snippets.collectAsStateWithLifecycle()
    val open by state.sessions.sessions.collectAsStateWithLifecycle()
    val error by state.error.collectAsStateWithLifecycle()
    var query by rememberSaveable { mutableStateOf("") }
    var sending by remember { mutableStateOf<SnippetInfo?>(null) }
    var editing by remember { mutableStateOf<SnippetInfo?>(null) }
    var adding by remember { mutableStateOf(false) }
    var deleting by remember { mutableStateOf<SnippetInfo?>(null) }
    LaunchedEffect(Unit) { state.reloadSnippets() }

    val connected = open.filter { it.status.value == SessionStatus.Connected }

    ModalBottomSheet(onDismissRequest = onDismiss, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.padding(horizontal = 16.dp).padding(bottom = 16.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("Snippets", style = MaterialTheme.typography.titleMedium, modifier = Modifier.weight(1f))
                TextButton(onClick = { adding = true }) {
                    Icon(Icons.Filled.Add, null)
                    Text("New")
                }
            }
            if (snippets.size > 6) {
                OutlinedTextField(
                    value = query,
                    onValueChange = { query = it },
                    leadingIcon = { Icon(Icons.Filled.Search, null) },
                    placeholder = { Text("Search snippets") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth().padding(vertical = 6.dp),
                )
            }
            error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            if (snippets.isEmpty()) {
                Text(
                    "No snippets yet. Tap New to save a command you send often. Use {name} for a value " +
                        "you're asked for when sending, like  int {port}.",
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(vertical = 16.dp),
                )
            }
            val shown = snippets.filter {
                query.isBlank() || it.name.contains(query.trim(), true) || it.body.contains(query.trim(), true)
            }
            LazyColumn(Modifier.heightIn(max = 480.dp)) {
                items(shown, key = { it.id }) { sn ->
                    var menu by remember { mutableStateOf(false) }
                    Box {
                        Column(
                            Modifier
                                .fillMaxWidth()
                                .combinedClickable(
                                    onClick = {
                                        if (sn.placeholders.isEmpty() && connected.size <= 1) {
                                            state.sendSnippet(sn, emptyMap(), listOf(current))?.let { state.showError(it) }
                                                ?: onDismiss()
                                        } else {
                                            sending = sn
                                        }
                                    },
                                    onLongClick = { menu = true },
                                )
                                .padding(vertical = 10.dp),
                        ) {
                            Text(sn.name)
                            Text(
                                sn.body.lineSequence().take(2).joinToString("\n"),
                                fontFamily = FontFamily.Monospace,
                                fontSize = 12.sp,
                                maxLines = 2,
                                overflow = TextOverflow.Ellipsis,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                            DropdownMenuItem(text = { Text("Send") }, onClick = { menu = false; sending = sn })
                            DropdownMenuItem(text = { Text("Edit") }, onClick = { menu = false; editing = sn })
                            DropdownMenuItem(text = { Text("Delete") }, onClick = { menu = false; deleting = sn })
                        }
                    }
                }
            }
        }
    }

    sending?.let { sn ->
        SendSnippetDialog(
            snippet = sn,
            otherSessions = connected.count { it.id != current.id },
            onDismiss = { sending = null },
            onSend = { values, all ->
                val targets = if (all) connected else listOf(current)
                val problem = state.sendSnippet(sn, values, targets)
                if (problem == null) {
                    sending = null
                    onDismiss()
                } else {
                    state.showError(problem)
                }
            },
        )
    }
    if (adding || editing != null) {
        SnippetEditor(
            snippet = editing,
            onDismiss = { adding = false; editing = null },
            onSave = { input -> state.saveSnippet(input) { adding = false; editing = null } },
        )
    }
    deleting?.let { sn ->
        AlertDialog(
            onDismissRequest = { deleting = null },
            title = { Text("Delete “${sn.name}”?") },
            confirmButton = { TextButton(onClick = { state.deleteSnippet(sn.id); deleting = null }) { Text("Delete") } },
            dismissButton = { TextButton(onClick = { deleting = null }) { Text("Cancel") } },
        )
    }
}

@Composable
private fun SendSnippetDialog(
    snippet: SnippetInfo,
    otherSessions: Int,
    onDismiss: () -> Unit,
    onSend: (Map<String, String>, Boolean) -> Unit,
) {
    val values = remember(snippet.id) { snippet.placeholders.associateWith { mutableStateOf("") } }
    var all by remember { mutableStateOf(false) }
    val ready = values.values.all { it.value.isNotEmpty() }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(snippet.name) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text(
                    snippet.body,
                    fontFamily = FontFamily.Monospace,
                    fontSize = 12.sp,
                    maxLines = 6,
                    overflow = TextOverflow.Ellipsis,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                values.forEach { (name, v) ->
                    OutlinedTextField(v.value, { v.value = it }, label = { Text(name) }, singleLine = true, modifier = Modifier.fillMaxWidth())
                }
                if (otherSessions > 0) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Checkbox(checked = all, onCheckedChange = { all = it })
                        Text("Also send to the other $otherSessions open session" + if (otherSessions > 1) "s" else "")
                    }
                }
            }
        },
        confirmButton = {
            TextButton(enabled = ready, onClick = { onSend(values.mapValues { it.value.value }, all) }) { Text("Send") }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}

@Composable
private fun SnippetEditor(snippet: SnippetInfo?, onDismiss: () -> Unit, onSave: (SnippetInput) -> Unit) {
    var name by rememberSaveable { mutableStateOf(snippet?.name ?: "") }
    var body by rememberSaveable { mutableStateOf(snippet?.body ?: "") }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(if (snippet == null) "New snippet" else "Edit snippet") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                OutlinedTextField(name, { name = it }, label = { Text("Name") }, singleLine = true, modifier = Modifier.fillMaxWidth())
                OutlinedTextField(
                    body, { body = it },
                    label = { Text("Commands") },
                    textStyle = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
                    minLines = 4,
                    maxLines = 12,
                    modifier = Modifier.fillMaxWidth(),
                )
                Text(
                    "One command per line; each is sent with Enter. {name} asks for a value when sending; " +
                        "{{name}} sends the braces as typed. Snippets sync with your computers once the server is set up.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        },
        confirmButton = {
            TextButton(enabled = name.isNotBlank() && body.isNotBlank(), onClick = {
                onSave(SnippetInput(id = snippet?.id, name = name, body = body))
            }) { Text("Save") }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}
