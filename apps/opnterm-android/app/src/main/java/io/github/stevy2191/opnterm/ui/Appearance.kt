// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Check
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import uniffi.opnterm_mobile.ThemeChoice
import uniffi.opnterm_mobile.accentSwatches
import uniffi.opnterm_mobile.cleanAccent
import uniffi.opnterm_mobile.themeCredits

/** The look's name for a Settings row: "Nord" or "Match system". */
fun lookLabel(state: AppState): String {
    val look = state.look.value
    if (look.theme == "system") return "Match system"
    return state.core.lookChoices().firstOrNull { it.key == look.theme }?.name ?: look.theme
}

/**
 * Appearance (#112): skin or colour theme, the pair "Match system" uses,
 * the accent colour, the terminal theme, and whether the phone keeps its
 * own look or follows the account's.
 */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
fun AppearanceDialog(state: AppState, onDismiss: () -> Unit) {
    val look by state.look.collectAsStateWithLifecycle()
    val own by state.ownLook.collectAsStateWithLifecycle()
    val servers by state.servers.collectAsStateWithLifecycle()
    // Imported skins arrive with a sync.
    val choices = remember(servers) { state.core.lookChoices() }
    val swatches = remember { accentSwatches() }
    var hex by remember { mutableStateOf(look.accent ?: "") }
    Dialog(onDismissRequest = onDismiss, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Scaffold(
            topBar = {
                TopAppBar(
                    title = { Text("Appearance") },
                    navigationIcon = {
                        IconButton(onClick = onDismiss) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") }
                    },
                )
            },
        ) { pad ->
            Column(
                Modifier.fillMaxSize().padding(pad).verticalScroll(rememberScrollState()).padding(horizontal = 16.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Heading("Theme")
                ThemeRow("Match system", "Light or dark with the phone", look.theme == "system", null) {
                    state.setLook(look.copy(theme = "system"))
                }
                for (kind in listOf("theme" to "Colour themes", "skin" to "Skins", "imported" to "Imported skins")) {
                    val list = choices.filter { it.kind == kind.first }
                    if (list.isEmpty()) continue
                    Text(kind.second, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    for (c in list) {
                        ThemeRow(c.name, null, look.theme == c.key, c) { state.setLook(look.copy(theme = c.key)) }
                    }
                }
                if (look.theme == "system") {
                    HorizontalDivider()
                    Heading("Match system")
                    Text("In light mode", style = MaterialTheme.typography.labelMedium)
                    Picker(nameOf(choices, look.light), choices.map { it.name to it.key }) { state.setLook(look.copy(light = it)) }
                    Text("In dark mode", style = MaterialTheme.typography.labelMedium)
                    Picker(nameOf(choices, look.dark), choices.map { it.name to it.key }) { state.setLook(look.copy(dark = it)) }
                }
                HorizontalDivider()
                Heading("Accent colour")
                FlowRow(horizontalArrangement = Arrangement.spacedBy(10.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Dot(MaterialTheme.colorScheme.surfaceVariant, look.accent == null, "Theme default") {
                        hex = ""
                        state.setLook(look.copy(accent = null))
                    }
                    for (s in swatches) {
                        Dot(argb(s.argb), look.accent == s.hex, s.name) {
                            hex = s.hex
                            state.setLook(look.copy(accent = s.hex))
                        }
                    }
                }
                OutlinedTextField(
                    hex,
                    {
                        hex = it
                        cleanAccent(it)?.let { a -> state.setLook(look.copy(accent = a)) }
                    },
                    label = { Text("Hex colour") },
                    placeholder = { Text("#3d7fe0") },
                    singleLine = true,
                    isError = hex.isNotBlank() && cleanAccent(hex) == null,
                    textStyle = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
                    modifier = Modifier.fillMaxWidth(),
                )
                Text(
                    "Buttons, links and selections. Text on the accent turns black or white to stay readable.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                HorizontalDivider()
                Heading("Terminal")
                Text("Terminal theme", style = MaterialTheme.typography.labelMedium)
                Picker(
                    look.terminal?.let { nameOf(choices, it) } ?: "Same as the theme",
                    listOf("Same as the theme" to "") + choices.map { it.name to it.key },
                ) { state.setLook(look.copy(terminal = it.ifEmpty { null })) }
                Text(
                    "A host can have its own, in its About.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                HorizontalDivider()
                ListItem(
                    headlineContent = { Text("Keep this look on this phone") },
                    supportingContent = {
                        Text(
                            if (servers.isEmpty()) "With a server linked, the look follows your account on every device."
                            else "Off: the look follows your account on every device.",
                        )
                    },
                    trailingContent = { Switch(checked = own, onCheckedChange = { state.setOwnLook(it) }) },
                    modifier = Modifier.clickable { state.setOwnLook(!own) },
                )
                Box(Modifier.height(24.dp))
            }
        }
    }
}

/** The colour themes' authors and licences, for About. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ThemeCreditsDialog(onDismiss: () -> Unit) {
    androidx.compose.material3.AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Colour themes") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text("Their published palettes, used under their licences.", style = MaterialTheme.typography.bodySmall)
                for (c in themeCredits()) Text(c, style = MaterialTheme.typography.bodyMedium)
            }
        },
        confirmButton = { androidx.compose.material3.TextButton(onClick = onDismiss) { Text("Close") } },
    )
}

private fun nameOf(choices: List<ThemeChoice>, key: String) = choices.firstOrNull { it.key == key }?.name ?: key

@Composable
private fun Heading(text: String) {
    Text(text, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(top = 8.dp))
}

/** A theme with its colours: background, terminal, accent and five ANSI colours. */
@Composable
private fun ThemeRow(name: String, detail: String?, chosen: Boolean, choice: ThemeChoice?, onClick: () -> Unit) {
    val shape = RoundedCornerShape(10.dp)
    Row(
        Modifier
            .fillMaxWidth()
            .border(if (chosen) 2.dp else 1.dp, if (chosen) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outline, shape)
            .clickable(onClick = onClick)
            .padding(horizontal = 12.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        if (choice != null) {
            Row(Modifier.width(96.dp).height(22.dp)) {
                for (c in choice.preview) Box(Modifier.weight(1f).fillMaxSize().background(argb(c)))
            }
        }
        Column(Modifier.weight(1f)) {
            Text(name)
            if (detail != null) Text(detail, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        if (chosen) Icon(Icons.Filled.Check, "Chosen", tint = MaterialTheme.colorScheme.primary)
    }
}

@Composable
private fun Dot(colour: androidx.compose.ui.graphics.Color, chosen: Boolean, name: String, onClick: () -> Unit) {
    Box(
        Modifier
            .size(34.dp)
            .border(if (chosen) 3.dp else 1.dp, if (chosen) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.outline, CircleShape)
            .padding(4.dp)
            .background(colour, CircleShape)
            .clickable(onClickLabel = name, onClick = onClick),
    )
}

/** Settings > Terminal > Terminal theme: the interface's, or another. */
@Composable
fun TerminalThemeDialog(state: AppState, onDismiss: () -> Unit) {
    val look by state.look.collectAsStateWithLifecycle()
    val choices = remember { state.core.lookChoices() }
    androidx.compose.material3.AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Terminal theme") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                ThemeRow("Same as the theme", null, look.terminal == null, null) {
                    state.setLook(look.copy(terminal = null))
                    onDismiss()
                }
                for (c in choices) {
                    ThemeRow(c.name, null, look.terminal == c.key, c) {
                        state.setLook(look.copy(terminal = c.key))
                        onDismiss()
                    }
                }
            }
        },
        confirmButton = { androidx.compose.material3.TextButton(onClick = onDismiss) { Text("Close") } },
    )
}

/** The terminal theme's name for a Settings row. */
fun terminalThemeLabel(state: AppState): String {
    val key = state.look.value.terminal ?: return "Same as the theme"
    return state.core.lookChoices().firstOrNull { it.key == key }?.name ?: key
}
