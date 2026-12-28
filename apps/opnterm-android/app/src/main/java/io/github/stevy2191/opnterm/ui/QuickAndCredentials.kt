// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.opnterm_mobile.CredentialInfo
import uniffi.opnterm_mobile.CredentialInput
import uniffi.opnterm_mobile.GeneratedKey
import uniffi.opnterm_mobile.KeyKind
import uniffi.opnterm_mobile.WorkspaceInfo
import uniffi.opnterm_mobile.QuickInput

/**
 * A private key, pasted or imported from a file. `key` is what was taken
 * (null: none yet); `shown` its public half once it reads.
 */
@Composable
fun KeyPicker(passphrase: String, onKey: (String) -> Unit, note: String?, pasteLabel: String = "Paste") {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var problem by remember { mutableStateOf<String?>(null) }
    val importKey = androidx.activity.compose.rememberLauncherForActivityResult(
        androidx.activity.result.contract.ActivityResultContracts.OpenDocument(),
    ) { uri ->
        if (uri != null) {
            scope.launch {
                val text = withContext(Dispatchers.IO) {
                    runCatching { context.contentResolver.openInputStream(uri)!!.use { it.readBytes().take(64 * 1024).toByteArray().decodeToString() } }
                }
                text.onSuccess { onKey(it); problem = null }.onFailure { problem = it.message }
            }
        }
    }
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            TextButton(onClick = { importKey.launch(arrayOf("*/*")) }) { Text("Import file") }
            TextButton(onClick = {
                val clip = context.getSystemService(android.content.ClipboardManager::class.java).primaryClip
                val text = clip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(context)?.toString()
                if (text.isNullOrBlank()) problem = "Copy a private key first." else { onKey(text); problem = null }
            }) { Text(pasteLabel) }
        }
        (problem ?: note)?.let {
            Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 3, overflow = TextOverflow.Ellipsis)
        }
    }
}

/** The public half of `key`, or why it doesn't read. */
fun keyNote(key: String?, passphrase: String): Pair<String?, String?> {
    if (key == null) return null to null
    return runCatching { uniffi.opnterm_mobile.checkSshKey(key, passphrase.ifEmpty { null }) }
        .fold({ it to null }, { null to (it.message ?: "Not a private key") })
}

/** Quick connect (#103): host, port, user, password or key; Save to my hosts keeps it. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun QuickConnectSheet(state: AppState, onClose: () -> Unit) {
    var address by remember { mutableStateOf("") }
    var port by remember { mutableStateOf("") }
    var protocol by remember { mutableStateOf("ssh") }
    var username by remember { mutableStateOf("") }
    var password by remember { mutableStateOf("") }
    var useKey by remember { mutableStateOf(false) }
    var key by remember { mutableStateOf<String?>(null) }
    var passphrase by remember { mutableStateOf("") }
    var save by remember { mutableStateOf(false) }
    val (pubKey, problem) = keyNote(key, passphrase)
    ModalBottomSheet(onDismissRequest = onClose) {
        Column(
            Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp).navigationBarsPadding(),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Text("Quick connect", style = MaterialTheme.typography.titleLarge)
            SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
                listOf("ssh" to "SSH", "telnet" to "Telnet", "winrm" to "PowerShell").forEachIndexed { i, (v, l) ->
                    SegmentedButton(selected = protocol == v, onClick = { protocol = v; if (v != "ssh") useKey = false }, shape = SegmentedButtonDefaults.itemShape(i, 3)) { Text(l, maxLines = 1) }
                }
            }
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(
                    address, { address = it }, label = { Text("Host or IP") }, singleLine = true,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri),
                    modifier = Modifier.weight(1f),
                )
                OutlinedTextField(
                    port, { port = it.filter(Char::isDigit).take(5) }, label = { Text("Port") },
                    placeholder = { Text(defaultPortOf(protocol).toString()) }, singleLine = true,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                    modifier = Modifier.weight(0.45f),
                )
            }
            if (protocol != "telnet") {
                OutlinedTextField(username, { username = it }, label = { Text("Username") }, singleLine = true, modifier = Modifier.fillMaxWidth())
                if (protocol == "ssh") SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
                    listOf(false to "Password", true to "Key").forEachIndexed { i, (k, l) ->
                        SegmentedButton(selected = useKey == k, onClick = { useKey = k }, shape = SegmentedButtonDefaults.itemShape(i, 2)) { Text(l) }
                    }
                }
                if (useKey) {
                    KeyPicker(passphrase, { key = it }, problem ?: pubKey?.let { "Key: $it" })
                    if (problem != null) PasswordField(passphrase, "Key passphrase (if it has one)", { passphrase = it })
                } else {
                    PasswordField(password, "Password (optional: asked when empty)", { password = it })
                }
            }
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text("Save to my hosts")
                    Text(
                        "Keep it after connecting. Off: nothing is saved; the password stays in memory until OpnTerm closes.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Switch(checked = save, onCheckedChange = { save = it })
            }
            Row(Modifier.fillMaxWidth().padding(bottom = 16.dp), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End)) {
                TextButton(onClick = onClose) { Text("Cancel") }
                Button(
                    enabled = address.isNotBlank() && (protocol != "ssh" || !useKey || pubKey != null),
                    onClick = {
                        state.quickConnect(
                            QuickInput(
                                address = address.trim(),
                                port = port.toIntOrNull()?.takeIf { it in 1..65535 }?.toUShort(),
                                protocol = protocol,
                                username = username.trim(),
                                password = if (useKey) "" else password,
                                privateKey = if (useKey) key ?: "" else "",
                                passphrase = if (useKey) passphrase else "",
                                save = save,
                            ),
                        ) { onClose() }
                    },
                ) { Text("Connect") }
            }
        }
    }
}

/** "ED25519" for `ssh-ed25519 AAAA…`, "RSA" for `ssh-rsa …`. */
private fun keyAlgorithm(publicKey: String): String =
    publicKey.trim().substringBefore(' ').removePrefix("ssh-").uppercase()

