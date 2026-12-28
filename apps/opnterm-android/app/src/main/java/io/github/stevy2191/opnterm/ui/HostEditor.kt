// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Close
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.InputChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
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
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import uniffi.opnterm_mobile.FeatureSetting
import uniffi.opnterm_mobile.HostAboutInput
import uniffi.opnterm_mobile.HostInfo
import uniffi.opnterm_mobile.HostInput
import uniffi.opnterm_mobile.EditorRow
import uniffi.opnterm_mobile.EditorSection
import uniffi.opnterm_mobile.NetworkChoice
import uniffi.opnterm_mobile.NetworkPick
import uniffi.opnterm_mobile.basicsSection
import uniffi.opnterm_mobile.moreSettingsTitle
import uniffi.opnterm_mobile.winrmHttpWarning

@Composable
private fun Caption(text: String) {
    Text(text, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

@Composable
private fun SwitchRow(title: String, caption: String?, checked: Boolean, enabled: Boolean = true, onChange: (Boolean) -> Unit) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(title)
            caption?.let { Caption(it) }
        }
        Switch(checked = checked, enabled = enabled, onCheckedChange = onChange)
    }
}

/**
 * A host's editor (#103), full screen: the basics (name, address, sign in,
 * sudo password) first and open, then "More settings", the other sections
 * of the shared host editor model, each opening as its own screen of
 * stacked rows. "Search settings" is at the top, Save in the top bar and
 * Test connection at the bottom.
 */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
