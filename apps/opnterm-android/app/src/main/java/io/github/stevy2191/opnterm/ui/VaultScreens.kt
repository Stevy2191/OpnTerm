// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.activity.compose.BackHandler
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
import io.github.stevy2191.opnterm.Screen
import io.github.stevy2191.opnterm.security.BiometricVault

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
fun PasswordField(value: String, label: String, onChange: (String) -> Unit, onDone: (() -> Unit)? = null) {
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
        modifier = Modifier.fillMaxWidth(),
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

@Composable
fun UnlockScreen(state: AppState, activity: FragmentActivity) {
    var password by rememberSaveable { mutableStateOf("") }
    var recovery by rememberSaveable { mutableStateOf(false) }
    var key by rememberSaveable { mutableStateOf("") }
    val busy by state.busy.collectAsStateWithLifecycle()
    val bio = state.biometric

    fun biometricUnlock() {
        bio.unlock(activity) { result ->
            result.onSuccess { state.unlock(it) {} }
                .onFailure { if (it !is BiometricVault.Cancelled) state.showError(it.message ?: "Fingerprint unlock failed") }
        }
    }

    // Offer the fingerprint straight away when it's on.
    LaunchedEffect(Unit) {
        if (bio.enabled && bio.available()) biometricUnlock()
    }

    Centered {
        Title("Unlock OpnTerm")
        if (!recovery) {
            PasswordField(password, "Master password", { password = it }) { unlockWithPassword(state, password, activity) }
            Button(
                onClick = { unlockWithPassword(state, password, activity) },
                enabled = !busy && password.isNotEmpty(),
                modifier = Modifier.fillMaxWidth(),
            ) { Text("Unlock") }
            if (bio.enabled && bio.available()) {
                OutlinedButton(onClick = { biometricUnlock() }, modifier = Modifier.fillMaxWidth()) {
                    Icon(Icons.Filled.Fingerprint, contentDescription = null)
                    Spacer(Modifier.height(0.dp).padding(4.dp))
                    Text("Use fingerprint")
                }
            }
            TextButton(onClick = { recovery = true }) { Text("Use recovery key") }
        } else {
            OutlinedTextField(
                value = key,
                onValueChange = { key = it },
                label = { Text("Recovery key") },
                modifier = Modifier.fillMaxWidth(),
                minLines = 2,
            )
            Button(
                onClick = { state.unlockWithRecovery(key) },
                enabled = !busy && key.isNotBlank(),
                modifier = Modifier.fillMaxWidth(),
            ) { Text("Unlock") }
            TextButton(onClick = { recovery = false }) { Text("Use master password") }
        }
        ErrorAndBusyColumn(state)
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
