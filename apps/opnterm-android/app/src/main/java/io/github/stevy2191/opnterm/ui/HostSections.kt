// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import uniffi.opnterm_mobile.ForwardInfo
import uniffi.opnterm_mobile.HostSectionsInfo
import uniffi.opnterm_mobile.HostSectionsInput
import uniffi.opnterm_mobile.ProfileChoice

/** A new snippet made from a host's editor: for that host, in its workspace. */
data class ForHost(val workspaceId: String, val hostId: String)

/**
 * What the host editor's sections hold while editing (#103): the host's own
 * values (text empty, switch null: inherited).
 */
class SectionsDraft(info: HostSectionsInfo) {
    var keepalive by mutableStateOf(info.keepalive.own)
    var scrollback by mutableStateOf(info.scrollback.own)
    var fontSize by mutableStateOf(info.fontSize.own)
    var device by mutableStateOf(info.deviceProfile.own)
    var logSession by mutableStateOf(info.logSession.own)
    var sudoFill by mutableStateOf(info.sudoAutofill.own)
    var metrics by mutableStateOf(info.metrics.own)
    var forwards by mutableStateOf(info.forwards)
    var startTunnels by mutableStateOf(info.startTunnels)

    fun input() = HostSectionsInput(
        keepalive = keepalive.trim(),
        scrollback = scrollback.trim(),
        fontSize = fontSize.trim(),
        logSession = logSession,
        deviceProfile = device,
        sudoAutofill = sudoFill,
        metrics = metrics,
        forwards = forwards,
        startTunnels = startTunnels,
    )
}

@Composable
private fun Hint(text: String) {
    Text(text, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

/** A setting that can be inherited: Inherit, On or Off. */
@Composable
fun InheritSwitch(title: String, own: Boolean?, inherited: String, onChange: (Boolean?) -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(title)
        SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
            listOf<Pair<Boolean?, String>>(null to "Inherit", true to "On", false to "Off").forEachIndexed { i, (v, l) ->
                SegmentedButton(selected = own == v, onClick = { onChange(v) }, shape = SegmentedButtonDefaults.itemShape(i, 3)) { Text(l) }
            }
        }
        if (own == null) Hint("Inherits: $inherited")
    }
}

@Composable
private fun NumberSetting(label: String, value: String, inherited: String, onChange: (String) -> Unit) {
    OutlinedTextField(
        value, onChange,
        label = { Text(label) },
        placeholder = { Text("Inherit") },
        supportingText = { if (value.isBlank()) Text("Inherits: $inherited") else Text("Clear it to inherit") },
        singleLine = true,
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal),
        modifier = Modifier.fillMaxWidth(),
    )
}

/** Terminal and keepalive: keepalive, scrollback, font size, logging, device profile, sudo fill. */
@Composable
fun TerminalSettings(info: HostSectionsInfo, d: SectionsDraft, profiles: List<ProfileChoice>, ssh: Boolean) {
    if (ssh) NumberSetting("Keepalive (seconds, 0: off)", d.keepalive, info.keepalive.inherited) { d.keepalive = it.filter(Char::isDigit).take(5) }
    NumberSetting("Scrollback (lines)", d.scrollback, info.scrollback.inherited) { d.scrollback = it.filter(Char::isDigit).take(7) }
    NumberSetting("Font size (points)", d.fontSize, info.fontSize.inherited) { d.fontSize = it.filter { c -> c.isDigit() || c == '.' }.take(5) }
    Text("Device profile", style = MaterialTheme.typography.labelMedium)
    val label = when (d.device) {
        "" -> "Inherit: ${info.deviceProfile.inherited}"
        "auto" -> "Auto-detect"
        else -> profiles.firstOrNull { it.id == d.device }?.name ?: "${d.device} (made in the apps)"
    }
    Picker(label, listOf("Inherit: ${info.deviceProfile.inherited}" to "", "Auto-detect" to "auto") + profiles.map { it.name to it.id }) { d.device = it }
    Hint("How output is highlighted, and which snippets show.")
    InheritSwitch("Session logging", d.logSession, info.logSession.inherited) { d.logSession = it }
    Hint("Saves a plain-text log of each session (on the desktop).")
    if (ssh) {
        InheritSwitch("Fill sudo password", d.sudoFill, info.sudoAutofill.inherited) { d.sudoFill = it }
        Hint("Offers the sudo password when sudo asks for it.")
    }
}

