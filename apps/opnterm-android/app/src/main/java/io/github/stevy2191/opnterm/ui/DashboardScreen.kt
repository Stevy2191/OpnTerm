// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import android.content.Context
import android.content.ContextWrapper
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.AssistChip
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.Canvas
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ArrowDropDown
import androidx.compose.material.icons.filled.Fingerprint
import androidx.compose.material3.Button
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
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
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import io.github.stevy2191.opnterm.Screen
import io.github.stevy2191.opnterm.security.BiometricVault
import uniffi.opnterm_mobile.PhoneAttention
import uniffi.opnterm_mobile.PhoneCard

/** The views, as saved: key and label (the desktop's and the web's names). */
private val views = listOf("blocks" to "Blocks", "list" to "List", "attention" to "Attention first")

/** A percent at or over this draws its ring in the error colour. */
private const val RING_HIGH = 90

/** The hosts shown by "Filter": all, or only those that need attention. */
private enum class DashFilter(val label: String) { All("All hosts"), Attention("Needs attention") }

/** The order of "Sort": the dashboard's own, or by name. */
private enum class DashOrder(val label: String) { Default("Default"), Name("Name") }

private fun Context.fragmentActivity(): FragmentActivity? {
    var c: Context? = this
    while (c is ContextWrapper) {
        if (c is FragmentActivity) return c
        c = c.baseContext
    }
    return null
}

/**
 * The Dashboard tab: the summary line, what needs attention, then a card
 * per host with CPU, MEM and DISK rings. The data is built in Rust from
 * what the signed-in servers monitor (`Core.dashboard`), by the same rules
 * as the desktop and the web. The view (Blocks, List, Attention first) is
 * kept on this phone.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun DashboardScreen(state: AppState) {
    val servers by state.servers.collectAsStateWithLifecycle()
    val scope by state.scope.collectAsStateWithLifecycle()
    val view by state.dashboardView.collectAsStateWithLifecycle()
    val data by state.dashboard.collectAsStateWithLifecycle()
    // Read on open and every minute while shown, as Alerts does.
    LaunchedEffect(servers.map { it.id to it.status }) {
        while (true) {
            state.reloadDashboard()
            kotlinx.coroutines.delay(60_000)
        }
    }
    val lockedServer = servers.firstOrNull { it.id == scope && it.status == "locked" }
    Scaffold(topBar = { TopAppBar(title = { Text("Dashboard") }) }) { pad ->
        val d = data
        when {
            lockedServer != null -> LockedDashboard(state, AppState.serverLabel(lockedServer), Modifier.padding(pad))
            d == null -> Box(Modifier.fillMaxSize().padding(pad), contentAlignment = Alignment.Center) {
                Text("Reading the hosts…", color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            else -> DashboardBody(state, d.summary, d.attention, d.cards, view, Modifier.padding(pad))
        }
    }
}

@Composable
private fun DashboardBody(
    state: AppState,
    summary: String,
    attention: List<PhoneAttention>,
    cards: List<PhoneCard>,
    view: String,
    modifier: Modifier,
) {
    var filter by rememberSaveable { mutableStateOf(DashFilter.All) }
    var order by rememberSaveable { mutableStateOf(DashOrder.Default) }
    val shown = cards
        .filter { filter == DashFilter.All || it.attention }
        .let { if (order == DashOrder.Name) it.sortedBy { c -> c.name.lowercase() } else it }
    LazyColumn(
        modifier.fillMaxSize(),
        contentPadding = PaddingValues(horizontal = 16.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        item(key = "summary") {
            Text(summary, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.testTag("dashboard-summary"))
        }
        item(key = "views") {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                for ((key, label) in views) {
                    FilterChip(selected = view == key, onClick = { state.setDashboardView(key) }, label = { Text(label, maxLines = 1) })
                }
            }
        }
        if (attention.isNotEmpty()) {
            item(key = "attention-title") { SectionTitle("Needs attention") }
            items(attention, key = { "attention:${it.hostId}:${it.reason}" }) { a -> AttentionRow(state, a) }
        }
        item(key = "hosts-title") {
            // The title on its own line: beside the chips a narrow phone
            // squeezed it to one letter a line.
            Column {
                SectionTitle("Hosts")
                Row(
                    Modifier.horizontalScroll(rememberScrollState()),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Menu("Filter", DashFilter.entries.map { it.label }, filter.label) { filter = DashFilter.entries[it] }
                    Menu("Sort", DashOrder.entries.map { it.label }, order.label) { order = DashOrder.entries[it] }
                }
            }
        }
        if (shown.isEmpty()) {
            item(key = "none") {
                Text(
                    if (cards.isEmpty()) "No hosts yet." else "No host needs attention.",
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
        items(shown, key = { "card:${it.hostId}" }) { c ->
            if (view == "list") HostLine(state, c) else HostCardView(state, c)
        }
    }
}

@Composable
private fun SectionTitle(text: String) {
    Text(
        text.uppercase(),
        style = MaterialTheme.typography.labelMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(top = 6.dp),
    )
}

/** A "Filter · Sort" chip: its choice opens a small menu. */
@Composable
private fun Menu(name: String, options: List<String>, current: String, pick: (Int) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Box {
        FilterChip(
            selected = false,
            onClick = { open = true },
            label = { Text("$name · $current", maxLines = 1) },
            trailingIcon = { Icon(Icons.Filled.ArrowDropDown, null) },
            modifier = Modifier.testTag("dashboard-${name.lowercase()}"),
        )
        DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
            options.forEachIndexed { i, label ->
                DropdownMenuItem(text = { Text(label) }, onClick = { open = false; pick(i) })
            }
        }
    }
}

