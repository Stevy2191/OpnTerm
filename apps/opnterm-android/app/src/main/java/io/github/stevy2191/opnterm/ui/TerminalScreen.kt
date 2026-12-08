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
import androidx.compose.foundation.layout.Column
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
import uniffi.opnterm_mobile.KeyCode
import uniffi.opnterm_mobile.Prompt

@Composable
fun TerminalScreen(state: AppState, open: OpenSession) {
    val context = LocalContext.current
    val status by open.status.collectAsStateWithLifecycle()
    val prompts by open.prompts.collectAsStateWithLifecycle()
    val revision by open.screenRevision.collectAsStateWithLifecycle()
    var modifiers by remember { mutableStateOf(Modifiers.NONE) }
    var menu by remember { mutableStateOf(false) }
    var snippetsOpen by remember { mutableStateOf(false) }
    val view = remember {
        TerminalView(context).apply {
            onModifiersUsed = { modifiers = Modifiers.NONE }
        }
    }
    view.onLongPress = { menu = true }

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
    LaunchedEffect(status) { if (status == SessionStatus.Connected) view.showKeyboard() }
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

    BackHandler { state.go(Screen.Home) }

    Column(Modifier.fillMaxSize().background(Color(0xFF15171C)).safeDrawingPadding().imePadding()) {
        // Title bar
        Row(Modifier.fillMaxWidth().height(44.dp), verticalAlignment = Alignment.CenterVertically) {
            IconButton(onClick = { state.go(Screen.Home) }) {
                Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back")
            }
            HostAvatar(open.host.name, 30.dp)
            Spacer(Modifier.width(10.dp))
            Column(Modifier.weight(1f)) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text(open.host.name, maxLines = 1, overflow = TextOverflow.Ellipsis, fontWeight = FontWeight.Medium, modifier = Modifier.weight(1f, fill = false))
                    StatusDot(
                        when (status) {
                            SessionStatus.Connected -> Connected
                            SessionStatus.Connecting -> Connecting
                            is SessionStatus.Closed -> ClosedGrey
                        },
                        8.dp,
                    )
                }
                val sub = when (val s = status) {
                    SessionStatus.Connecting -> "Connecting…"
                    // Runs on the server: it keeps going while the phone sleeps.
                    SessionStatus.Connected -> listOfNotNull(
                        if (open.session?.onServer() == true) "On the server" else null,
                        hostStats,
                    ).joinToString(" \u00b7 ").ifEmpty { null }
                    is SessionStatus.Closed -> s.reason
                }
                sub?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1) }
            }
            IconButton(onClick = { snippetsOpen = true }) { Icon(Icons.Filled.Code, "Snippets") }
            Box {
                IconButton(onClick = { menu = true }) { Icon(Icons.Filled.MoreVert, "More") }
                DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                    DropdownMenuItem(text = { Text("Paste") }, onClick = {
                        menu = false
                        val images = clipboardImages()
                        if (images.isNotEmpty()) {
                            state.pasteUris(open, images)
                        } else {
                            val cm = context.getSystemService(ClipboardManager::class.java)
                            cm.primaryClip?.getItemAt(0)?.coerceToText(context)?.toString()?.let { open.session?.paste(it) }
                        }
                    })
                    DropdownMenuItem(text = { Text("Copy all text") }, onClick = {
                        menu = false
                        val text = open.session?.allText() ?: ""
                        context.getSystemService(ClipboardManager::class.java)
                            .setPrimaryClip(ClipData.newPlainText("Terminal", text))
                    })
                    DropdownMenuItem(text = { Text("Share text…") }, onClick = {
                        menu = false
                        val text = open.session?.allText() ?: ""
                        context.startActivity(
                            Intent.createChooser(Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, text), null),
                        )
                    })
                    if (open.host.protocol.equals("ssh", ignoreCase = true) && status == SessionStatus.Connected) {
                        DropdownMenuItem(text = { Text("Files") }, onClick = {
                            menu = false
                            state.go(Screen.Files(open.id, fromTools = false))
                        })
                    }
                    DropdownMenuItem(text = { Text("Bigger text") }, onClick = { menu = false; view.zoom(1) })
                    DropdownMenuItem(text = { Text("Smaller text") }, onClick = { menu = false; view.zoom(-1) })
                    if (status is SessionStatus.Closed) {
                        DropdownMenuItem(text = { Text("Reconnect") }, onClick = {
                            menu = false
                            state.sessions.close(open.id)
                            state.connect(open.host)
                        })
                    }
                    if (open.session?.onServer() == true) {
                        // As set (#116), or chosen for this one.
                        DropdownMenuItem(text = { Text("Close") }, onClick = {
                            menu = false
                            state.sessions.closeByUser(open.id)
                            state.go(Screen.Home)
                        })
                        DropdownMenuItem(text = { Text("Close and end session") }, onClick = {
                            menu = false
                            state.sessions.closeByUser(open.id, end = true)
                            state.go(Screen.Home)
                        })
                        DropdownMenuItem(text = { Text("Close, keep running") }, onClick = {
                            menu = false
                            state.sessions.closeByUser(open.id, end = false)
                            state.go(Screen.Home)
                        })
                    } else {
                        DropdownMenuItem(text = { Text("Disconnect") }, onClick = {
                            menu = false
                            state.sessions.closeByUser(open.id)
                            state.go(Screen.Home)
                        })
                    }
                }
            }
        }
        // Terminal
        Box(Modifier.weight(1f).fillMaxWidth()) {
            AndroidView(factory = { view }, modifier = Modifier.fillMaxSize().clipToBounds())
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
            SnippetsPanel(state, open, visible = snippetsOpen) {
                snippetsOpen = false
                view.showKeyboard()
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
                    Row(Modifier.padding(12.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        Text((status as SessionStatus.Closed).reason, modifier = Modifier.widthIn(max = 220.dp))
                        Button(onClick = {
                            state.sessions.close(open.id)
                            state.connect(open.host)
                        }) { Text("Reconnect") }
                    }
                }
            }
        }
        ExtraKeys(view, modifiers, onImage = pasteImage) { modifiers = it }
    }

    prompts.firstOrNull()?.let { p -> PromptDialog(open, p) }

}

