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
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import uniffi.opnterm_mobile.ForwardInfo
import uniffi.opnterm_mobile.HostQuickAction
import uniffi.opnterm_mobile.HostSectionsInfo
import uniffi.opnterm_mobile.HostSectionsInput
import uniffi.opnterm_mobile.ProfileChoice

/** A new snippet made from a host's editor: for that host, in its workspace. */
data class ForHost(val workspaceId: String, val hostId: String)

/**
 * What the host editor's sections hold while editing (#103): the host's own
 * values (text empty, switch or optional null: inherited). Saving what was
 * not touched writes the same values back, so no new override appears.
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
    var tmux by mutableStateOf(info.tmux.own)
    var useAgent by mutableStateOf(info.useAgent.own)
    var agentForwarding by mutableStateOf(info.agentForwarding.own)
    var commandHistory by mutableStateOf(info.commandHistory.own)
    var suFill by mutableStateOf(info.suAutofill.own)
    var containerAlerts by mutableStateOf(info.containerAlerts.own)
    var jobAlerts by mutableStateOf(info.jobAlerts.own)
    var keepaliveMisses by mutableStateOf(info.keepaliveMaxMisses.own)
    var onDrop by mutableStateOf(info.onDrop.own)
    var onExit by mutableStateOf(info.onExit.own)
    var statusChecks by mutableStateOf(info.statusChecks.own)
    var startupSnippet by mutableStateOf(info.startupSnippet.own)
    var mainMount by mutableStateOf(info.mainMount.own)
    var proxyCommand by mutableStateOf(info.proxyCommand.own)
    var ignoreMounts by mutableStateOf(info.ignoreMounts.own)
    var watchPaths by mutableStateOf(info.watchPaths)
    var env by mutableStateOf(info.env)
    var quickActions by mutableStateOf(info.quickActions)
    var legacy by mutableStateOf(info.legacyAlgorithms.own)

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
        tmux = tmux,
        useAgent = useAgent,
        agentForwarding = agentForwarding,
        commandHistory = commandHistory,
        suAutofill = suFill,
        containerAlerts = containerAlerts,
        jobAlerts = jobAlerts,
        keepaliveMaxMisses = keepaliveMisses.trim(),
        onDrop = onDrop,
        onExit = onExit,
        statusChecks = statusChecks,
        startupSnippet = startupSnippet,
        mainMount = mainMount,
        proxyCommand = proxyCommand,
        ignoreMounts = ignoreMounts,
        watchPaths = watchPaths,
        env = env,
        quickActions = quickActions,
        legacyAlgorithms = legacy,
    )
}

/** What a value set here is called: "Set on this host", "Set on this folder", or on Host defaults "Set for the workspace". */
val LocalOwnLabel = androidx.compose.runtime.compositionLocalOf { "Set on this host" }

/** Several hosts are edited: a setting without a value here is left as it is on each. */
val LocalMany = androidx.compose.runtime.compositionLocalOf { false }

/** What holds without a value here: where it comes from, or for several hosts that it stays. */
@Composable
fun unsetText(inherited: String) = if (LocalMany.current) "Leave as it is" else inherited

@Composable
private fun Hint(text: String) {
    Text(text, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

/**
 * A setting that can be inherited, as a full-size switch. An inherited value
 * says where it comes from ("On · From folder Lab"); picking a value sets it
 * here, and `back` ("Use the folder's") takes it back. `note` (agent rows)
 * shows under it.
 */
@Composable
fun InheritedSwitch(own: Boolean?, inheritedOn: Boolean, inherited: String, back: String, note: String? = null, onChange: (Boolean?) -> Unit) {
    if (LocalMany.current) {
        // A switch can't show "leave it": two buttons can.
        InheritedChoice(
            when (own) { null -> ""; true -> "on"; false -> "off" },
            listOf("On" to "on", "Off" to "off"), inherited, back,
        ) { onChange(if (it.isEmpty()) null else it == "on") }
        note?.let { Hint(it) }
        return
    }
    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(
                if (own == null) inherited else LocalOwnLabel.current,
                style = MaterialTheme.typography.bodyMedium,
                modifier = Modifier.weight(1f),
            )
            Switch(checked = own ?: inheritedOn, onCheckedChange = { onChange(it) })
        }
        note?.let { Hint(it) }
        BackButton(own != null, back) { onChange(null) }
    }
}

/** The one way back for a value set here: "Use the folder's". */
@Composable
fun BackButton(set: Boolean, back: String, onClick: () -> Unit) {
    if (set) TextButton(onClick = onClick) { Text(unsetText(back)) }
}