/** A host that needs attention; a tap opens it, as a notice's link does. */
@Composable
private fun AttentionRow(state: AppState, a: PhoneAttention) {
    Row(
        Modifier
            .fillMaxWidth()
            .border(1.dp, MaterialTheme.colorScheme.outlineVariant, RoundedCornerShape(12.dp))
            .clickable { open(state, a.hostId) }
            .padding(12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        StatusDot(MaterialTheme.colorScheme.error)
        Column(Modifier.weight(1f)) {
            Text(a.name, fontWeight = FontWeight.Medium, maxLines = 1)
            Text(a.reason, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

private fun open(state: AppState, hostId: String) = state.openLink("opnterm://host/$hostId")

/** A host card: name and address, three rings, the status and Docker. */
@Composable
private fun HostCardView(state: AppState, c: PhoneCard) {
    Column(
        Modifier
            .fillMaxWidth()
            .border(1.dp, if (c.attention) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.outlineVariant, RoundedCornerShape(12.dp))
            .clickable { open(state, c.hostId) }
            .padding(14.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text(c.name, fontWeight = FontWeight.Medium, maxLines = 1)
                Text(c.address, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1)
            }
            StatusText(c)
        }
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceEvenly) {
            Ring("CPU", c.cpu?.toInt())
            Ring("MEM", c.mem?.toInt())
            Ring("DISK", c.disk?.toInt())
        }
        c.docker?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, softWrap = false) }
        QuickActionChips(state, c.hostId)
    }
}

/** The host's quick actions as chips: one opens its terminal and types the command. */
@Composable
private fun QuickActionChips(state: AppState, hostId: String) {
    val actions = remember(hostId) { runCatching { state.core.quickActions(hostId) }.getOrDefault(emptyList()) }
    if (actions.isEmpty()) return
    Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        actions.forEach { q ->
            AssistChip(
                onClick = { state.runQuickAction(hostId, q.command) },
                label = { Text(q.label, maxLines = 1) },
                modifier = Modifier.testTag("quick-chip"),
            )
        }
    }
}

/** The List view on a phone: one line per host, the figures as text. */
@Composable
private fun HostLine(state: AppState, c: PhoneCard) {
    fun pc(v: UByte?) = v?.let { "${it.toInt()} %" } ?: "—"
    Row(
        Modifier
            .fillMaxWidth()
            .border(1.dp, MaterialTheme.colorScheme.outlineVariant, RoundedCornerShape(12.dp))
            .clickable { open(state, c.hostId) }
            .padding(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text(c.name, fontWeight = FontWeight.Medium, maxLines = 1)
            Text(
                "CPU ${pc(c.cpu)} · MEM ${pc(c.mem)} · DISK ${pc(c.disk)}",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        StatusText(c)
    }
}

@Composable
private fun StatusText(c: PhoneCard) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        StatusDot(if (c.attention) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.outline)
        Text(c.status, style = MaterialTheme.typography.bodySmall, maxLines = 1)
    }
}