/** What the credential editor holds while it is open. */
internal class CredentialForm(c: CredentialInfo?, var workspaceId: String) {
    var name by mutableStateOf(c?.name ?: "")
    var username by mutableStateOf(c?.username ?: "")
    var useKey by mutableStateOf(c?.kind == "key")
    var password by mutableStateOf("")
    var key by mutableStateOf<String?>(null)
    var passphrase by mutableStateOf("")
    var notes by mutableStateOf(c?.notes ?: "")
    var kind by mutableStateOf(KeyKind.ED25519)
    var generating by mutableStateOf(false)
    var generated by mutableStateOf<GeneratedKey?>(null)
    var genProblem by mutableStateOf<String?>(null)
}

/**
 * The credential editor: new (`c` null) or changes. A key is pasted,
 * imported or generated here (Ed25519 or RSA 4096, with an optional
 * passphrase that encrypts it); the private key is never shown.
 * `workspace`: where a new one goes (else the default workspace).
 */
@Composable
internal fun CredentialEditor(
    state: AppState,
    c: CredentialInfo?,
    workspace: String?,
    onDelete: (CredentialInfo) -> Unit,
    onClose: () -> Unit,
) {
    val allWorkspaces by state.workspaces.collectAsStateWithLifecycle()
    val workspaces = allWorkspaces.filter { it.canEdit }
    val scope = rememberCoroutineScope()
    val form = remember {
        CredentialForm(c, c?.workspaceId ?: workspace ?: state.defaultWorkspace() ?: workspaces.firstOrNull()?.id ?: "")
    }
    // A generated key is known good; a pasted one is checked (a passphrase
    // can take a moment to try, so only when the key or passphrase changes).
    val (pubKey, problem) = remember(form.key, form.passphrase, form.generated) {
        form.generated?.let { it.publicKey to null } ?: keyNote(form.key, form.passphrase)
    }
    CredentialEditorDialog(
        form = form,
        c = c,
        workspaces = workspaces,
        pubKey = pubKey,
        problem = problem,
        onGenerate = {
            form.generating = true
            form.genProblem = null
            val comment = (form.username.trim().ifEmpty { "phone" }) + "@opnterm"
            val pass = form.passphrase.ifEmpty { null }
            val kind = form.kind
            scope.launch {
                val r = withContext(Dispatchers.Default) { runCatching { uniffi.opnterm_mobile.generateKey(kind, comment, pass) } }
                form.generating = false
                // The passphrase was edited while the key was made: the key is
                // encrypted with the old text, so it can't be used.
                if (r.isSuccess && form.passphrase.ifEmpty { null } != pass) {
                    form.genProblem = "The passphrase changed. Generate the key again."
                    return@launch
                }
                r.onSuccess { form.generated = it; form.key = it.privateKey }
                    .onFailure { form.genProblem = it.message ?: "Couldn't make a key" }
            }
        },
        onDelete = onDelete,
        onSave = {
            state.saveCredential(
                CredentialInput(
                    id = c?.id,
                    workspaceId = form.workspaceId,
                    name = form.name,
                    username = form.username,
                    password = when {
                        form.useKey -> null
                        c?.kind == "password" -> form.password.ifEmpty { null }
                        else -> form.password
                    },
                    privateKey = when {
                        form.useKey -> form.key
                        c?.kind == "key" -> ""
                        else -> null
                    },
                    passphrase = if (form.useKey && form.key != null) form.passphrase else null,
                    notes = form.notes,
                ),
            ) { onClose() }
        },
        onClose = onClose,
    )
}

