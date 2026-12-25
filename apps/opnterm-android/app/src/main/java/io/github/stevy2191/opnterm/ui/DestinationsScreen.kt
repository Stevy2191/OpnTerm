// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Add
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import io.github.stevy2191.opnterm.Screen
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.opnterm_mobile.DestinationInfo
import uniffi.opnterm_mobile.DestinationInput
import uniffi.opnterm_mobile.destinationPreview
import uniffi.opnterm_mobile.smbUrl

/** Where a new folder destination points. */
private const val PHONE_FOLDER = "/storage/emulated/0/Documents/OpnTerm"

private fun blank(workspaceId: String?) = DestinationInput(
    id = null,
    workspaceId = workspaceId,
    name = "",
    kind = "smb",
    folderPath = PHONE_FOLDER,
    hostId = null,
    sftpPath = "",
    server = "",
    share = "",
    smbPath = "",
    credentialId = null,
    pattern = "",
    keep = "all",
    keepN = 0u,
    onlyChanged = false,
)

/**
 * Backup destinations (#21): where Runs save files. SFTP and SMB
 * destinations are kept with the workspace and sync; a folder on this phone
 * stays here. The list, and an editor with Test.
 */
@OptIn(ExperimentalMaterial3Api::class, androidx.compose.foundation.layout.ExperimentalLayoutApi::class)
@Composable
fun DestinationsScreen(state: AppState) {
    val scope = rememberCoroutineScope()
    val hosts by state.hosts.collectAsStateWithLifecycle()
    val credentials by state.credentials.collectAsStateWithLifecycle()
    val allWorkspaces by state.workspaces.collectAsStateWithLifecycle()
    val workspaces = allWorkspaces.filter { it.canEdit }
    var list by remember { mutableStateOf<List<DestinationInfo>>(emptyList()) }
    var editing by remember { mutableStateOf<DestinationInput?>(null) }
    var note by remember { mutableStateOf<Pair<String, Boolean>?>(null) }
    var busy by remember { mutableStateOf(false) }

    suspend fun reload() {
        list = withContext(Dispatchers.IO) { runCatching { state.core.destinations() }.getOrDefault(emptyList()) }
    }
    fun back() {
        if (editing != null) { editing = null; note = null } else state.go(Screen.Tools)
    }
    BackHandler { back() }
    LaunchedEffect(Unit) {
        state.reloadCredentials()
        reload()
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = {
                    Text(
                        when {
                            editing == null -> "Backup destinations"
                            editing!!.id == null -> "New destination"
                            else -> "Edit destination"
                        },
                    )
                },
                navigationIcon = {
                    IconButton(onClick = { back() }) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") }
                },
                actions = {
                    if (editing == null) {
                        IconButton(onClick = { editing = blank(null); note = null }) {
                            Icon(Icons.Filled.Add, "New destination")
                        }
                    }
                },
            )
        },
    ) { pad ->
        val e = editing
        if (e == null) {
            LazyColumn(Modifier.fillMaxSize().padding(pad)) {
                item {
                    Text(
                        "Where Runs save files: an SMB share, an SFTP folder on a host (both kept with the " +
                            "workspace, on every device), or a folder on this phone.",
                        Modifier.padding(16.dp),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                if (list.isEmpty()) {
                    item { Text("No backup destinations yet.", Modifier.padding(16.dp)) }
                }
                items(list, key = { it.id }) { d ->
                    ListItem(
                        headlineContent = { Text(d.name, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                        supportingContent = {
                            Text(
                                listOf(d.summary, d.keep, if (d.onPhone) "this phone" else d.workspace).joinToString(" · "),
                                maxLines = 2,
                                overflow = TextOverflow.Ellipsis,
                            )
                        },
                        modifier = Modifier.clickable {
                            scope.launch {
                                val r = withContext(Dispatchers.IO) { runCatching { state.core.destination(d.id) } }
                                r.onSuccess { editing = it; note = null }
                                    .onFailure { note = (it.message ?: it.toString()) to true }
                            }
                        },
                    )
                }
                note?.let { (t, err) -> item { DestNote(t, err) } }
            }
            return@Scaffold
        }
        fun set(f: (DestinationInput) -> DestinationInput) { editing = f(e) }
        val ws = e.workspaceId ?: workspaces.firstOrNull()?.id
        val sshHosts = hosts.filter { it.protocol.equals("ssh", ignoreCase = true) && (ws == null || it.workspaceId == ws) }
        val creds = credentials.filter { ws == null || it.workspaceId == ws }
        Column(
            Modifier.fillMaxSize().padding(pad).verticalScroll(rememberScrollState()).padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            note?.let { (t, err) -> DestNote(t, err) }
            OutlinedTextField(e.name, { v -> set { it.copy(name = v) } }, Modifier.fillMaxWidth(), label = { Text("Name") }, singleLine = true)
            if (e.id == null && workspaces.size > 1) {
                Text("Workspace", style = MaterialTheme.typography.titleSmall)
                Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    for (w in workspaces) {
                        FilterChip(
                            selected = ws == w.id,
                            onClick = { set { it.copy(workspaceId = w.id, hostId = null, credentialId = null) } },
                            label = { Text(w.name) },
                        )
                    }
                }
            }
            Text("Saves to", style = MaterialTheme.typography.titleSmall)
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                for ((k, label) in listOf("smb" to "SMB share", "sftp" to "SFTP on a host", "folder" to "Folder here")) {
                    FilterChip(selected = e.kind == k, onClick = { set { it.copy(kind = k) } }, label = { Text(label) })
                }
            }
            when (e.kind) {
                "folder" -> {
                    OutlinedTextField(
                        e.folderPath, { v -> set { it.copy(folderPath = v) } }, Modifier.fillMaxWidth(),
                        label = { Text("Folder") }, singleLine = true,
                    )
                    DestCaption("Kept on this phone only. Documents/OpnTerm is shared storage other apps can read.")
                }
                "sftp" -> {
                    Text("Host", style = MaterialTheme.typography.titleSmall)
                    if (sshHosts.isEmpty()) DestCaption("This workspace has no SSH hosts.")
                    androidx.compose.foundation.layout.FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        for (h in sshHosts) {
                            FilterChip(selected = e.hostId == h.id, onClick = { set { it.copy(hostId = h.id) } }, label = { Text(h.name) })
                        }
                    }
                    OutlinedTextField(
                        e.sftpPath, { v -> set { it.copy(sftpPath = v) } }, Modifier.fillMaxWidth(),
                        label = { Text("Folder") }, placeholder = { Text("/srv/backups, or backups in the home folder") },
                        singleLine = true,
                    )
                    DestCaption("Signs in as the host does, with its saved credential.")
                }
                else -> {
                    OutlinedTextField(
                        e.server,
                        { v ->
                            val u = smbUrl(v)
                            set {
                                if (u != null) it.copy(server = u.server, share = u.share, smbPath = u.path.ifEmpty { it.smbPath })
                                else it.copy(server = v)
                            }
                        },
                        Modifier.fillMaxWidth(),
                        label = { Text("Server") }, placeholder = { Text("nas.example.com, or paste smb://…") },
                        singleLine = true,
                    )
                    OutlinedTextField(e.share, { v -> set { it.copy(share = v) } }, Modifier.fillMaxWidth(), label = { Text("Share") }, singleLine = true)
                    OutlinedTextField(
                        e.smbPath, { v -> set { it.copy(smbPath = v) } }, Modifier.fillMaxWidth(),
                        label = { Text("Folder in the share (optional)") }, singleLine = true,
                    )
                    Text("Credential", style = MaterialTheme.typography.titleSmall)
                    androidx.compose.foundation.layout.FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        FilterChip(selected = e.credentialId == null, onClick = { set { it.copy(credentialId = null) } }, label = { Text("None (guest)") })
                        for (c in creds) {
                            FilterChip(selected = e.credentialId == c.id, onClick = { set { it.copy(credentialId = c.id) } }, label = { Text(c.name) })
                        }
                    }
                }
            }
            OutlinedTextField(
                e.pattern, { v -> set { it.copy(pattern = v) } }, Modifier.fillMaxWidth(),
                label = { Text("File name") }, placeholder = { Text("{job}/{host}/{date}_{time}-{file}") }, singleLine = true,
            )
            DestCaption(
                destinationPreview(e.pattern) +
                    ". Use {job} (the script), {host}, {folder}, {file}, {date} and {time}; / makes folders.",
            )
            Text("Keeps", style = MaterialTheme.typography.titleSmall)
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                for ((k, label) in listOf("all" to "Every copy", "last" to "The last N", "days" to "N days")) {
                    FilterChip(selected = e.keep == k, onClick = { set { it.copy(keep = k) } }, label = { Text(label) })
                }
            }
            if (e.keep != "all") {
                OutlinedTextField(
                    if (e.keepN == 0u) "" else e.keepN.toString(),
                    { v -> set { it.copy(keepN = v.filter(Char::isDigit).take(6).toUIntOrNull() ?: 0u) } },
                    Modifier.fillMaxWidth(),
                    label = { Text("N") },
                    singleLine = true,
                )
            }
            Row(
                Modifier.fillMaxWidth().clickable { set { it.copy(onlyChanged = !it.onlyChanged) } },
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Checkbox(e.onlyChanged, { v -> set { it.copy(onlyChanged = v) } })
                Text("Only save when it changed")
            }
            val input = e.copy(workspaceId = ws)
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Button(enabled = !busy, onClick = {
                    busy = true
                    scope.launch {
                        val r = withContext(Dispatchers.IO) { runCatching { state.core.saveDestination(input) } }
                        busy = false
                        r.onSuccess {
                            editing = null
                            note = null
                            reload()
                            state.syncNow()
                        }.onFailure { note = (it.message ?: it.toString()) to true }
                    }
                }) { Text("Save") }
                OutlinedButton(enabled = !busy, onClick = {
                    busy = true
                    note = "Testing…" to false
                    scope.launch {
                        val r = withContext(Dispatchers.IO) { runCatching { state.core.testDestination(input) } }
                        busy = false
                        note = r.fold({ "Connected." to false }, { (it.message ?: it.toString()) to true })
                    }
                }) { Text("Test") }
                e.id?.let { id ->
                    OutlinedButton(enabled = !busy, onClick = {
                        scope.launch {
                            val r = withContext(Dispatchers.IO) { runCatching { state.core.deleteDestination(id) } }
                            r.onSuccess {
                                editing = null
                                note = "Deleted. Files already saved there stay." to false
                                reload()
                                state.syncNow()
                            }.onFailure { note = (it.message ?: it.toString()) to true }
                        }
                    }) { Text("Delete", color = MaterialTheme.colorScheme.error) }
                }
            }
        }
    }
}

@Composable
private fun DestCaption(text: String) {
    Text(text, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

@Composable
private fun DestNote(text: String, error: Boolean) {
    Text(
        text,
        Modifier.padding(16.dp),
        color = if (error) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.primary,
        style = MaterialTheme.typography.bodySmall,
    )
}