/** Tunnels: the host's port forwards and whether they start as tunnels. */
@Composable
fun TunnelSettings(d: SectionsDraft) {
    var adding by remember { mutableStateOf(false) }
    if (d.forwards.isEmpty()) Hint("No port forwards. They open while a session is connected, or on their own as tunnels.")
    d.forwards.forEachIndexed { i, f ->
        Row(verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text(f.text, fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodyMedium)
                Hint(
                    when (f.kind) {
                        "remote" -> "Remote (-R)"
                        "socks" -> "SOCKS proxy (-D)"
                        else -> "Local (-L)"
                    } + if (f.allowOthers) " · other devices too" else "",
                )
            }
            IconButton(onClick = { d.forwards = d.forwards.filterIndexed { j, _ -> j != i } }) { Icon(Icons.Filled.Close, "Remove forward") }
        }
    }
    OutlinedButton(onClick = { adding = true }, modifier = Modifier.fillMaxWidth()) { Text("Add forward") }
    if (d.forwards.isNotEmpty()) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text("Start as a tunnel when OpnTerm opens")
                Hint("On the desktop, without opening a terminal.")
            }
            Switch(checked = d.startTunnels, onCheckedChange = { d.startTunnels = it })
        }
    }
    if (adding) ForwardDialog(onDismiss = { adding = false }) { d.forwards = d.forwards + it; adding = false }
}

@Composable
private fun ForwardDialog(onDismiss: () -> Unit, onAdd: (ForwardInfo) -> Unit) {
    var kind by remember { mutableStateOf("local") }
    var listen by remember { mutableStateOf("") }
    var host by remember { mutableStateOf("localhost") }
    var port by remember { mutableStateOf("") }
    var others by remember { mutableStateOf(false) }
    val listenPort = listen.toIntOrNull()?.takeIf { it in 1..65535 }
    val toPort = port.toIntOrNull()?.takeIf { it in 1..65535 }
    val ok = listenPort != null && (kind == "socks" || (host.isNotBlank() && toPort != null))
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Add forward") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
                    listOf("local" to "Local", "remote" to "Remote", "socks" to "SOCKS").forEachIndexed { i, (v, l) ->
                        SegmentedButton(selected = kind == v, onClick = { kind = v }, shape = SegmentedButtonDefaults.itemShape(i, 3)) { Text(l) }
                    }
                }
                Hint(
                    when (kind) {
                        "remote" -> "A port on the server that leads to a host as this device sees it."
                        "socks" -> "A SOCKS proxy on this device: the server connects wherever each program asks."
                        else -> "A port on this device that leads to a host as the server sees it."
                    },
                )
                val num = KeyboardOptions(keyboardType = KeyboardType.Number)
                OutlinedTextField(
                    listen, { listen = it.filter(Char::isDigit).take(5) },
                    label = { Text(if (kind == "remote") "Server port" else "Local port") },
                    singleLine = true, keyboardOptions = num, modifier = Modifier.fillMaxWidth(),
                )
                if (kind != "socks") {
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        OutlinedTextField(host, { host = it }, label = { Text("To host") }, singleLine = true, modifier = Modifier.weight(1f))
                        OutlinedTextField(
                            port, { port = it.filter(Char::isDigit).take(5) },
                            label = { Text("Port") }, singleLine = true, keyboardOptions = num, modifier = Modifier.weight(0.5f),
                        )
                    }
                    Row(Modifier.clickable { others = !others }, verticalAlignment = Alignment.CenterVertically) {
                        Text("Other devices can use it too", Modifier.weight(1f))
                        Switch(checked = others, onCheckedChange = { others = it })
                    }
                }
            }
        },
        confirmButton = {
            TextButton(enabled = ok, onClick = {
                val h = if (kind == "socks") "" else host.trim()
                val p = if (kind == "socks") 0 else toPort ?: 0
                val l = listenPort ?: 0
                onAdd(
                    ForwardInfo(
                        kind = kind, listenPort = l.toUShort(), host = h, port = p.toUShort(),
                        allowOthers = others && kind != "socks", enabled = true,
                        text = if (kind == "socks") "SOCKS on $l" else "$l → $h:$p",
                    ),
                )
            }) { Text("Add") }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}

/** Snippets for this host: those only for it, with New snippet for it. */
@Composable
fun HostSnippets(state: io.github.stevy2191.opnterm.AppState, workspaceId: String, hostId: String) {
    val all by state.snippets.collectAsState()
    var editing by remember { mutableStateOf<uniffi.opnterm_mobile.SnippetInfo?>(null) }
    var adding by remember { mutableStateOf(false) }
    androidx.compose.runtime.LaunchedEffect(Unit) { state.reloadSnippets() }
    val mine = all.filter { hostId in it.hostIds }
    val everyHost = all.count { it.workspaceId == workspaceId && it.hostIds.isEmpty() }
    mine.forEach { s ->
        Column(Modifier.fillMaxWidth().clickable { editing = s }.padding(vertical = 6.dp)) {
            Text(s.name)
            Hint(s.body.lineSequence().firstOrNull().orEmpty())
        }
    }
    Hint(
        (if (mine.isEmpty()) "No snippets only for this host. " else "") +
            "$everyHost snippet" + (if (everyHost == 1) "" else "s") + " of the workspace show for every host.",
    )
    OutlinedButton(onClick = { adding = true }, modifier = Modifier.fillMaxWidth()) { Text("New snippet for this host") }
    if (adding || editing != null) {
        SnippetEditor(
            state = state,
            snippet = editing,
            onDismiss = { adding = false; editing = null },
            forHost = ForHost(workspaceId, hostId),
        ) { input -> state.saveSnippet(input) { adding = false; editing = null } }
    }
}
