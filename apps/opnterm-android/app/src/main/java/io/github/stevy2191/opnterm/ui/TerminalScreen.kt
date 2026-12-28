// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Code
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material.icons.filled.Close
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import io.github.stevy2191.opnterm.Screen
import io.github.stevy2191.opnterm.session.OpenSession
import io.github.stevy2191.opnterm.session.SessionStatus
import io.github.stevy2191.opnterm.term.Modifiers
import io.github.stevy2191.opnterm.term.TerminalView
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import androidx.compose.foundation.lazy.items
import uniffi.opnterm_mobile.EndKind
import uniffi.opnterm_mobile.certificateWords
import uniffi.opnterm_mobile.KeyPage
import uniffi.opnterm_mobile.sessionEndedKeepText
import uniffi.opnterm_mobile.Prompt
import uniffi.opnterm_mobile.winrmSetup

@Composable
fun TerminalScreen(state: AppState, open: OpenSession) {
    val context = LocalContext.current
    val status by open.status.collectAsStateWithLifecycle()
    val prompts by open.prompts.collectAsStateWithLifecycle()
    val revision by open.screenRevision.collectAsStateWithLifecycle()
    var modifiers by remember { mutableStateOf(Modifiers.NONE) }
    var menu by remember { mutableStateOf(false) }
    var keyboardShown by remember { mutableStateOf(true) }
    var plusOpen by remember { mutableStateOf(false) }
    var finding by remember { mutableStateOf(false) }
    var page by remember { mutableStateOf(KeyPage.MAIN) }
    var grid by remember { mutableStateOf<Pair<Int, Int>?>(null) }
    val view = remember {
        TerminalView(context).apply {
            onModifiersUsed = { modifiers = Modifiers.NONE }
            onGridSize = { c, r -> grid = c to r }
        }
    }
    view.onLongPress = { menu = true }

    // What the host's terminal does on its own (page 3, Terminal).
    val behaviour = remember(open, status) { open.session?.terminalBehaviour() }
    val endKind = remember(open, status) { if (status is SessionStatus.Closed) open.session?.endKind() else null }
    val reconnectNow = {
        state.sessions.close(open.id)
        state.connect(open.host)
    }
    // A clean exit, or a server that closed the session, keeps the tab when set to.
    val keptTab = status is SessionStatus.Closed &&
        (endKind == EndKind.EXITED || endKind == EndKind.CLOSED) && behaviour?.keepTab == true
    // "Keep the tab (Enter reconnects)".
    view.onEnterWhileClosed = if (keptTab) reconnectNow else null
    // "Close the tab": only a shell that exited cleanly (status 0) closes its tab.
    LaunchedEffect(status) {
        if (status is SessionStatus.Closed && endKind == EndKind.EXITED && behaviour?.keepTab == false) {
            state.sessions.closeByUser(open.id)
            state.leaveSession()
        }
    }
    // "Reconnect on its own" runs in the shared core (2, 4, 8, 16, 32, then
    // 60 s, ten tries in all, in this same view and scrollback); the banner
    // says which try is next. Closing the tab stops it.

    DisposableEffect(open) {
        view.session = open.session
        onDispose { view.session = null }
    }
    LaunchedEffect(revision) { view.refresh() }
    // The app's terminal theme, or the host's own (#112).
    val look by state.look.collectAsStateWithLifecycle()
    val dark = androidx.compose.foundation.isSystemInDarkTheme()
    LaunchedEffect(open, status, look, dark) {
        val session = open.session ?: return@LaunchedEffect
        session.setColors(state.core.termColors(look, dark, open.host.about.terminalTheme))
        view.refresh()
    }
    LaunchedEffect(modifiers) { view.modifiers = modifiers }
    LaunchedEffect(status) { if (status == SessionStatus.Connected) { view.showKeyboard(); keyboardShown = true } }
    // The device's own choice of keys (Settings > Keyboard).
    val keyRows by state.keyRows.collectAsStateWithLifecycle()
    LaunchedEffect(open, keyRows) { open.session?.setKeyRows(keyRows) }
    // Images shared to OpnTerm for this host: pasted once connected (#94).
    val shared by state.shared.collectAsStateWithLifecycle()
    LaunchedEffect(status, shared) {
        if (status == SessionStatus.Connected && shared?.hostId == open.host.id) state.takeShared(open)
    }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.PickMultipleVisualMedia()) { uris ->
        if (uris.isNotEmpty()) state.pasteUris(open, uris)
    }
    /** The clipboard's images (no text), if any. */
    fun clipboardImages(): List<Uri> {
        val clip = context.getSystemService(ClipboardManager::class.java).primaryClip ?: return emptyList()
        if (!clip.description.hasMimeType("image/*")) return emptyList()
        return (0 until clip.itemCount).mapNotNull { i -> clip.getItemAt(i).uri }
    }
    /** "Image" key: the clipboard's image, else one picked from the phone. */
    val pasteImage = {
        val clip = clipboardImages()
        if (clip.isNotEmpty()) {
            state.pasteUris(open, clip)
        } else {
            picker.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly))
        }
    }

    // The host's CPU, memory and root disk under its name (#115): asked
    // for while this terminal is on screen; Rust keeps the 3 s pace and
    // stops for a host that gives none.
    val hostStatsOn by state.hostStats.collectAsStateWithLifecycle()
    var hostStats by remember(open) { mutableStateOf<String?>(null) }
    LaunchedEffect(open, status, hostStatsOn) {
        hostStats = null
        val session = open.session
        if (!hostStatsOn || status != SessionStatus.Connected || session == null) return@LaunchedEffect
        while (true) {
            hostStats = withContext(Dispatchers.IO) { runCatching { session.hostStats() }.getOrNull() }
            delay(1_000)
        }
    }

    BackHandler {
        if (plusOpen) {
            plusOpen = false
            view.showKeyboard()
            keyboardShown = true
        } else {
            state.leaveSession()
        }
    }

    /** The clipboard's images, else its text, into the terminal. */
    val pasteClipboard: () -> Unit = {
        val images = clipboardImages()
        if (images.isNotEmpty()) {
            state.pasteUris(open, images)
        } else {
            val cm = context.getSystemService(ClipboardManager::class.java)
            cm.primaryClip?.getItemAt(0)?.coerceToText(context)?.toString()?.let { open.session?.paste(it) }
        }
    }
    val handler = remember(open, view) {
        KeyHandler(
            session = { open.session },
            view = view,
            modifiers = { modifiers },
            setModifiers = { modifiers = it },
            onPaste = pasteClipboard,
            onFind = { finding = true },
        )
    }
    // The page's keys; Fill sudo appears while a sudo prompt shows.
    fun keysOf(p: KeyPage) = open.session?.keyPage(p) ?: emptyList()
    val pageKeys = remember(revision, status, page, keyRows) { keysOf(page) }

    BoxWithConstraints(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background).safeDrawingPadding().imePadding()) {
        val short = keysOnly(maxHeight.value, plusOpen)
        Column(Modifier.fillMaxSize()) {
            // The terminal fills the screen: no title bar.
            Box(Modifier.weight(1f).fillMaxWidth()) {
                AndroidView(factory = { view }, modifier = Modifier.fillMaxSize().clipToBounds().testTag("terminal"))
                // Quick actions: small chips at the top right; one types its command and Enter.
                val quick = behaviour?.quickActions.orEmpty()
                if (quick.isNotEmpty() && status == SessionStatus.Connected) {
                    Row(
                        Modifier.align(Alignment.TopEnd).padding(top = 6.dp, end = 6.dp).widthIn(max = 260.dp).horizontalScroll(rememberScrollState()),
                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        quick.forEach { q ->
                            Surface(
                                Modifier.testTag("quick-action").clickable { open.session?.runQuickAction(q.command) },
                                shape = RoundedCornerShape(6.dp),
                                tonalElevation = 3.dp,
                            ) {
                                Text(q.label, Modifier.padding(horizontal = 8.dp, vertical = 3.dp), fontSize = 11.sp, maxLines = 1)
                            }
                        }
                    }
                }
                Box(Modifier.align(Alignment.TopEnd)) { SessionMenu(state, open, status, view, menu, { menu = it }, ::clipboardImages, pasteImage) }
                if (status == SessionStatus.Connecting && prompts.isEmpty()) {
                    Surface(
                        Modifier.align(Alignment.Center).padding(24.dp),
                        shape = RoundedCornerShape(14.dp),
                        tonalElevation = 6.dp,
                    ) {
                        Row(
                            Modifier.padding(horizontal = 20.dp, vertical = 16.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(14.dp),
                        ) {
                            CircularProgressIndicator(Modifier.size(22.dp), strokeWidth = 2.5.dp)
                            Column {
                                Text("Connecting to ${open.host.name}\u2026", fontWeight = FontWeight.Medium)
                                Text(
                                    open.host.address,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                        }
                    }
                }
                // A sudo prompt on the cursor line: fill the host's sudo password (#103).
                var sudoDone by remember(revision) { mutableStateOf(false) }
                val sudoOffer = remember(revision, status) { status == SessionStatus.Connected && open.session?.sudoOffer() == true }
                if (sudoOffer && !sudoDone) {
                    Surface(
                        Modifier.align(Alignment.BottomEnd).padding(12.dp),
                        shape = RoundedCornerShape(10.dp),
                        tonalElevation = 6.dp,
                    ) {
                        Row(Modifier.padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                            TextButton(onClick = { open.session?.fillSudo(); sudoDone = true }) { Text("Fill the sudo password") }
                            IconButton(onClick = { open.session?.dismissSudo(); sudoDone = true }) { Icon(Icons.Filled.Close, "Not now") }
                        }
                    }
                }
                if (status is SessionStatus.Closed && open.session?.atLimit() == true) {
                    LimitBanner(state, open, Modifier.align(Alignment.BottomCenter))
                } else if (status is SessionStatus.Closed) {
                    Surface(
                        Modifier.align(Alignment.BottomCenter).padding(12.dp),
                        shape = RoundedCornerShape(10.dp),
                        tonalElevation = 6.dp,
                    ) {
                        val closed = status as SessionStatus.Closed
                        val setup = remember(closed.reason) { winrmSetup(closed.reason) }
                        Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                                val text = when {
                                    keptTab -> sessionEndedKeepText()
                                    else -> closed.reason
                                }
                                Text(text, modifier = Modifier.widthIn(max = 220.dp))
                                Button(onClick = { reconnectNow() }) { Text("Reconnect") }
                            }
                            // A PowerShell host that has no HTTPS yet.
                            setup?.let { s ->
                                val context = LocalContext.current
                                Text(s.note, Modifier.widthIn(max = 340.dp), style = MaterialTheme.typography.bodySmall)
                                TextButton(onClick = {
                                    context.getSystemService(ClipboardManager::class.java)
                                        .setPrimaryClip(ClipData.newPlainText("Setup command", s.command))
                                }) { Text(s.copy) }
                            }
                        }
                    }
                }
            }
            if (!short) SessionBar(
                state, open,
                keyboardShown = keyboardShown,
                onToggleKeyboard = {
                    if (keyboardShown) view.hideKeyboard() else view.showKeyboard()
                    keyboardShown = !keyboardShown
                    if (keyboardShown) plusOpen = false
                },
                plusOpen = plusOpen,
                onTogglePlus = {
                    plusOpen = !plusOpen
                    // The panel takes the keyboard's place.
                    if (plusOpen) { view.hideKeyboard(); keyboardShown = false } else { view.showKeyboard(); keyboardShown = true }
                },
                onMenu = { menu = true },
            )
            if (plusOpen) {
                // At most 360dp, and half the room, so the terminal keeps room in landscape.
                BoxWithConstraints {
                    PlusPanel(state, open, ::keysOf, handler, Modifier.height(minOf(360.dp, maxHeight * 0.5f)))
                }
            } else {
                // The key row stays when the soft keyboard is hidden.
                KeyRow(page, pageKeys, handler) { page = nextKeyPage(page) }
            }
            if (!short) StatusBar(open, status, hostStats, grid)
        }
    }

    if (finding) FindDialog(open) { finding = false }
    prompts.firstOrNull()?.let { p -> PromptDialog(open, p) }
}

