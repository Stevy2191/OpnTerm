// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Cloud
import androidx.compose.material.icons.filled.Sync
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExtendedFloatingActionButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.OutlinedButton
import androidx.activity.compose.rememberLauncherForActivityResult
import com.journeyapps.barcodescanner.ScanContract
import com.journeyapps.barcodescanner.ScanOptions
import uniffi.opnterm_mobile.readPairCode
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
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import io.github.stevy2191.opnterm.Screen
import uniffi.opnterm_mobile.ServerInfo

/** Linked servers: their state, syncing, and linking a new one. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ServersScreen(state: AppState) {
    val servers by state.servers.collectAsStateWithLifecycle()
    val syncing by state.syncing.collectAsStateWithLifecycle()
    // Read again after each sync.
    val invitations = remember(servers, syncing) { state.core.invitations() }
    val error by state.error.collectAsStateWithLifecycle()
    var linking by rememberSaveable { mutableStateOf(false) }
    var linkUrl by rememberSaveable { mutableStateOf("") }
    var linkLogin by rememberSaveable { mutableStateOf("") }
    // An opnterm://link opened from the camera app: the form, filled in.
    val pair by state.pendingPair.collectAsStateWithLifecycle()
    LaunchedEffect(pair) {
        pair?.let {
            linkUrl = it.server
            linkLogin = it.login ?: ""
            linking = true
            state.takePair()
        }
    }
    var unlocking by remember { mutableStateOf<ServerInfo?>(null) }
    var removing by remember { mutableStateOf<ServerInfo?>(null) }
    LaunchedEffect(Unit) { state.reloadServers() }
    BackHandler { state.go(Screen.Settings) }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Servers") },
                navigationIcon = {
                    IconButton(onClick = { state.go(Screen.Settings) }) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") }
                },
                actions = {
                    if (servers.isNotEmpty()) {
                        if (syncing) {
                            CircularProgressIndicator(Modifier.padding(12.dp).height(20.dp))
                        } else {
                            IconButton(onClick = { state.syncNow() }) { Icon(Icons.Filled.Sync, "Sync now") }
                        }
                    }
                },
            )
        },
        floatingActionButton = {
            if (servers.isNotEmpty()) {
                ExtendedFloatingActionButton(
                    onClick = { linkUrl = ""; linkLogin = ""; linking = true },
                    icon = { Icon(Icons.Filled.Add, null) },
                    text = { Text("Link a server") },
                )
            }
        },
    ) { pad ->
        LazyColumn(Modifier.fillMaxSize().padding(pad), contentPadding = PaddingValues(bottom = 88.dp)) {
            error?.let { item { Text(it, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(16.dp)) } }
            if (servers.isEmpty()) {
                item {
                    Column(
                        Modifier.fillMaxWidth().padding(horizontal = 32.dp, vertical = 56.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Icon(Icons.Filled.Cloud, null, tint = MaterialTheme.colorScheme.primary)
                        Text("Link an OpnTerm server", style = MaterialTheme.typography.titleLarge)
                        Text(
                            "Sign in to your OpnTerm server to get the hosts you keep there on this phone. " +
                                "Changes sync both ways, encrypted.",
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            textAlign = TextAlign.Center,
                        )
                        Button(onClick = { linkUrl = ""; linkLogin = ""; linking = true }, modifier = Modifier.testTag("link-server")) {
                            Text("Link a server")
                        }
                    }
                }
            }
            items(invitations, key = { it.id }) { i ->
                Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(i.title, Modifier.weight(1f))
                    TextButton(onClick = { state.askInvitationAgain(i) }) { Text("Answer\u2026") }
                }
            }
            items(servers, key = { it.id }) { s ->
                ServerCard(
                    s,
                    onUnlock = { unlocking = s },
                    onSignIn = { linkUrl = s.url; linkLogin = s.email; linking = true },
                    onSignOut = { state.signOutServer(s.id) },
                    onRemove = { removing = s },
                    onHandOver = { state.askHandOverAgain(s.id) },
                    onFollow = { state.askWentBackAgain(s.id) },
                )
            }
        }
    }

    if (linking) {
        LinkDialog(state, linkUrl, linkLogin) { linking = false }
    }
    unlocking?.let { s ->
        UnlockServerDialog(state, s) { unlocking = null }
    }
    removing?.let { s ->
        AlertDialog(
            onDismissRequest = { removing = null },
            title = { Text("Remove ${s.email}?") },
            text = {
                Text(
                    "Its workspaces and hosts are removed from this phone and it is signed out. " +
                        "The server keeps everything; link it again to get them back.",
                )
            },
            confirmButton = { TextButton(onClick = { state.removeServer(s.id); removing = null }) { Text("Remove") } },
            dismissButton = { TextButton(onClick = { removing = null }) { Text("Cancel") } },
        )
    }
}

private fun statusLabel(s: ServerInfo) = when (s.status) {
    "signed_in" -> "Signed in"
    "connecting" -> "Connecting…"
    "offline" -> "Offline: changes sync when the server is back"
    "signed_out" -> "Signed out"
    "locked" -> "Locked"
    else -> s.status
}

private fun ago(unix: Long?): String? {
    unix ?: return null
    val secs = System.currentTimeMillis() / 1000 - unix
    return when {
        secs < 60 -> "synced just now"
        secs < 3600 -> "synced ${secs / 60} min ago"
        else -> "synced ${secs / 3600} h ago"
    }
}

@Composable
private fun ServerCard(
    s: ServerInfo,
    onUnlock: () -> Unit,
    onSignIn: () -> Unit,
    onSignOut: () -> Unit,
    onRemove: () -> Unit,
    onHandOver: () -> Unit,
    onFollow: () -> Unit,
) {
    Card(
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainerHigh),
        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp).testTag("server-card"),
    ) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(s.email, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(
                s.url,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                StatusDot(
                    when (s.status) {
                        "signed_in" -> Connected
                        "connecting", "offline" -> Connecting
                        else -> ClosedGrey
                    },
                )
                Text(
                    listOfNotNull(statusLabel(s), ago(s.lastSync).takeIf { s.status == "signed_in" }).joinToString(" · "),
                    style = MaterialTheme.typography.bodySmall,
                    modifier = Modifier.testTag("server-status"),
                )
            }
            if (s.workspaces.isNotEmpty()) {
                Text(
                    "Workspaces: " + s.workspaces.joinToString(", ") { it.name },
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            s.error?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error) }
            if (s.canFollow) TextButton(onClick = onFollow) { Text("Choose\u2026") }
            s.handOverNote?.let {
                Text(
                    it,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.testTag("hand-over-note"),
                )
                if (s.canHandOver) TextButton(onClick = onHandOver) { Text("Switch over\u2026") }
            }
            Spacer(Modifier.height(4.dp))
            Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                when (s.status) {
                    "locked" -> TextButton(onClick = onUnlock) { Text("Unlock") }
                    "signed_out" -> TextButton(onClick = onSignIn) { Text("Sign in again") }
                    else -> TextButton(onClick = onSignOut) { Text("Sign out") }
                }
                TextButton(onClick = onRemove) { Text("Remove from phone") }
            }
        }
    }
}

private enum class LinkStage { Address, ConfirmHttp, SignIn, Code }

/** Address → (plain http warning) → sign in → (two-factor code). */
@Composable
private fun LinkDialog(state: AppState, startUrl: String, startLogin: String, onClose: () -> Unit) {
    val busy by state.busy.collectAsStateWithLifecycle()
    val error by state.error.collectAsStateWithLifecycle()
    var stage by rememberSaveable { mutableStateOf(LinkStage.Address) }
    var url by rememberSaveable { mutableStateOf(startUrl) }
    var address by rememberSaveable { mutableStateOf("") }
    var login by rememberSaveable { mutableStateOf(startLogin) }
    var password by remember { mutableStateOf("") }
    var code by remember { mutableStateOf("") }
    val close = {
        state.linkCancel()
        state.clearError()
        onClose()
    }
    val check = { plainOk: Boolean ->
        state.linkCheck(url, plainOk) { c ->
            address = c.address
            stage = if (c.needsHttpOk) LinkStage.ConfirmHttp else LinkStage.SignIn
        }
    }
    // The server's Settings > Account and security > Link a phone code.
    var scanProblem by remember { mutableStateOf<String?>(null) }
    val activity = androidx.activity.compose.LocalActivity.current
    val scan = rememberLauncherForActivityResult(ScanContract()) { result ->
        val text = result.contents ?: return@rememberLauncherForActivityResult
        val pair = readPairCode(text)
        if (pair == null) {
            scanProblem = "That isn't an OpnTerm server's code. Show it on the server's web page: Settings, Account and security, Link a phone."
        } else {
            scanProblem = null
            url = pair.server
            pair.login?.let { login = it }
            check(false)
        }
    }
    // Opened from a link: the address is shown filled in, and nothing is
    // contacted until the user taps Next.
    val done = { linked: Boolean ->
        password = ""
        code = ""
        if (linked) onClose() else stage = LinkStage.Code
    }
    FormDialog(
        onDismissRequest = close,
        title = {
            Text(
                when (stage) {
                    LinkStage.Address -> "Link a server"
                    LinkStage.ConfirmHttp -> "Not encrypted"
                    LinkStage.SignIn -> "Sign in"
                    LinkStage.Code -> "Two-factor code"
                },
            )
        },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                when (stage) {
                    LinkStage.Address -> {
                        Text(
                            "The address of your OpnTerm server: the one you open in a browser.",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        OutlinedTextField(
                            url, { url = it.trim() },
                            label = { Text("Server address") },
                            placeholder = { Text("https://opnterm.example.com") },
                            singleLine = true,
                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri),
                            modifier = Modifier.fillMaxWidth().testTag("link-url"),
                        )
                        OutlinedButton(onClick = {
                            scan.launch(
                                ScanOptions()
                                    .setDesiredBarcodeFormats(ScanOptions.QR_CODE)
                                    .setPrompt("Scan the code from the server's web page: Settings, Account and security, Link a phone")
                                    .setBeepEnabled(false)
                                    .setOrientationLocked(false),
                            )
                        }) { Text("Scan QR code") }
                        scanProblem?.let { Text(it, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall) }
                    }
                    LinkStage.ConfirmHttp -> Text(
                        "$address uses plain http://. Your data stays encrypted, but the sign-in " +
                            "and its tokens cross the network readable. Only continue on a network you trust.",
                    )
                    LinkStage.SignIn -> {
                        Text(address, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        OutlinedTextField(
                            login, { login = it.trim() },
                            label = { Text("Email or user name") },
                            singleLine = true,
                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Email),
                            modifier = Modifier.fillMaxWidth().testTag("link-login"),
                        )
                        PasswordField(password, "Password", { password = it }) {
                            state.linkSignIn(login, password, done)
                        }
                        Text(
                            "Use the same password as this phone's vault and one unlock (or your fingerprint) opens both.",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        // A passkey in place of the two-factor code (Android 14+:
                        // the system's passkey providers).
                        if (android.os.Build.VERSION.SDK_INT >= 34 && activity != null) {
                            OutlinedButton(
                                enabled = !busy && password.isNotEmpty(),
                                onClick = { state.linkPasskey(activity, password, done) },
                            ) { Text("Sign in with a passkey") }
                            Text(
                                "A passkey you added on the server's web page replaces the two-factor code. The password still opens the vault.",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    }
                    LinkStage.Code -> {
                        Text("Enter the code from your authenticator app, or a recovery code.")
                        OutlinedTextField(
                            code, { code = it.trim() },
                            label = { Text("Code") },
                            singleLine = true,
                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }
                }
                error?.let { Text(it, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall) }
                if (busy) CircularProgressIndicator()
            }
        },
        confirmButton = {
            TextButton(
                enabled = !busy && when (stage) {
                    LinkStage.Address -> url.isNotBlank()
                    LinkStage.ConfirmHttp -> true
                    LinkStage.SignIn -> login.isNotBlank() && password.isNotEmpty()
                    LinkStage.Code -> code.isNotBlank()
                },
                onClick = {
                    when (stage) {
                        LinkStage.Address -> check(false)
                        LinkStage.ConfirmHttp -> check(true)
                        LinkStage.SignIn -> state.linkSignIn(login, password, done)
                        LinkStage.Code -> state.linkCode(code, done)
                    }
                },
                modifier = Modifier.testTag("link-next"),
            ) {
                Text(
                    when (stage) {
                        LinkStage.ConfirmHttp -> "Continue anyway"
                        LinkStage.SignIn -> "Sign in"
                        LinkStage.Code -> "Verify"
                        LinkStage.Address -> "Continue"
                    },
                )
            }
        },
        dismissButton = { TextButton(onClick = close) { Text("Cancel") } },
    )
}

@Composable
private fun UnlockServerDialog(state: AppState, s: ServerInfo, onClose: () -> Unit) {
    val busy by state.busy.collectAsStateWithLifecycle()
    val error by state.error.collectAsStateWithLifecycle()
    var password by remember { mutableStateOf("") }
    val go = { state.unlockServer(s.id, password) { onClose() } }
    FormDialog(
        onDismissRequest = { state.clearError(); onClose() },
        title = { Text("Unlock ${s.email}") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text("Its password differs from this phone's vault, so it stays locked until you enter it.")
                PasswordField(password, "Account password", { password = it }) { go() }
                error?.let { Text(it, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall) }
                if (busy) CircularProgressIndicator()
            }
        },
        confirmButton = { TextButton(enabled = !busy && password.isNotEmpty(), onClick = { go() }) { Text("Unlock") } },
        dismissButton = { TextButton(onClick = { state.clearError(); onClose() }) { Text("Cancel") } },
    )
}