/** The editor's dialog, from its form (no state of its own besides the form's). */
@Composable
internal fun CredentialEditorDialog(
    form: CredentialForm,
    c: CredentialInfo?,
    workspaces: List<WorkspaceInfo>,
    pubKey: String?,
    problem: String?,
    onGenerate: () -> Unit,
    onDelete: (CredentialInfo) -> Unit,
    onSave: () -> Unit,
    onClose: () -> Unit,
) {
    FormDialog(
        onDismissRequest = onClose,
        title = { Text(if (c == null) "New credential" else "Edit credential") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                if (c == null && workspaces.size > 1) {
                    Text("Workspace", style = MaterialTheme.typography.labelMedium)
                    Picker(
                        workspaces.firstOrNull { it.id == form.workspaceId }?.name ?: "Choose",
                        workspaces.map { it.name + (it.server?.let { " (synced)" } ?: "") to it.id },
                    ) { form.workspaceId = it }
                }
                OutlinedTextField(form.name, { form.name = it }, label = { Text("Name") }, singleLine = true, modifier = Modifier.fillMaxWidth())
                OutlinedTextField(form.username, { form.username = it }, label = { Text("Username") }, singleLine = true, modifier = Modifier.fillMaxWidth())
                Text("Signs in with", style = MaterialTheme.typography.labelMedium)
                SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
                    listOf(false to "Password", true to "Key").forEachIndexed { i, (k, l) ->
                        SegmentedButton(selected = form.useKey == k, onClick = { form.useKey = k }, shape = SegmentedButtonDefaults.itemShape(i, 2)) { Text(l) }
                    }
                }
                if (form.useKey) {
                    c?.publicKey?.takeIf { form.key == null }?.let {
                        Text(it, style = MaterialTheme.typography.bodySmall, fontFamily = FontFamily.Monospace, maxLines = 3, overflow = TextOverflow.Ellipsis)
                    }
                    KeyPicker(
                        form.passphrase,
                        { form.key = it; form.generated = null },
                        problem ?: form.genProblem ?: pubKey?.takeIf { form.generated == null }?.let { "Key: $it" },
                        pasteLabel = "Paste from clipboard",
                    )
                    Text("Type", style = MaterialTheme.typography.labelMedium)
                    SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
                        listOf(KeyKind.ED25519 to "Ed25519", KeyKind.RSA4096 to "RSA 4096").forEachIndexed { i, (k, l) ->
                            SegmentedButton(selected = form.kind == k, onClick = { form.kind = k }, shape = SegmentedButtonDefaults.itemShape(i, 2)) { Text(l) }
                        }
                    }
                    OutlinedButton(onClick = onGenerate, enabled = !form.generating, modifier = Modifier.fillMaxWidth()) {
                        Text(if (form.generating) "Generating\u2026" else "Generate new key")
                    }
                    form.generated?.let {
                        Text("\u2713 ${keyAlgorithm(it.publicKey)} ${it.fingerprint} created", style = MaterialTheme.typography.bodySmall)
                        Text(
                            "Generated on this device. Copy the public key or install it on hosts afterwards.",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    if (form.generated == null && (form.key == null || problem != null)) {
                        PasswordField(form.passphrase, "Passphrase (optional)", { form.passphrase = it })
                    }
                } else {
                    PasswordField(
                        form.password,
                        if (c?.kind == "password") "New password (blank keeps it)" else "Password (blank: asked each time)",
                        { form.password = it },
                    )
                }
                OutlinedTextField(form.notes, { form.notes = it }, label = { Text("Notes") }, minLines = 2, modifier = Modifier.fillMaxWidth())
                if (c != null) TextButton(onClick = { onDelete(c) }) { Text("Delete credential", color = MaterialTheme.colorScheme.error) }
            }
        },
        confirmButton = {
            TextButton(
                enabled = form.name.isNotBlank() && form.workspaceId.isNotEmpty() && !form.generating &&
                    (!form.useKey || pubKey != null || c?.kind == "key"),
                onClick = onSave,
            ) { Text("Save") }
        },
        dismissButton = { TextButton(onClick = onClose) { Text("Cancel") } },
    )
}