/** Esc, Ctrl, Alt, Tab, arrows and symbols that soft keyboards hide. */
@Composable
private fun ExtraKeys(view: TerminalView, modifiers: Modifiers, onImage: () -> Unit, setModifiers: (Modifiers) -> Unit) {
    @Composable
    fun KeyButton(label: String, active: Boolean = false, onClick: () -> Unit) {
        Box(
            Modifier
                .padding(2.dp)
                .background(
                    if (active) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.surfaceVariant,
                    RoundedCornerShape(6.dp),
                )
                .clickable(onClick = onClick)
                .widthIn(min = 42.dp)
                .height(40.dp)
                .padding(horizontal = 10.dp),
            contentAlignment = Alignment.Center,
        ) {
            Text(
                label,
                fontFamily = FontFamily.Monospace,
                fontSize = 14.sp,
                color = if (active) MaterialTheme.colorScheme.onPrimary else MaterialTheme.colorScheme.onSurface,
            )
        }
    }
    Row(
        Modifier
            .fillMaxWidth()
            .background(MaterialTheme.colorScheme.surface)
            .horizontalScroll(rememberScrollState())
            .padding(horizontal = 4.dp, vertical = 2.dp),
    ) {
        KeyButton("Esc") { view.key(KeyCode.Escape) }
        KeyButton("Ctrl", active = modifiers.ctrl) {
            setModifiers(modifiers.copy(ctrl = !modifiers.ctrl))
        }
        KeyButton("Alt", active = modifiers.alt) {
            setModifiers(modifiers.copy(alt = !modifiers.alt))
        }
        KeyButton("Tab") { view.key(KeyCode.Tab) }
        KeyButton("←") { view.key(KeyCode.Left) }
        KeyButton("↑") { view.key(KeyCode.Up) }
        KeyButton("↓") { view.key(KeyCode.Down) }
        KeyButton("→") { view.key(KeyCode.Right) }
        for (c in listOf("|", "~", "/", "-", ":")) KeyButton(c) { view.typeText(c) }
        KeyButton("Home") { view.key(KeyCode.Home) }
        KeyButton("End") { view.key(KeyCode.End) }
        KeyButton("PgUp") { view.key(KeyCode.PageUp) }
        KeyButton("PgDn") { view.key(KeyCode.PageDown) }
        // Pastes the clipboard's image, or one picked from the phone (#94).
        KeyButton("Image") { onImage() }
    }
}

@Composable
internal fun PromptDialog(open: OpenSession, prompt: Prompt) {
    val session = open.session ?: return
    when (prompt) {
        is Prompt.HostKey -> {
            val changed = prompt.otherKeyTypes.isNotEmpty()
            AlertDialog(
                onDismissRequest = {},
                title = { Text(if (changed) "Warning: the host's key type changed" else "New host") },
                text = {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(
                            if (changed) {
                                "${prompt.host} used to show a ${prompt.otherKeyTypes.joinToString()} key and now shows ${prompt.algorithm}. " +
                                    "That can mean someone is intercepting the connection. Only trust it if you know the server changed."
                            } else {
                                "First connection to ${prompt.host}:${prompt.port}. Check that this fingerprint is the server's:"
                            },
                        )
                        Text("${prompt.algorithm}\n${prompt.fingerprint}", fontFamily = FontFamily.Monospace, fontSize = 13.sp)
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
            AlertDialog(
                onDismissRequest = {},
                title = { Text("Sign in to ${open.host.name}") },
                text = {
                    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                        OutlinedTextField(user, { user = it }, label = { Text("Username") }, singleLine = true)
                        PasswordField(password, "Password", { password = it }) {
                            session.answerCredentials(prompt.id, user, password); open.answered(prompt)
                        }
                    }
                },
                confirmButton = {
                    TextButton(onClick = { session.answerCredentials(prompt.id, user, password); open.answered(prompt) }) { Text("Connect") }
                },
                dismissButton = {
                    TextButton(onClick = { session.cancelPrompt(prompt.id); open.answered(prompt) }) { Text("Cancel") }
                },
            )
        }
        is Prompt.KeyboardInteractive -> {
            val answers = remember(prompt.id) { prompt.fields.map { mutableStateOf("") } }
            AlertDialog(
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