/** One of a few choices, or inherited (own empty): the inherited one says where from. */
@Composable
fun InheritedChoice(own: String, choices: List<Pair<String, String>>, inherited: String, back: String, onChange: (String) -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
            choices.forEachIndexed { i, (label, key) ->
                SegmentedButton(selected = own == key, onClick = { onChange(key) }, shape = SegmentedButtonDefaults.itemShape(i, choices.size)) {
                    Text(label, maxLines = 2, style = MaterialTheme.typography.labelMedium)
                }
            }
        }
        if (own.isEmpty()) { if (!LocalMany.current) Hint(inherited) } else BackButton(true, back) { onChange("") }
    }
}

@Composable
fun NumberSetting(label: String, value: String, inherited: String, back: String, onChange: (String) -> Unit) {
    Column {
        OutlinedTextField(
            value, onChange,
            label = { Text(label) },
            supportingText = { if (value.isBlank()) Text(unsetText(inherited)) else Text(LocalOwnLabel.current) },
            singleLine = true,
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal),
            modifier = Modifier.fillMaxWidth(),
        )
        BackButton(value.isNotBlank(), back) { onChange("") }
    }
}

/**
 * A setting that can also be "nothing" (the fullest disk, no proxy command):
 * `own` null inherits, "" is nothing, else the text.
 */
@Composable
fun OptTextSetting(label: String, own: String?, inherited: String, back: String, nothing: String, onChange: (String?) -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
        OutlinedTextField(
            own.orEmpty(), { onChange(it.ifEmpty { null }) },
            label = { Text(label) },
            supportingText = {
                Text(
                    when (own) {
                        null -> unsetText(inherited)
                        "" -> "${LocalOwnLabel.current}: $nothing"
                        else -> LocalOwnLabel.current
                    },
                )
            },
            singleLine = true,
            textStyle = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
            modifier = Modifier.fillMaxWidth(),
        )
        Row {
            if (own != "") TextButton(onClick = { onChange("") }) { Text(nothing) }
            BackButton(own != null, back) { onChange(null) }
        }
    }
}

/** A list of short texts with a field to add one. */
@Composable
fun TextListEditor(items: List<String>, label: String, onChange: (List<String>) -> Unit) {
    var text by remember { mutableStateOf("") }
    items.forEachIndexed { i, t ->
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(t, fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1f))
            IconButton(onClick = { onChange(items.filterIndexed { j, _ -> j != i }) }) { Icon(Icons.Filled.Close, "Remove $t") }
        }
    }
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        OutlinedTextField(text, { text = it }, label = { Text(label) }, singleLine = true, modifier = Modifier.weight(1f))
        TextButton(enabled = text.isNotBlank(), onClick = { onChange(items + text.trim()); text = "" }) { Text("Add") }
    }
}

/** Quick actions: a label and the command it sends. */
@Composable
fun QuickActionsEditor(items: List<HostQuickAction>, onChange: (List<HostQuickAction>) -> Unit) {
    var label by remember { mutableStateOf("") }
    var command by remember { mutableStateOf("") }
    items.forEachIndexed { i, q ->
        Row(verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text(q.label)
                Text(q.command, fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            IconButton(onClick = { onChange(items.filterIndexed { j, _ -> j != i }) }) { Icon(Icons.Filled.Close, "Remove ${q.label}") }
        }
    }
    OutlinedTextField(label, { label = it }, label = { Text("Button label") }, singleLine = true, modifier = Modifier.fillMaxWidth())
    OutlinedTextField(command, { command = it }, label = { Text("Command") }, singleLine = true, modifier = Modifier.fillMaxWidth())
    OutlinedButton(
        enabled = label.isNotBlank() && command.isNotBlank(),
        onClick = { onChange(items + HostQuickAction(label.trim(), command.trim())); label = ""; command = "" },
        modifier = Modifier.fillMaxWidth(),
    ) { Text("Add quick action") }
}

/** Tunnels: the host's port forwards (each with its own on/off) and whether they start as tunnels. */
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
                    } + (if (f.allowOthers) " · other devices too" else "") + (if (f.enabled) "" else " · off"),
                )
            }
            Switch(
                checked = f.enabled,
                onCheckedChange = { on -> d.forwards = d.forwards.mapIndexed { j, x -> if (j == i) x.copy(enabled = on) else x } },
                modifier = Modifier.semantics { contentDescription = "Forward ${f.text} on" },
            )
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
