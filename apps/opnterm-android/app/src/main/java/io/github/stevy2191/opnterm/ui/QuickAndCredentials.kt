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
import androidx.compose.material3.AlertDialog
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
import uniffi.opnterm_mobile.QuickInput

/**
 * A private key, pasted or imported from a file. `key` is what was taken
 * (null: none yet); `shown` its public half once it reads.
 */
@Composable
fun KeyPicker(passphrase: String, onKey: (String) -> Unit, note: String?) {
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
            }) { Text("Paste") }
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
                listOf("ssh" to "SSH", "telnet" to "Telnet").forEachIndexed { i, (v, l) ->
                    SegmentedButton(selected = protocol == v, onClick = { protocol = v }, shape = SegmentedButtonDefaults.itemShape(i, 2)) { Text(l) }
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
                    placeholder = { Text(if (protocol == "ssh") "22" else "23") }, singleLine = true,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                    modifier = Modifier.weight(0.45f),
                )
            }
            if (protocol == "ssh") {
                OutlinedTextField(username, { username = it }, label = { Text("Username") }, singleLine = true, modifier = Modifier.fillMaxWidth())
                SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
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

/** Credentials (#103): the saved passwords and keys, which hosts use them; add, edit, delete. */
@Composable
fun CredentialsDialog(state: AppState, onClose: () -> Unit) {
    val list by state.credentials.collectAsStateWithLifecycle()
    var editing by remember { mutableStateOf<CredentialInfo?>(null) }
    var adding by remember { mutableStateOf(false) }
    var deleting by remember { mutableStateOf<CredentialInfo?>(null) }
    LaunchedEffect(Unit) { state.reloadCredentials() }
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text("Credentials") },
        text = {
            Column(Modifier.heightIn(max = 480.dp).verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                if (list.isEmpty()) {
                    Text(
                        "No saved credentials yet. A saved password or key can be shared by several hosts: change it once, for all of them.",
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                list.forEach { c ->
                    Column(Modifier.fillMaxWidth().clickable { editing = c }.padding(vertical = 8.dp)) {
                        Text(c.name, style = MaterialTheme.typography.bodyLarge)
                        val how = when (c.kind) {
                            "password" -> "Password"
                            "key" -> "SSH key"
                            "ask" -> "Asked each time"
                            else -> "Made on the desktop"
                        }
                        Text(
                            listOfNotNull(c.username.ifBlank { null }, how).joinToString(" · "),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        Text(
                            if (c.usedBy.isEmpty()) "Not used by any host" else "Used by " + c.usedBy.joinToString(", "),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 2,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    HorizontalDivider()
                }
                OutlinedButton(onClick = { adding = true }, modifier = Modifier.fillMaxWidth().padding(top = 8.dp)) { Text("New credential") }
            }
        },
        confirmButton = { TextButton(onClick = onClose) { Text("Done") } },
    )
    if (adding || editing != null) {
        CredentialEditor(state, editing, onDelete = { deleting = it; editing = null }) { adding = false; editing = null }
    }
    deleting?.let { c ->
        AlertDialog(
            onDismissRequest = { deleting = null },
            title = { Text("Delete credential?") },
            text = { Text(uniffi.opnterm_mobile.deleteCredentialQuestion(c.name, c.usedBy)) },
            confirmButton = { TextButton(onClick = { state.deleteCredential(c.id); deleting = null }) { Text("Delete") } },
            dismissButton = { TextButton(onClick = { deleting = null }) { Text("Cancel") } },
        )
    }
}

@Composable
private fun CredentialEditor(state: AppState, c: CredentialInfo?, onDelete: (CredentialInfo) -> Unit, onClose: () -> Unit) {
    val workspaces by state.workspaces.collectAsStateWithLifecycle()
    var workspaceId by remember { mutableStateOf(c?.workspaceId ?: state.defaultWorkspace() ?: workspaces.firstOrNull()?.id ?: "") }
    var name by remember { mutableStateOf(c?.name ?: "") }
    var username by remember { mutableStateOf(c?.username ?: "") }
    var useKey by remember { mutableStateOf(c?.kind == "key") }
    var password by remember { mutableStateOf("") }
    var key by remember { mutableStateOf<String?>(null) }
    var passphrase by remember { mutableStateOf("") }
    val (pubKey, problem) = keyNote(key, passphrase)
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text(if (c == null) "New credential" else "Edit credential") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                if (c == null && workspaces.size > 1) {
                    Text("Workspace", style = MaterialTheme.typography.labelMedium)
                    Picker(
                        workspaces.firstOrNull { it.id == workspaceId }?.name ?: "Choose",
                        workspaces.map { it.name + (it.server?.let { " (synced)" } ?: "") to it.id },
                    ) { workspaceId = it }
                }
                OutlinedTextField(name, { name = it }, label = { Text("Name") }, singleLine = true, modifier = Modifier.fillMaxWidth())
                OutlinedTextField(username, { username = it }, label = { Text("Username") }, singleLine = true, modifier = Modifier.fillMaxWidth())
                SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
                    listOf(false to "Password", true to "SSH key").forEachIndexed { i, (k, l) ->
                        SegmentedButton(selected = useKey == k, onClick = { useKey = k }, shape = SegmentedButtonDefaults.itemShape(i, 2)) { Text(l) }
                    }
                }
                if (useKey) {
                    c?.publicKey?.takeIf { key == null }?.let {
                        Text(it, style = MaterialTheme.typography.bodySmall, fontFamily = FontFamily.Monospace, maxLines = 3, overflow = TextOverflow.Ellipsis)
                    }
                    KeyPicker(passphrase, { key = it }, problem ?: pubKey?.let { "Key: $it" })
                    if (problem != null) PasswordField(passphrase, "Key passphrase (if it has one)", { passphrase = it })
                } else {
                    PasswordField(
                        password,
                        if (c?.kind == "password") "New password (blank keeps it)" else "Password (blank: asked each time)",
                        { password = it },
                    )
                }
                if (c != null) TextButton(onClick = { onDelete(c) }) { Text("Delete credential", color = MaterialTheme.colorScheme.error) }
            }
        },
        confirmButton = {
            TextButton(
                enabled = name.isNotBlank() && workspaceId.isNotEmpty() && (!useKey || pubKey != null || c?.kind == "key"),
                onClick = {
                    state.saveCredential(
                        CredentialInput(
                            id = c?.id,
                            workspaceId = workspaceId,
                            name = name,
                            username = username,
                            password = when {
                                useKey -> null
                                c?.kind == "password" -> password.ifEmpty { null }
                                else -> password
                            },
                            privateKey = when {
                                useKey -> key
                                c?.kind == "key" -> ""
                                else -> null
                            },
                            passphrase = if (useKey && key != null) passphrase else null,
                        ),
                    ) { onClose() }
                },
            ) { Text("Save") }
        },
        dismissButton = { TextButton(onClick = onClose) { Text("Cancel") } },
    )
}