/** Too low for the bars (a phone on its side with the keyboard up): the terminal and the keys share what is left. */
internal fun keysOnly(heightDp: Float, plusOpen: Boolean): Boolean = heightDp < 280f && !plusOpen

/** The thin bar under the keys: protocol and host, what it is doing, the grid and encoding. */
@Composable
private fun StatusBar(open: OpenSession, status: SessionStatus, hostStats: String?, grid: Pair<Int, Int>?) {
    val note = when (val s = status) {
        SessionStatus.Connecting -> "Connecting\u2026"
        SessionStatus.Connected -> hostStats?.ifEmpty { null }
        is SessionStatus.Closed -> s.reason
    }
    Row(
        Modifier.fillMaxWidth().height(22.dp).background(MaterialTheme.colorScheme.surfaceVariant).padding(horizontal = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Text(
            "${open.host.protocol.uppercase()} \u00b7 ${open.host.name}",
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
        )
        Text(
            note ?: "",
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        grid?.let { (c, r) -> Text("$c\u00d7$r", style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
        Text("UTF-8", style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

/** The terminal's menu (long-press): paste, copy, share, Files, text size, reconnect and the ways to close. */
@Composable
private fun SessionMenu(
    state: AppState,
    open: OpenSession,
    status: SessionStatus,
    view: TerminalView,
    expanded: Boolean,
    setExpanded: (Boolean) -> Unit,
    clipboardImages: () -> List<Uri>,
    pasteImage: () -> Unit,
) {
    val context = LocalContext.current
    DropdownMenu(expanded = expanded, onDismissRequest = { setExpanded(false) }) {
        DropdownMenuItem(text = { Text("Paste") }, onClick = {
            setExpanded(false)
            val images = clipboardImages()
            if (images.isNotEmpty()) {
                state.pasteUris(open, images)
            } else {
                val cm = context.getSystemService(ClipboardManager::class.java)
                cm.primaryClip?.getItemAt(0)?.coerceToText(context)?.toString()?.let { open.session?.paste(it) }
            }
        })
        // The clipboard's image, else one picked from the phone (#94).
        DropdownMenuItem(text = { Text("Paste image") }, onClick = { setExpanded(false); pasteImage() })
        DropdownMenuItem(text = { Text("Copy all text") }, onClick = {
            setExpanded(false)
            val text = open.session?.allText() ?: ""
            context.getSystemService(ClipboardManager::class.java)
                .setPrimaryClip(ClipData.newPlainText("Terminal", text))
        })
        DropdownMenuItem(text = { Text("Share text\u2026") }, onClick = {
            setExpanded(false)
            val text = open.session?.allText() ?: ""
            context.startActivity(
                Intent.createChooser(Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, text), null),
            )
        })
        if (open.host.protocol.equals("ssh", ignoreCase = true) && status == SessionStatus.Connected) {
            DropdownMenuItem(text = { Text("Files") }, onClick = {
                setExpanded(false)
                state.openFilesOf(open, fromTools = false)
            })
        }
        DropdownMenuItem(text = { Text("Bigger text") }, onClick = { setExpanded(false); view.zoom(1) })
        DropdownMenuItem(text = { Text("Smaller text") }, onClick = { setExpanded(false); view.zoom(-1) })
        if (status is SessionStatus.Closed) {
            DropdownMenuItem(text = { Text("Reconnect") }, onClick = {
                setExpanded(false)
                state.sessions.close(open.id)
                state.connect(open.host)
            })
        }
        if (open.session?.onServer() == true) {
            // As set (#116), or chosen for this one.
            DropdownMenuItem(text = { Text("Close") }, onClick = {
                setExpanded(false)
                state.sessions.closeByUser(open.id)
                state.leaveSession()
            })
            DropdownMenuItem(text = { Text("Close and end session") }, onClick = {
                setExpanded(false)
                state.sessions.closeByUser(open.id, end = true)
                state.leaveSession()
            })
            DropdownMenuItem(text = { Text("Close, keep running") }, onClick = {
                setExpanded(false)
                state.sessions.closeByUser(open.id, end = false)
                state.leaveSession()
            })
        } else {
            DropdownMenuItem(text = { Text("Disconnect") }, onClick = {
                setExpanded(false)
                state.sessions.closeByUser(open.id)
                state.leaveSession()
            })
        }
    }
}

/** Find (key row): the scrollback's lines that contain the text, newest first; a tap copies one. */
@Composable
private fun FindDialog(open: OpenSession, onDismiss: () -> Unit) {
    val context = LocalContext.current
    var query by remember { mutableStateOf("") }
    val lines = remember { open.session?.allText()?.lines() ?: emptyList() }
    val found = remember(query) {
        if (query.isBlank()) emptyList() else lines.asReversed().filter { it.contains(query.trim(), ignoreCase = true) }.take(100)
    }
    FormDialog(
        onDismissRequest = onDismiss,
        title = { Text("Find in the scrollback") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(query, { query = it }, singleLine = true, label = { Text("Find") }, modifier = Modifier.fillMaxWidth())
                if (query.isNotBlank()) {
                    Text(
                        if (found.isEmpty()) "No match." else "${found.size} line" + (if (found.size == 1) "" else "s") + ". Tap one to copy it.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                androidx.compose.foundation.lazy.LazyColumn(Modifier.height(240.dp)) {
                    items(found.size) { i ->
                        Text(
                            found[i],
                            fontFamily = FontFamily.Monospace,
                            fontSize = 12.sp,
                            maxLines = 2,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.fillMaxWidth().clickable {
                                context.getSystemService(ClipboardManager::class.java)
                                    .setPrimaryClip(ClipData.newPlainText("Terminal", found[i]))
                                onDismiss()
                            }.padding(vertical = 6.dp),
                        )
                    }
                }
            }
        },
        confirmButton = { TextButton(onClick = onDismiss) { Text("Close") } },
    )
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun PromptDialog(open: OpenSession, prompt: Prompt) {
    val session = open.session ?: return
    when (prompt) {
        is Prompt.HostKey -> {
            val changed = prompt.otherKeyTypes.isNotEmpty()
            val cert = remember(prompt.id) { certificateWords(prompt.host, prompt.port, prompt.algorithm, prompt.fingerprint) }
            AlertDialog(
                onDismissRequest = {},
                title = { Text(cert?.title ?: if (changed) "Warning: the host's key type changed" else "New host") },
                text = {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(
                            cert?.text ?: if (changed) {
                                "${prompt.host} used to show a ${prompt.otherKeyTypes.joinToString()} key and now shows ${prompt.algorithm}. " +
                                    "That can mean someone is intercepting the connection. Only trust it if you know the server changed."
                            } else {
                                "First connection to ${prompt.host}:${prompt.port}. Check that this fingerprint is the server's:"
                            },
                        )
                        Text(cert?.digits ?: "${prompt.algorithm}\n${prompt.fingerprint}", fontFamily = FontFamily.Monospace, fontSize = 13.sp)
                        cert?.let { Text(it.note) }
                    }
                },
                confirmButton = {
                    TextButton(onClick = { session.answerHostKey(prompt.id, true); open.answered(prompt) }) { Text("Trust and connect") }
                },
                dismissButton = {
                    TextButton(onClick = { session.answerHostKey(prompt.id, false); open.answered(prompt) }) { Text("Cancel") }
                },
            )
        }
        is Prompt.Credentials -> {
            var user by remember(prompt.id) { mutableStateOf(prompt.username ?: "") }
            var password by remember(prompt.id) { mutableStateOf("") }
            var save by remember(prompt.id) { mutableStateOf(prompt.save.firstOrNull { it.start }?.key ?: "nothing") }
            FormDialog(
                onDismissRequest = {},
                title = { Text("Sign in to ${open.host.name}") },
                text = {
                    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                        OutlinedTextField(user, { user = it }, label = { Text("Username") }, singleLine = true)
                        PasswordField(password, "Password", { password = it }) {
                            session.answerCredentials(prompt.id, user, password, save); open.answered(prompt)
                        }
                        if (prompt.save.isNotEmpty()) {
                            Text("Save this login for", style = MaterialTheme.typography.labelMedium)
                            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                prompt.save.forEach { c ->
                                    FilterChip(selected = save == c.key, onClick = { save = c.key }, label = { Text(c.label) })
                                }
                            }
                        }
                    }
                },
                confirmButton = {
                    TextButton(onClick = { session.answerCredentials(prompt.id, user, password, save); open.answered(prompt) }) { Text("Connect") }
                },
                dismissButton = {
                    TextButton(onClick = { session.cancelPrompt(prompt.id); open.answered(prompt) }) { Text("Cancel") }
                },
            )
        }
        is Prompt.KeyboardInteractive -> {
            val answers = remember(prompt.id) { prompt.fields.map { mutableStateOf("") } }
            FormDialog(
                onDismissRequest = {},
                title = { Text(prompt.name.ifBlank { open.host.name }) },
                text = {
                    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                        if (prompt.instructions.isNotBlank()) Text(prompt.instructions)
                        prompt.fields.forEachIndexed { i, f ->
                            if (f.echo) {
                                OutlinedTextField(answers[i].value, { answers[i].value = it }, label = { Text(f.label.trim()) }, singleLine = true)
                            } else {
                                PasswordField(answers[i].value, f.label.trim(), { answers[i].value = it })
                            }
                        }
                    }
                },
                confirmButton = {
                    TextButton(onClick = {
                        session.answerKeyboardInteractive(prompt.id, answers.map { it.value }); open.answered(prompt)
                    }) { Text("Continue") }
                },
                dismissButton = {
                    TextButton(onClick = { session.cancelPrompt(prompt.id); open.answered(prompt) }) { Text("Cancel") }
                },
            )
        }
    }
}