fun HostEditor(state: AppState, host: HostInfo?, onDismiss: () -> Unit, onSave: (HostInput, Boolean) -> Unit) {
    val about = host?.about
    var name by rememberSaveable { mutableStateOf(host?.name ?: "") }
    var address by rememberSaveable { mutableStateOf(host?.address ?: "") }
    var protocol by rememberSaveable { mutableStateOf(host?.protocol?.takeIf { it == "telnet" || it == "winrm" } ?: "ssh") }
    var winrmHttp by rememberSaveable { mutableStateOf(host?.winrmHttp ?: false) }
    var askHttp by rememberSaveable { mutableStateOf(false) }
    var port by rememberSaveable { mutableStateOf(host?.port?.toString() ?: "") }
    var username by rememberSaveable { mutableStateOf(host?.username ?: "") }
    var password by rememberSaveable { mutableStateOf("") }
    // Sign in with: "password", "key", "credential" or "none".
    var signIn by rememberSaveable { mutableStateOf(about?.signIn?.takeIf { host?.protocol == "ssh" || host?.protocol == "winrm" } ?: "password") }
    var credentialId by rememberSaveable { mutableStateOf(about?.credentialId ?: "") }
    var newKey by remember { mutableStateOf<String?>(null) }
    var shownKey by remember { mutableStateOf(host?.publicKey) }
    var passphrase by remember { mutableStateOf("") }
    var keyNote by remember { mutableStateOf<String?>(null) }
    val context = androidx.compose.ui.platform.LocalContext.current
    fun takeKey(text: String) {
        val r = runCatching { uniffi.opnterm_mobile.checkSshKey(text, passphrase.ifEmpty { null }) }
        newKey = text
        r.onSuccess { shownKey = it; keyNote = "Key imported." }
            .onFailure { shownKey = null; keyNote = it.message }
    }
    var network by remember { mutableStateOf(host?.network ?: NetworkChoice.Inherit) }
    var jump by rememberSaveable { mutableStateOf(host?.jumpHostId ?: "") }
    var thenThrough by rememberSaveable { mutableStateOf(about?.thenThrough ?: emptyList()) }
    val allHosts by state.hosts.collectAsStateWithLifecycle()
    val folders by state.folders.collectAsStateWithLifecycle()
    val credentials by state.credentials.collectAsStateWithLifecycle()
    val pinned by state.pinned.collectAsStateWithLifecycle()
    // The section open (its id), "": the list; and the settings search.
    var page by rememberSaveable { mutableStateOf<String?>(null) }
    var search by rememberSaveable { mutableStateOf("") }
    var editorSections by remember { mutableStateOf<List<EditorSection>>(emptyList()) }
    val editorRows = remember { state.core.hostEditorRows() }
    val agentHint = remember { state.core.hostEditorAgentHint() }
    var picks by remember { mutableStateOf<List<NetworkPick>>(emptyList()) }
    var outcome by remember { mutableStateOf("") }
    val allWorkspaces by state.workspaces.collectAsStateWithLifecycle()
    val workspaces = allWorkspaces.filter { it.canEdit }
    var workspaceId by rememberSaveable { mutableStateOf(host?.workspaceId ?: state.defaultWorkspace() ?: workspaces.firstOrNull()?.id ?: "") }
    // About (#103).
    var folderId by rememberSaveable { mutableStateOf(about?.folderId ?: "") }
    var parentId by rememberSaveable { mutableStateOf(about?.parentId ?: "") }
    var tags by rememberSaveable { mutableStateOf(about?.tags ?: emptyList()) }
    var tagText by rememberSaveable { mutableStateOf("") }
    var pin by rememberSaveable { mutableStateOf(host != null && host.id in pinned) }
    var colour by rememberSaveable { mutableStateOf(about?.colour) }
    var icon by rememberSaveable { mutableStateOf(about?.icon) }
    var notes by rememberSaveable { mutableStateOf(about?.notes ?: "") }
    var sudo by rememberSaveable { mutableStateOf("") }
    var sudoRemoved by rememberSaveable { mutableStateOf(false) }
    // Features set here: key to on/off; absent is automatic.
    var features by remember { mutableStateOf<Map<String, Boolean>>(about?.features?.filter { it.set }?.associate { it.key to it.on } ?: emptyMap()) }
    var filesPath by rememberSaveable { mutableStateOf(about?.filesPath ?: "") }
    // Its terminals' own colour theme (#112); "": the app's.
    var terminalTheme by rememberSaveable { mutableStateOf(about?.terminalTheme ?: "") }
    // Terminal and keepalive, Tunnels, Metrics (#103): what is inherited,
    // and the host's own values being edited.
    var sectionsInfo by remember { mutableStateOf<uniffi.opnterm_mobile.HostSectionsInfo?>(null) }
    var draft by remember { mutableStateOf<SectionsDraft?>(null) }
    var profiles by remember { mutableStateOf<List<uniffi.opnterm_mobile.ProfileChoice>>(emptyList()) }
    var newFolder by remember { mutableStateOf(false) }
    var testing by remember { mutableStateOf(false) }
    var tested by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(Unit) {
        state.reloadCredentials()
        picks = runCatching { withContext(Dispatchers.Default) { state.core.hostNetworkChoices(host?.id) } }
            .getOrDefault(emptyList())
    }
    LaunchedEffect(workspaceId, folderId) {
        if (workspaceId.isEmpty()) return@LaunchedEffect
        runCatching {
            withContext(Dispatchers.Default) {
                Triple(
                    state.core.hostSections(host?.id, workspaceId, folderId),
                    state.core.deviceProfiles(),
                    state.core.hostEditorSummaries(host?.id, workspaceId, folderId),
                )
            }
        }.onSuccess { (info, p, sections) ->
            sectionsInfo = info
            profiles = p
            editorSections = sections
            if (draft == null) draft = SectionsDraft(info)
        }
    }
    LaunchedEffect(network) {
        outcome = runCatching { withContext(Dispatchers.Default) { state.core.hostNetworkOutcome(host?.id, network) } }
            .getOrDefault("")
    }
    fun addTag() {
        val t = tagText.split(',').map { it.trim() }.filter { it.isNotEmpty() }
        tags = (tags + t).distinctBy { it.lowercase() }
        tagText = ""
    }
    val ws = workspaceId
    val sameWs = allHosts.filter { it.workspaceId == ws && it.id != host?.id }
    val sshHosts = sameWs.filter { it.protocol == "ssh" }
    val wsFolders = folders.filter { it.workspaceId == ws }.sortedBy { it.path.lowercase() }
    val wsCredentials = credentials.filter { it.workspaceId == ws }
    // Hosts it can be listed under: not itself, nor one listed under it.
    fun below(h: HostInfo): Boolean {
        var cur: HostInfo? = h
        var steps = 0
        while (cur != null && steps < 64) {
            if (cur.id == host?.id) return true
            cur = cur.about.parentId?.let { p -> allHosts.firstOrNull { it.id == p } }
            steps++
        }
        return false
    }
    val parents = sameWs.filter { !below(it) }.sortedBy { it.name.lowercase() }

    // PowerShell signs in with a password only.
    val winrm = protocol == "winrm"
    val signsIn = protocol == "ssh" || winrm
    fun changeProtocol(to: String) {
        // The port follows, unless it is one of the host's own.
        if (port.toIntOrNull() == defaultPortOf(protocol, winrmHttp)) port = ""
        protocol = to
        if (to == "winrm" && signIn == "key") signIn = "password"
    }
    fun changeLink(http: Boolean) {
        if (port.toIntOrNull() == defaultPortOf("winrm", winrmHttp)) port = ""
        winrmHttp = http
    }

    fun input(): HostInput = HostInput(
        id = host?.id,
        name = name,
        address = address,
        port = port.toIntOrNull()?.takeIf { it in 1..65535 }?.toUShort(),
        protocol = protocol,
        username = username,
        password = when {
            !signsIn || signIn != "password" -> null
            host == null || host.publicKey != null -> password
            else -> password.ifEmpty { null }
        },
        network = network,
        workspaceId = if (host == null) workspaceId else null,
        tmux = null,
        privateKey = when {
            protocol != "ssh" || signIn == "credential" || signIn == "none" -> null
            signIn == "key" -> newKey
            host?.publicKey != null -> ""
            else -> null
        },
        keyPassphrase = if (signIn == "key" && newKey != null) passphrase else null,
        jumpHostId = if (signsIn && jump != (host?.jumpHostId ?: "")) jump else null,
        about = HostAboutInput(
            folderId = folderId,
            tags = tags + tagText.split(',').map { it.trim() }.filter { it.isNotEmpty() },
            colour = colour,
            icon = icon,
            parentId = parentId.ifEmpty { null },
            notes = notes,
            sudoPassword = when {
                sudo.isNotEmpty() -> sudo
                sudoRemoved -> ""
                else -> null
            },
            thenThrough = if (jump.isEmpty()) emptyList() else thenThrough,
            features = listOf("terminal", "files", "tmux", "tunnels", "services", "docker", "metrics").map { FeatureSetting(it, features[it]) },
            filesPath = filesPath,
            terminalTheme = terminalTheme,
        ),
        sections = draft?.input(),
        credentialId = when {
            !signsIn -> null
            signIn == "credential" -> credentialId
            signIn == "none" -> ""
            else -> null
        },
        winrmHttp = if (winrm) winrmHttp else null,
    )
    val canSave = address.isNotBlank() && (!signsIn || when (signIn) {
        "key" -> shownKey != null
        "credential" -> credentialId.isNotEmpty()
        else -> true
    })

    val allSnippets by state.snippets.collectAsStateWithLifecycle()
    val wsSnippets = allSnippets.filter { it.workspaceId == ws }

    // One row's control. The rows, their labels and their help come from the
    // shared host editor model (the same on the desktop and the web).
    val control: @Composable (EditorRow) -> Unit = { r ->
        val info = sectionsInfo
        val d = draft
        when (r.id) {
            "Protocol" -> SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
                listOf("ssh" to "SSH", "telnet" to "Telnet", "winrm" to "PowerShell").forEachIndexed { i, (value, label) ->
                    SegmentedButton(selected = protocol == value, onClick = { changeProtocol(value) }, shape = SegmentedButtonDefaults.itemShape(i, 3)) { Text(label, maxLines = 1) }
                }
            }
            "WinRmLink" -> SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
                listOf(false to "HTTPS", true to "HTTP").forEachIndexed { i, (http, label) ->
                    SegmentedButton(
                        selected = winrmHttp == http,
                        // HTTP is asked about each time it is chosen.
                        onClick = { if (http && !winrmHttp) askHttp = true else changeLink(http) },
                        shape = SegmentedButtonDefaults.itemShape(i, 2),
                    ) { Text(label) }
                }
            }
            "NameFolder" -> Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (host == null && workspaces.size > 1) {
                    Text("Workspace", style = MaterialTheme.typography.labelMedium)
                    val current = workspaces.firstOrNull { it.id == workspaceId } ?: workspaces.first()
                    Picker(
                        current.name + (current.server?.let { " (synced)" } ?: ""),
                        workspaces.map { (it.name + (it.server?.let { " (synced)" } ?: "")) to it.id },
                    ) { workspaceId = it; folderId = ""; parentId = ""; credentialId = ""; thenThrough = emptyList() }
                }
                OutlinedTextField(name, { name = it }, label = { Text("Name") }, singleLine = true, modifier = Modifier.fillMaxWidth())
                Text("Folder", style = MaterialTheme.typography.labelMedium)
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Column(Modifier.weight(1f)) {
                        Picker(
                            wsFolders.firstOrNull { it.id == folderId }?.path ?: "Top of the workspace",
                            listOf("Top of the workspace" to "") + wsFolders.map { it.path to it.id },
                        ) { folderId = it }
                    }
                    TextButton(onClick = { newFolder = true }, enabled = ws.isNotEmpty()) { Text("New folder") }
                }
            }
            "Address" -> Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(
                    address, { address = it }, label = { Text("Address") }, singleLine = true,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri),
                    modifier = Modifier.weight(1f),
                )
                OutlinedTextField(
                    port, { port = it.filter(Char::isDigit).take(5) },
                    label = { Text("Port") }, placeholder = { Text(defaultPortOf(protocol, winrmHttp).toString()) },
                    singleLine = true, keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                    modifier = Modifier.weight(0.45f),
                )
            }
            "SignInAs" -> Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    // ----- Sign in with -----
                    SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
                        val ways = listOf("password" to "Password", "key" to "Key", "credential" to "Saved", "none" to "None")
                            .filter { !winrm || it.first != "key" }
                        ways.forEachIndexed { i, (v, l) ->
                            SegmentedButton(selected = signIn == v, onClick = { signIn = v }, shape = SegmentedButtonDefaults.itemShape(i, ways.size)) { Text(l, maxLines = 1) }
                        }
                    }
                    when (signIn) {
                        "password", "key" -> OutlinedTextField(username, { username = it }, label = { Text("Username") }, singleLine = true, modifier = Modifier.fillMaxWidth())
                    }
                    when (signIn) {
                        "password" -> {
                            PasswordField(
                                password,
                                if (host == null || host.publicKey != null || host.about.signIn != "password") "Password (optional)" else "New password (blank keeps it)",
                                { password = it },
                            )
                            Caption("Without a password you're asked each time you connect.")
                        }
                        "key" -> {
                            shownKey?.let { pub ->
                                Text(pub, style = MaterialTheme.typography.bodySmall, fontFamily = FontFamily.Monospace, maxLines = 3, overflow = TextOverflow.Ellipsis)
                                TextButton(onClick = {
                                    context.getSystemService(android.content.ClipboardManager::class.java)
                                        .setPrimaryClip(android.content.ClipData.newPlainText("Public key", pub))
                                    state.toast("Public key copied: add it to the host's ~/.ssh/authorized_keys")
                                }) { Text("Copy public key") }
                            }
                            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                TextButton(onClick = {
                                    runCatching { uniffi.opnterm_mobile.generateSshKey("${username.ifBlank { "me" }}@phone") }
                                        .onSuccess {
                                            newKey = it.privateKey
                                            shownKey = it.publicKey
                                            passphrase = ""
                                            keyNote = "New key made. Copy its public key to the host's ~/.ssh/authorized_keys, then save."
                                        }
                                        .onFailure { keyNote = it.message }
                                }) { Text(if (shownKey == null) "Make a key" else "New key") }
                            }
                            KeyPicker(passphrase, { takeKey(it) }, null)
                            if (newKey != null && keyNote != null && !keyNote!!.startsWith("New key") && shownKey == null) {
                                PasswordField(passphrase, "Key passphrase (if it has one)", {
                                    passphrase = it
                                    newKey?.let { k -> takeKey(k) }
                                })
                            }
                            keyNote?.let {
                                Text(it, style = MaterialTheme.typography.bodySmall, color = if (shownKey == null) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                        }
                        "credential" -> {
                            if (wsCredentials.isEmpty()) {
                                Caption("This workspace has no saved credentials yet: add one under Hosts, ⋮, Credentials.")
                            } else {
                                Picker(
                                    wsCredentials.firstOrNull { it.id == credentialId }?.let { c -> c.name + (c.username.ifBlank { null }?.let { " ($it)" } ?: "") }
                                        ?: "Choose a credential",
                                    wsCredentials.map { c -> c.name + (c.username.ifBlank { null }?.let { " ($it)" } ?: "") to c.id },
                                ) { credentialId = it }
                            }
                        }
                        else -> Caption("No login of its own: its folder's or workspace's, else you're asked when connecting.")
                    }

            }
            "SudoPassword" -> Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    // ----- Sudo password -----
                    PasswordField(
                        sudo,
                        if (about?.hasSudoPassword == true && !sudoRemoved) "New sudo password (blank keeps it)" else "Sudo password",
                        { sudo = it },
                    )
                    if (about?.hasSudoPassword == true && !sudoRemoved) {
                        TextButton(onClick = { sudoRemoved = true; sudo = "" }) { Text("Remove the saved sudo password") }
                    }
                    val own = sudo.isNotEmpty() || (about?.hasSudoPassword == true && !sudoRemoved)
                    val from = info?.sudoFrom
                    if (own) {
                        Caption("Offered when sudo asks in the terminal.")
                    } else {
                        Caption(if (from != null) "$from. Type one here to use another for this host." else "None saved: the login password is offered instead.")
                        // Without a saved one, whether the login password is offered.
                        if (from == null && info != null && d != null) DraftRow("FillSudo", info, d, profiles, agentHint, wsSnippets)
                    }
            }
            "Features" -> Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Caption("What the host offers: each shows as a pill on its row, and a tap opens it. Automatic until you set one.")
                val auto = host?.about?.features?.associate { it.key to it.on } ?: emptyMap()
                listOf(
                    "terminal" to "Terminal", "files" to "Files", "tmux" to "tmux", "tunnels" to "Tunnels",
                    "services" to "Services", "docker" to "Docker", "metrics" to "Metrics",
                ).forEach { (k, l) ->
                    val possible = protocol == "ssh" || k == "terminal"
                    // Terminal always, Files and Metrics (#109) for SSH, the rest when set.
                    val on = features[k] ?: (auto[k] ?: (k == "terminal" || (protocol == "ssh" && (k == "files" || k == "metrics"))))
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Column(Modifier.weight(1f)) {
                            Text(l)
                            Caption(
                                (if (!possible) "not over Telnet" else if (k in features) "set here" else "automatic") +
                                    (if (k == "metrics" && possible) ", lists it in Tools, Host Metrics" else ""),
                            )
                        }
                        if (k in features) TextButton(onClick = { features = features - k }) { Text("Automatic") }
                        Switch(checked = on && possible, enabled = possible, onCheckedChange = { features = features + (k to it) }, modifier = Modifier.testTag("feature-$k"))
                    }
                }

            }
            "ColourIcon" -> LookPicker(state, colour, icon) { c, i -> colour = c; icon = i }
            "Tags" -> Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (tags.isNotEmpty()) {
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        tags.forEach { t ->
                            InputChip(
                                selected = false,
                                onClick = { tags = tags - t },
                                label = { Text(t) },
                                trailingIcon = { Icon(Icons.Filled.Close, "Remove tag $t", Modifier.padding(start = 2.dp)) },
                            )
                        }
                    }
                }
                OutlinedTextField(
                    tagText, { v -> if (v.endsWith(",")) { tagText = v; addTag() } else { tagText = v } },
                    placeholder = { Text("Type a tag and press Enter") }, singleLine = true,
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                    keyboardActions = KeyboardActions(onDone = { addTag() }),
                    modifier = Modifier.fillMaxWidth(),
                )
            }
            "ListedUnder" -> Picker(
                parents.firstOrNull { it.id == parentId }?.name ?: if (parentId.isEmpty()) "No: in its folder" else "a deleted host",
                listOf("No: in its folder" to "") + parents.map { it.name to it.id },
            ) { parentId = it }
            "FilesOpenIn" -> OutlinedTextField(
                filesPath, { filesPath = it },
                label = { Text("Files open in") },
                placeholder = { Text("~ (the home folder)") },
                singleLine = true,
                textStyle = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
                modifier = Modifier.fillMaxWidth(),
            )
            "TerminalTheme" -> {
                val themes = remember { state.core.lookChoices() }
                Picker(
                    themes.firstOrNull { it.key == terminalTheme }?.name ?: "The app’s",
                    listOf("The app’s" to "") + themes.map { it.name to it.key },
                ) { terminalTheme = it }
            }
            "Notes" -> OutlinedTextField(notes, { notes = it }, label = { Text("Notes") }, minLines = 3, modifier = Modifier.fillMaxWidth())
            "Pin" -> SwitchRow("Pin to top", null, pin) { pin = it }
            "Snippets" -> if (host != null) {
                HostSnippets(state, host.workspaceId, host.id)
            } else {
                Caption("Save the host first, then add snippets only for it.")
            }
            "JumpHosts" -> Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    // ----- Jump hosts -----
                    if (sshHosts.isEmpty() && jump.isEmpty()) {
                        Caption("Another SSH host of this workspace can carry the connection.")
                    } else {
                        Picker(
                            sshHosts.firstOrNull { it.id == jump }?.name ?: if (jump.isEmpty()) "None (connect directly)" else "a deleted host",
                            listOf("None (connect directly)" to "") + sshHosts.map { it.name to it.id },
                        ) { jump = it }
                        if (jump.isNotEmpty()) {
                            thenThrough.forEach { id ->
                                Row(verticalAlignment = Alignment.CenterVertically) {
                                    Text("then " + (sshHosts.firstOrNull { it.id == id }?.name ?: "a deleted host"), modifier = Modifier.weight(1f))
                                    TextButton(onClick = { thenThrough = thenThrough - id }) { Text("Remove") }
                                }
                            }
                            val more = sshHosts.filter { it.id != jump && it.id !in thenThrough }
                            if (more.isNotEmpty()) {
                                Picker("Add a jump host after it…", more.map { it.name to it.id }) { thenThrough = thenThrough + it }
                            }
                            Caption("In order: the first one, then each one after it, then this host.")
                        }
                    }
            }
            "Network" -> if (picks.size > 2 || network is NetworkChoice.Through) {
                Picker(
                    picks.firstOrNull { it.choice == network }?.label ?: "a deleted network",
                    picks.map { it.label to it.choice },
                ) { network = it }
                if (outcome.isNotEmpty()) Caption(outcome)
            } else {
                Caption("No WireGuard network yet. Add one under Settings, Networks.")
            }
            "ServerTunnels" -> if (host != null) {
                ServerTunnelsSection(state, host.id)
            } else {
                Caption("Save the host first, then add tunnels on its server.")
            }
            "HostKey" -> Caption(
                if (winrm) {
                    "The certificate is checked each time it connects over HTTPS: you are asked before a new one is trusted, and warned if it changes. Forgetting one is on the desktop."
                } else {
                    "Checked each time it connects: you are asked before a new key is trusted, and warned if it changes. Forgetting a key is on the desktop."
                },
            )
            "AlgorithmLists" -> Caption("The lists of ciphers and key exchanges are set on the desktop and kept as they are here.")
            else -> if (info != null && d != null) {
                DraftRow(r.id, info, d, profiles, agentHint, wsSnippets)
            } else {
                Caption("Loading…")
            }
        }
    }

    // Test connection, as the editor holds the host (not saved).
    val testRow: @Composable () -> Unit = {
        OutlinedButton(
            enabled = canSave && !testing,
            onClick = {
                testing = true
                tested = null
                state.testHost(input()) { why -> testing = false; tested = why ?: "" }
            },
            modifier = Modifier.fillMaxWidth(),
        ) { Text(if (testing) "Testing…" else "Test connection") }
        tested?.let {
            Text(
                if (it.isEmpty()) "Connected and signed in." else it,
                style = MaterialTheme.typography.bodySmall,
                color = if (it.isEmpty()) StatusUp else MaterialTheme.colorScheme.error,
            )
        }
    }

    val term = search.trim()
    val basics = remember { basicsSection() }
    val sectionRows = { section: String ->
        (editorRows.filter { it.section == section } + PHONE_ROWS.filter { it.section == section })
            .filter { rowShown(it, protocol) }
    }
    val found = remember(term) { state.core.hostEditorSearch(term).toSet() }
    val matches = editorRows.filter { it.id in found && rowShown(it, protocol) } +
        PHONE_ROWS.filter { rowShown(it, protocol) && (it.label.contains(term, true) || it.help.contains(term, true)) }
    val current = editorSections.firstOrNull { it.id == page }
    val goBack = { if (term.isNotEmpty()) search = "" else if (page != null) page = null else onDismiss() }

    Dialog(onDismissRequest = goBack, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Scaffold(
            topBar = {
                TopAppBar(
                    navigationIcon = {
                        if (page == null && term.isEmpty()) {
                            IconButton(onClick = onDismiss) { Icon(Icons.Filled.Close, "Cancel") }
                        } else {
                            IconButton(onClick = goBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back to the sections") }
                        }
                    },
                    title = { Text(if (term.isNotEmpty()) "Search settings" else current?.label ?: if (host == null) "New host" else "Edit host") },
                    actions = {
                        TextButton(enabled = canSave, onClick = { onSave(input(), pin) }) { Text("Save") }
                    },
                )
            },
        ) { pad ->
            Column(
                Modifier.fillMaxSize().padding(pad).imePadding().verticalScroll(rememberScrollState()).padding(horizontal = 16.dp, vertical = 8.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                when {
                    page == null || term.isNotEmpty() -> {
                        OutlinedTextField(
                            search, { search = it },
                            label = { Text("Search settings") },
                            singleLine = true,
                            modifier = Modifier.fillMaxWidth(),
                        )
                        if (term.isEmpty()) {
                            SectionRows(sectionRows(basics), control)
                            Text(moreSettingsTitle(), style = MaterialTheme.typography.titleMedium, color = MaterialTheme.colorScheme.primary)
                            SectionList(editorSections.filter { it.id != basics }, { page = it }, testRow)
                        } else SearchRows(matches, editorSections, state.core.hostEditorNoMatch(term), control)
                    }
                    else -> SectionRows(sectionRows(page!!), control)
                }
            }
        }
    }
    if (askHttp) {
        AlertDialog(
            onDismissRequest = { askHttp = false },
            title = { Text("Use HTTP?") },
            text = { Text(winrmHttpWarning()) },
            confirmButton = { TextButton(onClick = { askHttp = false; changeLink(true) }) { Text("Use HTTP") } },
            dismissButton = { TextButton(onClick = { askHttp = false }) { Text("Cancel") } },
        )
    }
    if (newFolder) {
        var folderName by remember { mutableStateOf("") }
        FormDialog(
            onDismissRequest = { newFolder = false },
            title = { Text("New folder") },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedTextField(folderName, { folderName = it }, label = { Text("Name") }, singleLine = true, modifier = Modifier.fillMaxWidth())
                    Caption("Made inside " + (wsFolders.firstOrNull { it.id == folderId }?.path ?: "the top of the workspace") + ".")
                }
            },
            confirmButton = {
                TextButton(enabled = folderName.isNotBlank(), onClick = {
                    state.newFolder(ws, folderId.ifEmpty { null }, folderName) { id -> folderId = id; newFolder = false }
                }) { Text("Make folder") }
            },
            dismissButton = { TextButton(onClick = { newFolder = false }) { Text("Cancel") } },
        )
    }
}
