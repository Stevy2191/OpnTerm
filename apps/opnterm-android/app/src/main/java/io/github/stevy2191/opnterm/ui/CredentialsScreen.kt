// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.Add
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import io.github.stevy2191.opnterm.Screen
import io.github.stevy2191.opnterm.session.SessionStatus
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.opnterm_mobile.CredentialDetailInfo
import uniffi.opnterm_mobile.CredentialInfo
import uniffi.opnterm_mobile.CredentialListFilter
import uniffi.opnterm_mobile.CredentialRowInfo
import uniffi.opnterm_mobile.HostInfo
import uniffi.opnterm_mobile.InstallOutcome

/** The filter chips' names. */
private fun CredentialListFilter.label() = when (this) {
    CredentialListFilter.ALL -> "All"
    CredentialListFilter.PASSWORDS -> "Passwords"
    CredentialListFilter.KEYS -> "Keys"
    CredentialListFilter.AGENT -> "Agent"
}

/** What a credential signs in with, for the detail's header. */
internal fun kindLine(kind: String) = when (kind) {
    "password" -> "Password sign-in"
    "key" -> "Key sign-in"
    "ask" -> "Asks when you connect"
    else -> "Made on the desktop"
}

/**
 * Credentials: the saved passwords and keys of the workspace shown, with
 * the filter chips; a row opens the credential's page, + adds one.
 */
@Composable
fun CredentialsScreen(state: AppState) {
    val ws = shownWorkspaceNow(state)
    val workspaces by state.workspaces.collectAsStateWithLifecycle()
    val creds by state.credentials.collectAsStateWithLifecycle()
    var filter by rememberSaveable { mutableStateOf(CredentialListFilter.ALL) }
    var adding by remember { mutableStateOf(false) }
    val rows by produceState(emptyList<CredentialRowInfo>(), ws, filter, creds) {
        value = if (ws == null) {
            emptyList()
        } else {
            withContext(Dispatchers.Default) {
                runCatching { state.core.credentialRows(ws, filter, "") }.getOrDefault(emptyList())
            }
        }
    }
    BackHandler { state.go(Screen.Settings) }
    CredentialsListContent(
        rows = rows,
        any = creds.isNotEmpty(),
        synced = workspaces.firstOrNull { it.id == ws }?.server != null,
        filter = filter,
        onFilter = { filter = it },
        onBack = { state.go(Screen.Settings) },
        onNew = { adding = true },
        onOpen = { state.go(Screen.Credential(it)) },
    )
    if (adding) {
        CredentialEditor(state, null, workspace = ws, onDelete = {}) { adding = false }
    }
}

