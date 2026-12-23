// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.runtime.remember
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Fingerprint
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.edit
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import io.github.stevy2191.opnterm.HAND_OVER_MEANS
import io.github.stevy2191.opnterm.Screen
import io.github.stevy2191.opnterm.security.BiometricVault
import io.github.stevy2191.opnterm.WENT_BACK_NO
import io.github.stevy2191.opnterm.WENT_BACK_TITLE
import io.github.stevy2191.opnterm.WENT_BACK_YES
import uniffi.opnterm_mobile.WorkspaceInfo

@Composable
private fun Centered(content: @Composable () -> Unit) {
    Column(
        Modifier
            .fillMaxSize()
            .safeDrawingPadding()
            .imePadding()
            .verticalScroll(rememberScrollState())
            .padding(24.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center,
    ) {
        Column(Modifier.widthIn(max = 420.dp).fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(14.dp)) {
            content()
        }
    }
}

@Composable
private fun Title(text: String, sub: String? = null) {
    Text(text, style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.SemiBold)
    if (sub != null) Text(sub, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

@Composable
fun PasswordField(value: String, label: String, onChange: (String) -> Unit, modifier: Modifier = Modifier, onDone: (() -> Unit)? = null) {
    OutlinedTextField(
        value = value,
        onValueChange = onChange,
        label = { Text(label) },
        singleLine = true,
        visualTransformation = PasswordVisualTransformation(),
        keyboardOptions = KeyboardOptions(
            keyboardType = KeyboardType.Password,
            imeAction = if (onDone != null) ImeAction.Done else ImeAction.Next,
        ),
        keyboardActions = KeyboardActions(onDone = { onDone?.invoke() }),
        modifier = modifier.fillMaxWidth(),
    )
}

@Composable
fun SetupScreen(state: AppState) {
    var password by rememberSaveable { mutableStateOf("") }
    var confirm by rememberSaveable { mutableStateOf("") }
    Centered {
        Title("Welcome to OpnTerm", "Choose a master password. It encrypts your hosts and passwords on this phone.")
        PasswordField(password, "Master password", { password = it })
        PasswordField(confirm, "Repeat it", { confirm = it }) { state.createVault(password, confirm) }
        Text(
            "There is no way to recover it without the recovery key you'll see next.",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        val busy by state.busy.collectAsStateWithLifecycle()
        Button(
            onClick = { state.createVault(password, confirm) },
            enabled = !busy && password.isNotEmpty(),
            modifier = Modifier.fillMaxWidth(),
        ) { Text("Create vault") }
        ErrorAndBusyColumn(state)
    }
}

@Composable
internal fun ErrorAndBusyColumn(state: AppState) {
    val error by state.error.collectAsStateWithLifecycle()
    val busy by state.busy.collectAsStateWithLifecycle()
    error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
    if (busy) CircularProgressIndicator()
}

@Composable
fun RecoveryScreen(state: AppState, screen: Screen.Recovery, activity: FragmentActivity) {
    val context = LocalContext.current
    var saved by rememberSaveable { mutableStateOf(false) }
    BackHandler {} // must be acknowledged
    Centered {
        Title("Your recovery key", "It unlocks the vault if you forget the master password. Save it somewhere safe, like a password manager.")
        Card {
            Text(
                screen.recoveryKey,
                fontFamily = FontFamily.Monospace,
                fontSize = 15.sp,
                modifier = Modifier.padding(16.dp),
            )
        }
        OutlinedButton(onClick = {
            val cm = context.getSystemService(ClipboardManager::class.java)
            cm.setPrimaryClip(ClipData.newPlainText("OpnTerm recovery key", screen.recoveryKey).apply {
                description.extras = android.os.PersistableBundle().apply {
                    putBoolean("android.content.extra.IS_SENSITIVE", true)
                }
            })
            saved = true
        }, modifier = Modifier.fillMaxWidth()) { Text("Copy") }
        TextButton(onClick = { saved = true }) { Text("I've written it down") }
        Button(
            onClick = {
                if (state.biometric.available()) {
                    state.biometric.enable(activity, screen.password) { state.go(Screen.Hosts) }
                } else {
                    state.go(Screen.Hosts)
                }
            },
            enabled = saved,
            modifier = Modifier.fillMaxWidth(),
        ) { Text("Continue") }
        if (state.biometric.available()) {
            Text(
                "Next you can turn on fingerprint unlock.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

/**
 * The lock screen: "<workspace> is locked", the fingerprint first when it
 * is on ("Touch the sensor", offered straight away once), then the master
 * password. With no fingerprint (off, or none enrolled) the password field
 * has the focus and the sensor is not shown; a cancelled prompt leaves the
 * password as it was. Switch workspace lists the workspaces on this phone.
 */
@Composable
fun UnlockScreen(state: AppState, activity: FragmentActivity) {
    var password by rememberSaveable { mutableStateOf("") }
    var recovery by rememberSaveable { mutableStateOf(false) }
    var key by rememberSaveable { mutableStateOf("") }
    val busy by state.busy.collectAsStateWithLifecycle()
    val pick by state.workspacePick.collectAsStateWithLifecycle()
    val bio = state.biometric
    val sensor = bio.enabled && bio.available()
    val phone = remember { runCatching { state.core.phoneWorkspaces() }.getOrDefault(emptyList()) }
    val shown = phone.firstOrNull { it.id == pick } ?: phone.firstOrNull()
    val focus = remember { FocusRequester() }

    fun biometricUnlock() {
        bio.unlock(activity) { result ->
            result.onSuccess { state.unlock(it) {} }
                .onFailure { if (it !is BiometricVault.Cancelled) state.showError(it.message ?: "Fingerprint unlock failed") }
        }
    }

    // Offer the fingerprint straight away when it's on; otherwise the
    // password field is where to type.
    LaunchedEffect(Unit) {
        if (sensor) biometricUnlock() else if (!recovery) runCatching { focus.requestFocus() }
    }

    UnlockContent(
        workspaceName = shown?.name ?: "OpnTerm",
        sensor = sensor,
        password = password,
        onPassword = { password = it },
        recovery = recovery,
        recoveryKey = key,
        onRecoveryKey = { key = it },
        busy = busy,
        phone = phone,
        shownId = shown?.id,
        focus = focus,
        onTouch = { biometricUnlock() },
        onUnlockPassword = { unlockWithPassword(state, password, activity) },
        onUnlockRecovery = { state.unlockWithRecovery(key) },
        onToggleRecovery = { recovery = !recovery },
        onPickWorkspace = { state.setWorkspacePick(it) },
        footer = { ErrorAndBusyColumn(state) },
    )
}

/** The lock screen's layout, from plain values (so it can be previewed). */
@Composable
internal fun UnlockContent(
    workspaceName: String,
    sensor: Boolean,
    password: String,
    onPassword: (String) -> Unit,
    recovery: Boolean,
    recoveryKey: String,
    onRecoveryKey: (String) -> Unit,
    busy: Boolean,
    phone: List<WorkspaceInfo>,
    shownId: String?,
    focus: FocusRequester,
    onTouch: () -> Unit,
    onUnlockPassword: () -> Unit,
    onUnlockRecovery: () -> Unit,
    onToggleRecovery: () -> Unit,
    onPickWorkspace: (String) -> Unit,
    footer: @Composable () -> Unit,
) {
    Centered {
        Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(14.dp)) {
            Icon(Icons.Filled.Lock, contentDescription = null, modifier = Modifier.size(44.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
            Text(
                "$workspaceName is locked",
                style = MaterialTheme.typography.titleLarge,
                fontWeight = FontWeight.SemiBold,
                textAlign = TextAlign.Center,
                modifier = Modifier.testTag("locked-title"),
            )
            Text(
                "Unlock to see your hosts and sessions. Sessions on your server keep running.",
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = TextAlign.Center,
            )
        }
        if (!recovery) {
            if (sensor) {
                Column(Modifier.fillMaxWidth().padding(top = 8.dp), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Box(
                        Modifier
                            .size(84.dp)
                            .clip(CircleShape)
                            .background(MaterialTheme.colorScheme.primary.copy(alpha = 0.13f))
                            .border(1.dp, MaterialTheme.colorScheme.primary, CircleShape)
                            .clickable(onClickLabel = "Unlock with fingerprint") { onTouch() }
                            .testTag("fingerprint"),
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(Icons.Filled.Fingerprint, contentDescription = "Unlock with fingerprint", modifier = Modifier.size(40.dp), tint = MaterialTheme.colorScheme.primary)
                    }
                    Text("Touch the sensor")
                }
            }
            PasswordField(
                password,
                if (sensor) "Or type your master password" else "Master password",
                onPassword,
                modifier = Modifier.focusRequester(focus),
            ) { onUnlockPassword() }
            Button(
                onClick = onUnlockPassword,
                enabled = !busy && password.isNotEmpty(),
                modifier = Modifier.fillMaxWidth(),
            ) { Text("Unlock") }
        } else {
            OutlinedTextField(
                value = recoveryKey,
                onValueChange = onRecoveryKey,
                label = { Text("Recovery key") },
                modifier = Modifier.fillMaxWidth(),
                minLines = 2,
            )
            Button(
                onClick = onUnlockRecovery,
                enabled = !busy && recoveryKey.isNotBlank(),
                modifier = Modifier.fillMaxWidth(),
            ) { Text("Unlock") }
        }
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.Center, verticalAlignment = Alignment.CenterVertically) {
            TextButton(onClick = onToggleRecovery) { Text(if (recovery) "Use master password" else "Use recovery key") }
            Box {
                var menu by remember { mutableStateOf(false) }
                TextButton(onClick = { menu = true }) { Text("Switch workspace") }
                DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                    phone.forEach { w ->
                        DropdownMenuItem(
                            text = { Text(w.name + (w.server?.let { " \u00b7 $it" } ?: "")) },
                            leadingIcon = { if (w.id == shownId) Icon(Icons.Filled.Check, "Shown") else Spacer(Modifier.size(24.dp)) },
                            onClick = { menu = false; onPickWorkspace(w.id) },
                        )
                    }
                }
            }
        }
        footer()
    }
}

/**
 * Unlocks; once the password has proved right, offers fingerprint unlock
 * for next time (only once).
 */
private fun unlockWithPassword(state: AppState, password: String, activity: FragmentActivity) {
    if (password.isEmpty()) return
    state.unlock(password) {
        val prefs = activity.getSharedPreferences("ui", Context.MODE_PRIVATE)
        if (!state.biometric.enabled && state.biometric.available() && !prefs.getBoolean("asked_biometric", false)) {
            prefs.edit { putBoolean("asked_biometric", true) }
            state.biometric.enable(activity, password) {}
        }
    }
}

/** A server was put back to before an update: take its data here too? */
@Composable
fun WentBackDialog(state: AppState) {
    val prompt by state.wentBack.text.collectAsStateWithLifecycle()
    val text = prompt ?: return
    AlertDialog(
        // Only the buttons answer: a stray tap or Back must not.
        onDismissRequest = {},
        title = { Text(WENT_BACK_TITLE) },
        text = { Text(text) },
        confirmButton = {
            TextButton(onClick = { state.answerWentBack(true) }, modifier = Modifier.testTag("went-back-yes")) { Text(WENT_BACK_YES) }
        },
        dismissButton = {
            TextButton(onClick = { state.answerWentBack(false) }, modifier = Modifier.testTag("went-back-no")) { Text(WENT_BACK_NO) }
        },
        modifier = Modifier.testTag("went-back"),
    )
}

/** Hand the account's workspaces to its server (#131)? The app works meanwhile. */
@Composable
fun HandOverDialog(state: AppState) {
    val prompt by state.handOver.handOverPrompt.collectAsStateWithLifecycle()
    val text = prompt ?: return
    AlertDialog(
        // Only the buttons answer: a stray tap or Back must not.
        onDismissRequest = {},
        text = { Text("$text\n\n$HAND_OVER_MEANS") },
        confirmButton = {
            TextButton(onClick = { state.answerHandOver(true) }, modifier = Modifier.testTag("hand-over-yes")) { Text("Hand over") }
        },
        dismissButton = {
            TextButton(onClick = { state.answerHandOver(false) }, modifier = Modifier.testTag("hand-over-no")) { Text("Not now") }
        },
        modifier = Modifier.testTag("hand-over"),
    )
}
