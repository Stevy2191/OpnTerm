// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Close
import androidx.compose.material3.Checkbox
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.opnterm_mobile.EditorRow
import uniffi.opnterm_mobile.LoginEdit
import uniffi.opnterm_mobile.NetworkChoice
import uniffi.opnterm_mobile.ProfileChoice
import uniffi.opnterm_mobile.SharedEdit
import uniffi.opnterm_mobile.SharedInput
import uniffi.opnterm_mobile.basicsSection
import uniffi.opnterm_mobile.moreSettingsTitle

@Composable
private fun Note(text: String, accent: Boolean = false) {
    Text(
        text,
        style = MaterialTheme.typography.bodySmall,
        color = if (accent) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
    )
}

/** What the editor of a folder, or of several hosts, holds while it is open. */
private class SharedForm(e: SharedEdit) {
    val sections = SectionsDraft(e.info)
    var name by mutableStateOf(e.name)
    var parentId by mutableStateOf(e.parentId)
    var signIn by mutableStateOf(e.signIn)
    var credentialId by mutableStateOf(e.credentialId)
    var username by mutableStateOf(e.username)
    var password by mutableStateOf("")
    var sudo by mutableStateOf("")
    var sudoRemoved by mutableStateOf(false)
    var jump by mutableStateOf(e.jumpHost.own)
    var network by mutableStateOf(e.network)
    var colour by mutableStateOf(e.colour)
    var icon by mutableStateOf(e.icon)
    var tags by mutableStateOf("")
    var filesPath by mutableStateOf("")
    var theme by mutableStateOf("")
    /** A folder: rows its hosts follow. Several hosts: rows put back to their folder's. */
    var back by mutableStateOf(setOf<String>())

    private fun login(e: SharedEdit, many: Boolean): LoginEdit = when (signIn) {
        "credential" ->
            if (credentialId.isEmpty() || (!many && e.signIn == "credential" && credentialId == e.credentialId)) LoginEdit.Keep
            else LoginEdit.Saved(credentialId)
        "password" ->
            if (!many && e.signIn == "password" && username == e.username && password.isEmpty()) LoginEdit.Keep
            else LoginEdit.Password(username, password.ifEmpty { null })
        "key" -> LoginEdit.Keep
        else -> if (many) LoginEdit.Keep else LoginEdit.Inherit
    }

    fun input(e: SharedEdit, many: Boolean) = SharedInput(
        name = name,
        parentId = parentId,
        sections = sections.input(),
        login = login(e, many),
        sudoPassword = when {
            sudo.isNotEmpty() -> sudo
            sudoRemoved -> ""
            else -> null
        },
        jumpHost = jump,
        network = network,
        colour = colour,
        icon = icon,
        tags = tags.split(',').map { it.trim() }.filter { it.isNotEmpty() },
        filesPath = filesPath,
        terminalTheme = theme,
        back = back.toList(),
    )
}