/** The list itself, from what the core gave (no state of its own). */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun CredentialsListContent(
    rows: List<CredentialRowInfo>,
    any: Boolean,
    synced: Boolean,
    filter: CredentialListFilter,
    onFilter: (CredentialListFilter) -> Unit,
    onBack: () -> Unit,
    onNew: () -> Unit,
    onOpen: (String) -> Unit,
) {
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Credentials") },
                navigationIcon = { IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") } },
                actions = { IconButton(onClick = onNew) { Icon(Icons.Filled.Add, "New credential") } },
            )
        },
    ) { pad ->
        LazyColumn(Modifier.fillMaxSize().padding(pad).testTag("credentials-list")) {
            item {
                Row(
                    Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp, vertical = 8.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    CredentialListFilter.entries.forEach { f ->
                        FilterChip(selected = filter == f, onClick = { onFilter(f) }, label = { Text(f.label()) })
                    }
                }
            }
            if (rows.isEmpty()) {
                item {
                    Text(
                        if (any) {
                            "No credentials here."
                        } else {
                            "No saved credentials yet. A saved password or key can be shared by several hosts: change it once, for all of them."
                        },
                        modifier = Modifier.padding(16.dp),
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            items(rows, key = { it.id }) { r ->
                ListItem(
                    headlineContent = { Text(r.name) },
                    supportingContent = { Text(r.subtitle) },
                    trailingContent = { Icon(Icons.AutoMirrored.Filled.KeyboardArrowRight, null, tint = MaterialTheme.colorScheme.onSurfaceVariant) },
                    modifier = Modifier.clickable { onOpen(r.id) },
                )
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
            }
            item {
                Text(
                    if (synced) {
                        "Synced to all your devices, encrypted. Your server can read them to connect for you."
                    } else {
                        "Kept on this phone only, encrypted. Nothing here is synced."
                    },
                    modifier = Modifier.fillMaxWidth().padding(16.dp),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    textAlign = TextAlign.Center,
                )
            }
        }
    }
}

/**
 * One credential's page: who it signs in as, its public key (copy, install
 * on a host), where it is the default and which hosts use it, and notes.
 * Edit, Duplicate and Delete are at the top.
 */
@Composable
fun CredentialDetailScreen(state: AppState, id: String) {
    val creds by state.credentials.collectAsStateWithLifecycle()
    val hosts by state.hosts.collectAsStateWithLifecycle()
    val info = creds.firstOrNull { it.id == id }
    val detail by produceState<CredentialDetailInfo?>(null, id, creds) {
        value = withContext(Dispatchers.Default) { runCatching { state.core.credentialDetail(id) }.getOrNull() }
    }
    var editing by remember { mutableStateOf(false) }
    var deleting by remember { mutableStateOf(false) }
    var installing by remember { mutableStateOf(false) }
    var installOn by remember { mutableStateOf<HostInfo?>(null) }
    val snackbar = remember { SnackbarHostState() }
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    BackHandler { state.go(Screen.Credentials) }
    // Deleted from another device (or not there): back to the list.
    LaunchedEffect(info == null) {
        if (info == null) {
            kotlinx.coroutines.delay(1500)
            state.go(Screen.Credentials)
        }
    }
    if (info == null) return
    CredentialDetailContent(
        info = info,
        detail = detail,
        snackbar = snackbar,
        onBack = { state.go(Screen.Credentials) },
        onEdit = { editing = true },
        onDuplicate = { state.duplicateCredential(info.id) { state.go(Screen.Credential(it)) } },
        onDelete = { deleting = true },
        onCopy = { key ->
            val clipboard = context.getSystemService(android.content.ClipboardManager::class.java)
            clipboard.setPrimaryClip(android.content.ClipData.newPlainText("Public key", key))
            scope.launch { snackbar.showSnackbar("Public key copied") }
        },
        onInstall = { installing = true },
        onOpenHost = { state.openLink("opnterm://host/$it") },
    )
    if (editing) CredentialEditor(state, info, workspace = null, onDelete = { editing = false; deleting = true }) { editing = false }
    if (deleting) {
        AlertDialog(
            onDismissRequest = { deleting = false },
            title = { Text("Delete credential?") },
            text = {
                val defaults = detail?.defaultFor.orEmpty()
                var text = uniffi.opnterm_mobile.deleteCredentialQuestion(info.name, info.usedBy)
                if (defaults.isNotEmpty()) {
                    text += " It is the default for " + defaults.joinToString(", ") {
                        if (it.kind == "folder") "the ${it.name} folder" else "the ${it.name} workspace"
                    } + "."
                }
                Text(text)
            },
            confirmButton = {
                TextButton(onClick = { deleting = false; state.deleteCredential(info.id); state.go(Screen.Credentials) }) { Text("Delete") }
            },
            dismissButton = { TextButton(onClick = { deleting = false }) { Text("Cancel") } },
        )
    }
    val pub = detail?.publicKey
    if (installing && pub != null) {
        InstallHostSheet(
            hosts = hosts.filter { it.protocol == "ssh" && it.workspaceId == info.workspaceId }.sortedBy { it.name.lowercase() },
            onDismiss = { installing = false },
            onPick = { installing = false; installOn = it },
        )
    }
    val target = installOn
    if (target != null && pub != null) {
        InstallDialog(state, target, pub) { installOn = null }
    }
}

/** A labelled row of the detail page. */
@Composable
private fun DetailRow(label: String, content: @Composable () -> Unit) {
    Column(Modifier.fillMaxWidth().padding(vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(label, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        content()
    }
    HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
}

@Composable
private fun Help(text: String) {
    Text(text, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

/** A small rounded tag, tappable when `onClick` is given. */
@Composable
private fun Pill(text: String, onClick: (() -> Unit)? = null, panel: Boolean = false) {
    val colors = MaterialTheme.colorScheme
    val shape = RoundedCornerShape(8.dp)
    val mod = if (onClick != null) Modifier.clickable(onClick = onClick) else Modifier
    Surface(
        shape = shape,
        color = if (panel) colors.surfaceVariant else colors.surface,
        border = if (panel) null else BorderStroke(1.dp, colors.outline),
        modifier = mod,
    ) {
        Text(text, Modifier.padding(horizontal = 10.dp, vertical = 5.dp), style = MaterialTheme.typography.bodySmall)
    }
}

/** The detail page itself, from what the core gave. */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
fun CredentialDetailContent(
    info: CredentialInfo,
    detail: CredentialDetailInfo?,
    snackbar: SnackbarHostState,
    onBack: () -> Unit,
    onEdit: () -> Unit,
    onDuplicate: () -> Unit,
    onDelete: () -> Unit,
    onCopy: (String) -> Unit,
    onInstall: () -> Unit,
    onOpenHost: (String) -> Unit,
) {
    Scaffold(
        snackbarHost = { SnackbarHost(snackbar) },
        topBar = {
            TopAppBar(
                title = { Text("Credentials") },
                navigationIcon = { IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") } },
            )
        },
    ) { pad ->
        Column(
            Modifier.fillMaxSize().padding(pad).verticalScroll(rememberScrollState()).padding(horizontal = 16.dp).navigationBarsPadding(),
        ) {
            Text(info.name, style = MaterialTheme.typography.titleLarge, modifier = Modifier.padding(top = 16.dp))
            Text(kindLine(info.kind), color = MaterialTheme.colorScheme.onSurfaceVariant)
            FlowRow(
                Modifier.padding(top = 12.dp, bottom = 4.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                OutlinedButton(onClick = onEdit) { Text("Edit") }
                OutlinedButton(onClick = onDuplicate) { Text("Duplicate") }
                OutlinedButton(onClick = onDelete) { Text("Delete", color = MaterialTheme.colorScheme.error) }
            }
            if (detail == null) {
                CircularProgressIndicator(Modifier.padding(24.dp).align(Alignment.CenterHorizontally))
                return@Column
            }
            HorizontalDivider(Modifier.padding(top = 8.dp), color = MaterialTheme.colorScheme.outlineVariant)
            DetailRow("Username") {
                if (detail.username.isBlank()) {
                    Text("Not set", color = MaterialTheme.colorScheme.onSurfaceVariant)
                } else {
                    Text(detail.username)
                }
            }
            DetailRow("Signs in with") {
                Text(detail.signsInWith)
                if (info.kind == "key") Help("The private key is never shown, exported plain, or sent to the server unencrypted.")
            }
            detail.publicKey?.let { pub ->
                DetailRow("Public key") {
                    Text(pub, style = MaterialTheme.typography.bodySmall, fontFamily = FontFamily.Monospace, maxLines = 4, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        OutlinedButton(onClick = { onCopy(pub) }) { Text("Copy") }
                        OutlinedButton(onClick = onInstall) { Text("Install on a host…") }
                    }
                    Help("Install adds it to the host's authorized_keys, signing in once with what the host uses now.")
                }
            }
            DetailRow("Default for") {
                if (detail.defaultFor.isEmpty()) {
                    Text("Not a folder or workspace default.", color = MaterialTheme.colorScheme.onSurfaceVariant)
                } else {
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        detail.defaultFor.forEach {
                            Pill(if (it.kind == "folder") "▸ ${it.name} folder" else "${it.name} workspace")
                        }
                    }
                    Help("Hosts in this folder use it unless they pick another.")
                }
            }
            DetailRow("Used by") {
                if (detail.usedBy.isEmpty()) {
                    Text("Not used by any host.", color = MaterialTheme.colorScheme.onSurfaceVariant)
                } else {
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        detail.usedBy.forEach { Pill(it.name, onClick = { onOpenHost(it.id) }, panel = true) }
                        if (detail.usedByMore > 0u) Help("+${detail.usedByMore} more")
                    }
                    Help("Click a host to open it.")
                }
            }
            DetailRow("Notes") {
                if (detail.notes.isEmpty()) {
                    Text("No notes. Edit the credential to add some.", color = MaterialTheme.colorScheme.onSurfaceVariant)
                } else {
                    Text(detail.notes)
                }
            }
        }
    }
}

/** "Install on a host…": the workspace's SSH hosts to pick from. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun InstallHostSheet(hosts: List<HostInfo>, onDismiss: () -> Unit, onPick: (HostInfo) -> Unit) {
    ModalBottomSheet(onDismissRequest = onDismiss, modifier = Modifier.testTag("install-hosts")) {
        Column(Modifier.padding(horizontal = 16.dp).padding(bottom = 16.dp).navigationBarsPadding()) {
            Text("Install on a host…", style = MaterialTheme.typography.titleLarge)
            Help("Install adds it to the host's authorized_keys, signing in once with what the host uses now.")
            if (hosts.isEmpty()) {
                Text(
                    "No SSH hosts in this workspace.",
                    modifier = Modifier.padding(vertical = 24.dp),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            LazyColumn(Modifier.heightIn(max = 480.dp).padding(top = 8.dp)) {
                items(hosts, key = { it.id }) { h ->
                    ListItem(
                        headlineContent = { Text(h.name) },
                        supportingContent = { Text(h.userAtAddress()) },
                        modifier = Modifier.clickable { onPick(h) },
                    )
                }
            }
        }
    }
}

/**
 * Installs `publicKey` on `host` over a command connection (no terminal),
 * signing in with what the host uses now; a host set to ask each time
 * prompts once. Says what happened, or the host's own message.
 */
@Composable
private fun InstallDialog(state: AppState, host: HostInfo, publicKey: String, onClose: () -> Unit) {
    val opened = remember(host.id) { runCatching { state.sessions.tmuxList(host) } }
    val conn = opened.getOrNull()
    DisposableEffect(conn) { onDispose { conn?.session?.disconnect() } }
    var result by remember { mutableStateOf<Result<InstallOutcome>?>(opened.exceptionOrNull()?.let { Result.failure(it) }) }
    LaunchedEffect(conn) {
        if (conn == null) return@LaunchedEffect
        val st = conn.status.first { it !is SessionStatus.Connecting }
        if (st is SessionStatus.Closed) {
            result = Result.failure(IllegalStateException(st.reason))
            return@LaunchedEffect
        }
        result = withContext(Dispatchers.IO) { runCatching { conn.session!!.installPublicKey(publicKey) } }
        conn.session?.disconnect()
    }
    if (conn != null) {
        val prompts by conn.prompts.collectAsStateWithLifecycle()
        prompts.firstOrNull()?.let { PromptDialog(conn, it) }
    }
    val done = result
    AlertDialog(
        onDismissRequest = { if (done != null) onClose() },
        title = { Text(host.name) },
        text = {
            when {
                done == null -> Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    CircularProgressIndicator(Modifier.padding(4.dp))
                    Text("Installing the key…")
                }
                done.isSuccess -> Text(
                    if (done.getOrNull() == InstallOutcome.ADDED) "Key added to ${host.name}" else "Key was already on ${host.name}",
                )
                else -> Text(done.exceptionOrNull()?.message ?: "Couldn't install the key.", color = MaterialTheme.colorScheme.error)
            }
        },
        confirmButton = { if (done != null) TextButton(onClick = onClose) { Text("Done") } },
        dismissButton = { if (done == null) TextButton(onClick = onClose) { Text("Cancel") } },
    )
}