/** A small ring with the figure inside; empty with "—" while there is none. */
@Composable
private fun Ring(label: String, percent: Int?) {
    val fill = if (percent != null && percent >= RING_HIGH) MaterialTheme.colorScheme.error else meterColor()
    val track = MaterialTheme.colorScheme.outlineVariant
    Column(horizontalAlignment = Alignment.CenterHorizontally) {
        Box(Modifier.size(52.dp), contentAlignment = Alignment.Center) {
            Canvas(Modifier.fillMaxSize()) {
                val w = 5.dp.toPx()
                val inset = w / 2
                val arc = Size(size.width - w, size.height - w)
                val topLeft = androidx.compose.ui.geometry.Offset(inset, inset)
                drawArc(track, 0f, 360f, false, topLeft, arc, style = Stroke(w))
                if (percent != null) {
                    drawArc(fill, -90f, 360f * percent.coerceIn(0, 100) / 100f, false, topLeft, arc, style = Stroke(w, cap = StrokeCap.Round))
                }
            }
            Text(percent?.let { "$it" } ?: "—", fontSize = 13.sp, fontWeight = FontWeight.Medium)
        }
        Text(label, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

/**
 * A locked workspace, calmly: no hosts, metrics or alerts. The fingerprint
 * first (when it is on), then the password; or another workspace.
 */
@Composable
private fun LockedDashboard(state: AppState, workspace: String, modifier: Modifier) {
    var password by rememberSaveable { mutableStateOf("") }
    val busy by state.busy.collectAsStateWithLifecycle()
    val activity = LocalContext.current.fragmentActivity()
    val bio = state.biometric
    val servers by state.servers.collectAsStateWithLifecycle()
    var switching by remember { mutableStateOf(false) }
    val done = { state.go(Screen.Dashboard) }
    Column(
        modifier.fillMaxSize().padding(24.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(14.dp, Alignment.CenterVertically),
    ) {
        Text("$workspace is locked", style = MaterialTheme.typography.titleLarge, textAlign = TextAlign.Center)
        Text(
            "Unlock it to see its hosts, metrics and alerts.",
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
        )
        if (activity != null && bio.enabled && bio.available()) {
            Button(
                onClick = {
                    bio.unlock(activity) { result ->
                        result.onSuccess { state.unlock(it, done) }
                            .onFailure { if (it !is BiometricVault.Cancelled) state.showError(it.message ?: "Fingerprint unlock failed") }
                    }
                },
                modifier = Modifier.fillMaxWidth(),
            ) {
                Icon(Icons.Filled.Fingerprint, contentDescription = null)
                Text("Use fingerprint", modifier = Modifier.padding(start = 8.dp))
            }
        }
        PasswordField(password, "Master password", { password = it }) { if (password.isNotEmpty()) state.unlock(password, done) }
        OutlinedButton(
            onClick = { state.unlock(password, done) },
            enabled = !busy && password.isNotEmpty(),
            modifier = Modifier.fillMaxWidth(),
        ) { Text("Unlock") }
        Box {
            TextButton(onClick = { switching = true }) { Text("Switch workspace") }
            DropdownMenu(expanded = switching, onDismissRequest = { switching = false }) {
                DropdownMenuItem(text = { Text("All") }, onClick = { switching = false; state.setScope(AppState.SCOPE_ALL) })
                DropdownMenuItem(text = { Text("This phone") }, onClick = { switching = false; state.setScope(AppState.SCOPE_LOCAL) })
                for (s in servers) {
                    DropdownMenuItem(text = { Text(AppState.serverLabel(s)) }, onClick = { switching = false; state.setScope(s.id) })
                }
            }
        }
        ErrorAndBusyColumn(state)
    }
}