/**
 * The host editor for a folder (`folderId`), whose settings the hosts inside
 * follow, or for several hosts at once (`hostIds`), where it opens empty and
 * only what is changed is saved to every one.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SharedEditor(state: AppState, folderId: String?, hostIds: List<String>, onDone: () -> Unit) {
    val many = folderId == null
    var edit by remember { mutableStateOf<SharedEdit?>(null) }
    var form by remember { mutableStateOf<SharedForm?>(null) }
    var profiles by remember { mutableStateOf<List<ProfileChoice>>(emptyList()) }
    var changed by remember { mutableStateOf(setOf<String>()) }
    var problem by remember { mutableStateOf<String?>(null) }
    var saving by remember { mutableStateOf(false) }
    var page by remember { mutableStateOf<String?>(null) }
    var search by remember { mutableStateOf("") }
    val scope = rememberCoroutineScope()
    val agentHint = remember { state.core.hostEditorAgentHint() }
    val basics = remember { basicsSection() }
    val allHosts by state.hosts.collectAsStateWithLifecycle()
    val folders by state.folders.collectAsStateWithLifecycle()
    val credentials by state.credentials.collectAsStateWithLifecycle()
    val snippets by state.snippets.collectAsStateWithLifecycle()
    LaunchedEffect(Unit) {
        state.reloadCredentials()
        state.reloadSnippets()
        runCatching {
            withContext(Dispatchers.Default) {
                val e = if (folderId != null) state.core.folderEdit(folderId) else state.core.hostsEdit(hostIds)
                e to state.core.deviceProfiles()
            }
        }.onSuccess { (e, p) ->
            profiles = p
            edit = e
            form = SharedForm(e)
        }.onFailure { problem = it.message ?: it.toString() }
    }
    val e = edit
    val f = form
    val input = if (e != null && f != null) f.input(e, many) else null
    LaunchedEffect(input) {
        if (many && input != null) changed = withContext(Dispatchers.Default) { state.core.hostsEditChanges(hostIds, input) }.toSet()
    }
    fun save() {
        val i = input ?: return
        saving = true
        problem = null
        scope.launch {
            val r = withContext(Dispatchers.Default) {
                runCatching {
                    if (folderId != null) state.core.saveFolderEdit(folderId, i) else state.core.saveHostsEdit(hostIds, i)
                }
            }
            saving = false
            r.onSuccess {
                state.reloadHosts()
                state.syncNow()
                onDone()
            }.onFailure { problem = it.message ?: it.toString() }
        }
    }

    // One row: its control, then what happens to it.
    val control: @Composable (EditorRow) -> Unit = { r ->
        if (e != null && f != null) {
            val goesBack = many && r.id in f.back
            if (!goesBack) {
                SharedRow(
                    state, r, e, f, many, profiles, agentHint,
                    snippets.filter { it.workspaceId == e.workspaceId },
                    folders.filter { it.workspaceId == e.workspaceId && it.id != folderId }.sortedBy { it.path.lowercase() },
                    credentials.filter { it.workspaceId == e.workspaceId },
                    allHosts.filter { it.workspaceId == e.workspaceId && it.protocol == "ssh" && it.id !in hostIds },
                )
            }
            if (many) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f)) {
                        when {
                            goesBack -> Note("Each host will use its folder’s.", accent = true)
                            r.id !in changed -> Note("Not changed.")
                            r.id == "Tags" -> Note("Will be added to each host’s tags.", accent = true)
                            else -> Note("Will be changed.", accent = true)
                        }
                    }
                    if (goesBack) {
                        TextButton(onClick = { f.back = f.back - r.id }) { Text("Leave as it is") }
                    } else if (r.field.isNotEmpty()) {
                        TextButton(onClick = { f.back = f.back + r.id }) { Text("Use the folder’s") }
                    }
                }
            } else {
                e.ownInside.firstOrNull { it.row == r.id }?.let { own ->
                    val on = r.id in f.back
                    val toggle = { f.back = if (on) f.back - r.id else f.back + r.id }
                    Row(Modifier.fillMaxWidth().clickable(onClick = toggle), verticalAlignment = Alignment.CenterVertically) {
                        Checkbox(checked = on, onCheckedChange = { toggle() })
                        Column {
                            Note(own.text)
                            Text("Use the folder’s there too", style = MaterialTheme.typography.bodyMedium)
                        }
                    }
                }
            }
        }
    }

    val term = search.trim()
    val found = remember(term) { state.core.hostEditorSearch(term).toSet() }
    val goBack = { if (term.isNotEmpty()) search = "" else if (page != null) page = null else onDone() }
    Dialog(onDismissRequest = goBack, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Scaffold(
            topBar = {
                TopAppBar(
                    navigationIcon = {
                        if (page == null && term.isEmpty()) {
                            IconButton(onClick = onDone) { Icon(Icons.Filled.Close, "Cancel") }
                        } else {
                            IconButton(onClick = goBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back to the sections") }
                        }
                    },
                    title = {
                        Text(
                            if (term.isNotEmpty()) "Search settings"
                            else e?.sections?.firstOrNull { it.id == page }?.label ?: e?.title ?: "",
                        )
                    },
                    actions = {
                        val ready = input != null && !saving && (if (many) changed.isNotEmpty() else input.name.isNotBlank())
                        TextButton(enabled = ready, onClick = { save() }) { Text(if (saving) "Saving…" else "Save") }
                    },
                )
            },
        ) { pad ->
            Column(
                Modifier.fillMaxSize().padding(pad).imePadding().verticalScroll(rememberScrollState()).padding(horizontal = 16.dp, vertical = 8.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                problem?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                if (e == null) {
                    if (problem == null) Note("Loading…")
                } else {
                    val rowsOf = { section: String -> e.rows.filter { it.section == section } }
                    CompositionLocalProvider(
                        LocalOwnLabel provides (if (many) "For every chosen host" else "Set on this folder"),
                        LocalMany provides many,
                    ) {
                        if (page != null && term.isEmpty()) {
                            SectionRows(rowsOf(page!!), control)
                        } else {
                            Note(
                                if (many) "Only what you change is saved, to every chosen host."
                                else "The hosts in this folder use these settings, unless a host has its own.",
                            )
                            OutlinedTextField(
                                search, { search = it },
                                label = { Text("Search settings") },
                                singleLine = true,
                                modifier = Modifier.fillMaxWidth(),
                            )
                            if (term.isEmpty()) {
                                SectionRows(rowsOf(basics), control)
                                Text(moreSettingsTitle(), style = MaterialTheme.typography.titleMedium, color = MaterialTheme.colorScheme.primary)
                                SectionList(e.sections.filter { it.id != basics && rowsOf(it.id).isNotEmpty() }, { page = it }) {}
                            } else {
                                SearchRows(e.rows.filter { it.id in found }, e.sections, state.core.hostEditorNoMatch(term), control)
                            }
                        }
                    }
                }
            }
        }
    }
}

/** The control of one row of [SharedEditor]. */
@Composable
private fun SharedRow(
    state: AppState,
    r: EditorRow,
    e: SharedEdit,
    f: SharedForm,
    many: Boolean,
    profiles: List<ProfileChoice>,
    agentHint: String,
    snippets: List<uniffi.opnterm_mobile.SnippetInfo>,
    folders: List<uniffi.opnterm_mobile.FolderInfo>,
    credentials: List<uniffi.opnterm_mobile.CredentialInfo>,
    sshHosts: List<uniffi.opnterm_mobile.HostInfo>,
) {
    when (r.id) {
        "NameFolder" -> Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            OutlinedTextField(f.name, { f.name = it }, label = { Text("Name") }, singleLine = true, modifier = Modifier.fillMaxWidth())
            Text("Inside", style = MaterialTheme.typography.labelMedium)
            Picker(
                folders.firstOrNull { it.id == f.parentId }?.path ?: "Top of the workspace",
                listOf("Top of the workspace" to "") + folders.map { it.path to it.id },
            ) { f.parentId = it }
        }
        "SignInAs" -> Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            val choices = listOf("none" to (if (many) "Leave" else "None"), "credential" to "Saved", "password" to "Password") +
                (if (e.signIn == "key") listOf("key" to "Key") else emptyList())
            SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
                choices.forEachIndexed { i, (v, l) ->
                    SegmentedButton(selected = f.signIn == v, onClick = { f.signIn = v }, shape = SegmentedButtonDefaults.itemShape(i, choices.size)) { Text(l, maxLines = 1) }
                }
            }
            when (f.signIn) {
                "credential" -> if (credentials.isEmpty()) {
                    Note("This workspace has no saved credentials yet: add one under Hosts, ⋮, Credentials.")
                } else {
                    val label = { c: uniffi.opnterm_mobile.CredentialInfo -> c.name + (if (c.username.isBlank()) "" else " (${c.username})") }
                    Picker(
                        credentials.firstOrNull { it.id == f.credentialId }?.let { label(it) } ?: "Choose a credential",
                        credentials.map { label(it) to it.id },
                    ) { f.credentialId = it }
                }
                "password" -> {
                    OutlinedTextField(f.username, { f.username = it }, label = { Text("Username") }, singleLine = true, modifier = Modifier.fillMaxWidth())
                    PasswordField(
                        f.password,
                        if (e.signIn == "password") "New password (blank keeps it)" else "Password (optional)",
                        { f.password = it },
                    )
                    Note("Without a password you’re asked each time you connect.")
                }
                "key" -> Note("Signs in with a key saved here. Change it on the desktop or the web.")
                else -> if (!many) Note("No login here. ${e.loginFrom}.")
            }
        }
        "SudoPassword" -> Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            val saved = e.hasSudoPassword && !f.sudoRemoved
            PasswordField(f.sudo, if (saved) "New sudo password (blank keeps it)" else "Sudo password", { f.sudo = it })
            if (saved) TextButton(onClick = { f.sudoRemoved = true; f.sudo = "" }) { Text("Remove the saved sudo password") }
            if (!many) {
                val from = e.info.sudoFrom
                if (saved || f.sudo.isNotEmpty()) {
                    Note("Offered when sudo asks, on every host in this folder without its own.")
                } else {
                    Note(if (from != null) "$from. Type one here to use another in this folder." else "None saved: the login password is offered instead.")
                    if (from == null) DraftRow("FillSudo", e.info, f.sections, profiles, agentHint, snippets)
                }
            }
        }
        "ColourIcon" -> LookPicker(state, f.colour, f.icon) { c, i -> f.colour = c; f.icon = i }
        "Tags" -> OutlinedTextField(
            f.tags, { f.tags = it }, label = { Text("Tags to add") }, placeholder = { Text("prod, web") },
            singleLine = true, modifier = Modifier.fillMaxWidth(),
        )
        "FilesOpenIn" -> OutlinedTextField(
            f.filesPath, { f.filesPath = it }, label = { Text("Files open in") }, singleLine = true,
            textStyle = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
            modifier = Modifier.fillMaxWidth(),
        )
        "TerminalTheme" -> {
            val themes = remember { state.core.lookChoices() }
            Picker(
                themes.firstOrNull { it.key == f.theme }?.name ?: "Leave as it is",
                listOf("Leave as it is" to "") + themes.map { it.name to it.key },
            ) { f.theme = it }
        }
        "JumpHosts" -> {
            val back = if (many) "Leave as it is" else e.jumpHost.back
            Picker<String?>(
                when (val own = f.jump) {
                    null -> if (many) "Leave as it is" else e.jumpHost.inherited
                    "" -> "None (connect directly)"
                    else -> sshHosts.firstOrNull { it.id == own }?.name ?: "a deleted host"
                },
                listOf<Pair<String, String?>>(back to null, "None (connect directly)" to "") + sshHosts.map { it.name to it.id },
            ) { f.jump = it }
        }
        "Network" -> {
            val back = if (many) "Leave as it is" else e.networkBack
            val leave = if (many) "Leave as it is" else e.networkFrom
            if (e.networkPicks.size > 1 || f.network is NetworkChoice.Through) {
                Picker<NetworkChoice>(
                    if (f.network == NetworkChoice.Inherit) leave else e.networkPicks.firstOrNull { it.choice == f.network }?.label ?: "a deleted network",
                    listOf<Pair<String, NetworkChoice>>(back to NetworkChoice.Inherit) + e.networkPicks.map { it.label to it.choice },
                ) { f.network = it }
            } else {
                Note("No WireGuard network yet. Add one under Settings, Networks.")
            }
        }
        else -> DraftRow(r.id, e.info, f.sections, profiles, agentHint, snippets)
    }
}
