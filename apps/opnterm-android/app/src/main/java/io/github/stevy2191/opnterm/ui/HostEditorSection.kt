// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import uniffi.opnterm_mobile.EditorRow
import uniffi.opnterm_mobile.EditorSection

/**
 * The sections after Basics ("More settings"), each with a line saying what
 * is set in it, with Test connection below (`bottom`). A section opens as
 * its own screen ([SectionRows]); a search shows the matching rows of every
 * section.
 */
@Composable
fun SectionList(
    sections: List<EditorSection>,
    onOpen: (String) -> Unit,
    bottom: @Composable () -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        sections.forEach { s ->
            Row(
                Modifier.fillMaxWidth().clickable { onOpen(s.id) }.padding(vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(Modifier.weight(1f)) {
                    Text(s.label, style = MaterialTheme.typography.titleMedium)
                    if (s.summary.isNotEmpty()) Text(s.summary, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                Icon(Icons.AutoMirrored.Filled.KeyboardArrowRight, null)
            }
            HorizontalDivider()
        }
        bottom()
    }
}

/** The rows of one section, stacked: label and help, then the control at full width. */
@Composable
fun SectionRows(rows: List<EditorRow>, control: @Composable (EditorRow) -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(14.dp)) {
        rows.forEach { r ->
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                if (r.label.isNotEmpty()) Text(r.label, style = MaterialTheme.typography.titleSmall)
                if (r.help.isNotEmpty()) {
                    Text(r.help, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                control(r)
            }
            HorizontalDivider()
        }
    }
}

/** Search results: matching rows under the name of their section. */
@Composable
fun SearchRows(rows: List<EditorRow>, sections: List<EditorSection>, none: String, control: @Composable (EditorRow) -> Unit) {
    if (rows.isEmpty()) {
        Text(none, color = MaterialTheme.colorScheme.onSurfaceVariant)
        return
    }
    Column(verticalArrangement = Arrangement.spacedBy(14.dp)) {
        sections.forEach { s ->
            val mine = rows.filter { it.section == s.id }
            if (mine.isNotEmpty()) {
                Text(s.label, style = MaterialTheme.typography.titleMedium, color = MaterialTheme.colorScheme.primary)
                SectionRows(mine, control)
            }
        }
    }
}

/** Whether the editor shows row `r` for this kind of host. */
fun rowShown(r: EditorRow, protocol: String): Boolean = when (protocol) {
    "ssh" -> !r.powershellOnly
    "winrm" -> r.powershell
    else -> !r.sshOnly && !r.powershellOnly
}

/**
 * Rows of the phone that are not in the shared model: the pin, this host's
 * snippets and its tunnels on the server. They show at the end of their section.
 */
val PHONE_ROWS = listOf(
    EditorRow("Pin", "Look", "Pin to top", "Pinned hosts come first in the list and show on Home (this phone).", "", false, true, false),
    EditorRow("Snippets", "Terminal", "Snippets for this host", "Those only for it, and how many show for every host.", "", false, true, false),
    EditorRow("ServerTunnels", "Forwarding", "Tunnels on the server", "The server listens on a port and forwards each connection through this host, also with the phone off.", "", true, false, false),
)

/**
 * The controls of the rows that edit what the sections hold ([SectionsDraft]):
 * every inherited setting shows where its value comes from, and one button
 * ("Use the folder's") takes the value set here back.
 */
@Composable
fun DraftRow(
    id: String,
    info: uniffi.opnterm_mobile.HostSectionsInfo,
    d: SectionsDraft,
    profiles: List<uniffi.opnterm_mobile.ProfileChoice>,
    agentHint: String,
    snippets: List<uniffi.opnterm_mobile.SnippetInfo>,
) {
    when (id) {
        "Keepalive" -> NumberSetting("Seconds (0: off)", d.keepalive, info.keepalive.inherited, info.keepalive.back) { d.keepalive = it.filter(Char::isDigit).take(5) }
        "KeepaliveMaxMisses" -> NumberSetting("Missed replies", d.keepaliveMisses, info.keepaliveMaxMisses.inherited, info.keepaliveMaxMisses.back) { d.keepaliveMisses = it.filter(Char::isDigit).take(3) }
        "UseAgent" -> InheritedSwitch(d.useAgent, info.useAgent.inheritedOn, info.useAgent.inherited, info.useAgent.back, note = agentHint) { d.useAgent = it }
        "AgentForwarding", "AgentForwardingMirror" ->
            InheritedSwitch(d.agentForwarding, info.agentForwarding.inheritedOn, info.agentForwarding.inherited, info.agentForwarding.back, note = agentHint) { d.agentForwarding = it }
        "DeviceType" -> {
            val label = when (d.device) {
                "" -> unsetText(info.deviceProfile.inherited)
                "auto" -> "Auto-detect"
                else -> profiles.firstOrNull { it.id == d.device }?.name ?: "${d.device} (made in the apps)"
            }
            Picker(label, listOf(unsetText(info.deviceProfile.back) to "", "Auto-detect" to "auto") + profiles.map { it.name to it.id }) { d.device = it }
        }
        "Scrollback" -> NumberSetting("Lines", d.scrollback, info.scrollback.inherited, info.scrollback.back) { d.scrollback = it.filter(Char::isDigit).take(7) }
        "FontSize" -> NumberSetting("Points", d.fontSize, info.fontSize.inherited, info.fontSize.back) { d.fontSize = it.filter { c -> c.isDigit() || c == '.' }.take(5) }
        "Tmux" -> InheritedSwitch(d.tmux, info.tmux.inheritedOn, info.tmux.inherited, info.tmux.back) { d.tmux = it }
        "LogSession" -> InheritedSwitch(d.logSession, info.logSession.inheritedOn, info.logSession.inherited, info.logSession.back) { d.logSession = it }
        "CommandHistory" -> InheritedSwitch(d.commandHistory, info.commandHistory.inheritedOn, info.commandHistory.inherited, info.commandHistory.back) { d.commandHistory = it }
        "OnDrop" -> InheritedChoice(
            d.onDrop,
            listOf("Show Reconnect" to "show_reconnect", "Reconnect on its own" to "reconnect"),
            info.onDrop.inherited,
            info.onDrop.back,
        ) { d.onDrop = it }
        "OnExit" -> InheritedChoice(
            d.onExit,
            listOf("Close the tab" to "close_tab", "Keep the tab (Enter reconnects)" to "keep_tab"),
            info.onExit.inherited,
            info.onExit.back,
        ) { d.onExit = it }
        "StartupSnippet" -> {
            val label = when (val own = d.startupSnippet) {
                null -> unsetText(info.startupSnippet.inherited)
                "" -> "Nothing"
                else -> snippets.firstOrNull { it.id == own }?.name ?: "a deleted snippet"
            }
            Picker<String?>(label, listOf<Pair<String, String?>>(unsetText(info.startupSnippet.back) to null, "Nothing" to "") + snippets.map { it.name to it.id }) { d.startupSnippet = it }
        }
        "FillSudo" -> InheritedSwitch(d.sudoFill, info.sudoAutofill.inheritedOn, info.sudoAutofill.inherited, info.sudoAutofill.back) { d.sudoFill = it }
        "FillSu" -> InheritedSwitch(d.suFill, info.suAutofill.inheritedOn, info.suAutofill.inherited, info.suAutofill.back) { d.suFill = it }
        "QuickActions" -> QuickActionsEditor(d.quickActions) { d.quickActions = it }
        "Metrics" -> InheritedSwitch(d.metrics, info.metrics.inheritedOn, info.metrics.inherited, info.metrics.back) { d.metrics = it }
        "StatusChecks" -> {
            val choices = listOf(
                "Off" to "off", "Every 30 s" to "30", "Every 1 min" to "60", "Every 5 min" to "300",
                "Every 15 min" to "900", "Every 1 h" to "3600",
            )
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Picker(
                    if (d.statusChecks.isEmpty()) unsetText(info.statusChecks.inherited) else choices.firstOrNull { it.second == d.statusChecks }?.first ?: d.statusChecks,
                    choices,
                ) { d.statusChecks = it }
                BackButton(d.statusChecks.isNotEmpty(), info.statusChecks.back) { d.statusChecks = "" }
            }
        }
        "MainDisk" -> OptTextSetting("Mount", d.mainMount, info.mainMount.inherited, info.mainMount.back, "The fullest disk") { d.mainMount = it }
        "IgnoreMounts" -> Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            if (d.ignoreMounts == null) Text(unsetText(info.ignoreMounts.inherited), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            TextListEditor(d.ignoreMounts.orEmpty(), "Mount, e.g. /rom") { d.ignoreMounts = it }
            BackButton(d.ignoreMounts != null, info.ignoreMounts.back) { d.ignoreMounts = null }
        }
        "WatchPaths" -> TextListEditor(d.watchPaths, "Path, e.g. /srv/data") { d.watchPaths = it }
        "ContainerAlerts" -> InheritedSwitch(d.containerAlerts, info.containerAlerts.inheritedOn, info.containerAlerts.inherited, info.containerAlerts.back) { d.containerAlerts = it }
        "JobAlerts" -> InheritedSwitch(d.jobAlerts, info.jobAlerts.inheritedOn, info.jobAlerts.inherited, info.jobAlerts.back) { d.jobAlerts = it }
        "PortForwards" -> TunnelSettings(d)
        "Environment" -> TextListEditor(d.env, "NAME=value") { d.env = it }
        "ProxyCommand" -> OptTextSetting("Command", d.proxyCommand, info.proxyCommand.inherited, info.proxyCommand.back, "No proxy command") { d.proxyCommand = it }
        "LegacyAlgorithms" -> InheritedSwitch(d.legacy, info.legacyAlgorithms.inheritedOn, info.legacyAlgorithms.inherited, info.legacyAlgorithms.back) { d.legacy = it }
    }
}
