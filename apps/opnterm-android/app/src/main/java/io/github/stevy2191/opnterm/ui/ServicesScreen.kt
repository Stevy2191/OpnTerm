// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Star
import androidx.compose.material.icons.filled.StarBorder
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
import androidx.compose.material3.Tab
import androidx.compose.material3.TabRow
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import io.github.stevy2191.opnterm.Screen
import io.github.stevy2191.opnterm.session.SessionStatus
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.opnterm_mobile.HostInfo
import uniffi.opnterm_mobile.ServiceActionChoice
import uniffi.opnterm_mobile.ServiceDetailRow
import uniffi.opnterm_mobile.ServiceInfo
import uniffi.opnterm_mobile.ServicesFilter
import uniffi.opnterm_mobile.ServicesListing
import uniffi.opnterm_mobile.serviceActions
import uniffi.opnterm_mobile.serviceLogSearch
import uniffi.opnterm_mobile.servicesShown

/** Whether the host has the Services tool turned on (#107). */
fun HostInfo.hasServices(): Boolean =
    protocol == "ssh" && about.features.any { it.key == "services" && it.on }

private sealed interface SvcListing {
    data object Loading : SvcListing
    data object NoSystemd : SvcListing
    data class Ready(val all: List<ServiceInfo>) : SvcListing
}

private enum class SvcTool(val title: String) { SERVICES("Services"), JOBS("Scheduled jobs") }

private enum class Pane(val title: String) { STATUS("Status"), LOGS("Logs"), UNIT("Unit file") }

private val FILTERS = listOf(
    ServicesFilter.ALL to "All",
    ServicesFilter.RUNNING to "Running",
    ServicesFilter.FAILED to "Failed",
    ServicesFilter.ENABLED to "Enabled",
)

/**
 * A host's systemd services (#107): the list, failed and pinned first, with
 * filters and search; a service's actions (Stop and Disable ask first; root
 * through the host's sudo password, which stays in the Rust core), status,
 * journal (follow live, search, time range) and unit file. Over its own
 * command connection, as the tmux list.
 */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
fun ServicesScreen(state: AppState, host: HostInfo) {
    val conn = remember(host.id) { state.sessions.tmuxList(host) }
    DisposableEffect(conn) { onDispose { conn.session?.disconnect() } }
    val status by conn.status.collectAsStateWithLifecycle()
    val prompts by conn.prompts.collectAsStateWithLifecycle()
    var listing by remember { mutableStateOf<SvcListing>(SvcListing.Loading) }
    var pinned by remember { mutableStateOf<List<String>>(emptyList()) }
    var filter by remember { mutableStateOf(ServicesFilter.ALL) }
    var search by remember { mutableStateOf("") }
    var selected by remember { mutableStateOf<ServiceInfo?>(null) }
    var pane by remember { mutableStateOf(Pane.STATUS) }
    var detail by remember { mutableStateOf<List<ServiceDetailRow>?>(null) }
    var unitFile by remember { mutableStateOf<String?>(null) }
    var logs by remember { mutableStateOf<List<String>>(emptyList()) }
    var cursor by remember { mutableStateOf<String?>(null) }
    var asRoot by remember { mutableStateOf(false) }
    var partial by remember { mutableStateOf(false) }
    var follow by remember { mutableStateOf(false) }
    var lines by remember { mutableStateOf(200) }
    var since by remember { mutableStateOf("") }
    var until by remember { mutableStateOf("") }
    var logSearch by remember { mutableStateOf("") }
    var note by remember { mutableStateOf<Pair<String, Boolean>?>(null) }
    var asking by remember { mutableStateOf<ServiceActionChoice?>(null) }
    var busy by remember { mutableStateOf(false) }
    var tool by remember { mutableStateOf(SvcTool.SERVICES) }
    var jobsRefresh by remember { mutableStateOf(0) }
    val scope = rememberCoroutineScope()
    fun back() {
        if (selected != null) {
            selected = null
            follow = false
        } else {
            state.go(Screen.Tools)
        }
    }
    BackHandler { back() }

    suspend fun reload() {
        val r = withContext(Dispatchers.IO) { runCatching { conn.session?.servicesList() } }
        r.onSuccess { l ->
            when (l) {
                is ServicesListing.NoSystemd -> listing = SvcListing.NoSystemd
                is ServicesListing.Services -> {
                    listing = SvcListing.Ready(l.list)
                    selected = selected?.let { s -> l.list.find { it.unit == s.unit } ?: s }
                }
                null -> {}
            }
        }.onFailure { note = (it.message ?: it.toString()) to true }
    }

    suspend fun loadLogs(after: String?) {
        val s = selected ?: return
        val session = conn.session ?: return
        val r = withContext(Dispatchers.IO) {
            runCatching {
                state.core.serviceLogs(session, host.id, s.unit, lines.toUInt(), since, until, after, asRoot)
            }
        }
        r.onSuccess { l ->
            if (selected?.unit != s.unit) return
            if (after == null) logs = l.lines else if (l.lines.isNotEmpty()) logs = (logs + l.lines).takeLast(5000)
            if (l.cursor != null) cursor = l.cursor
            // The user may not read the system journal: once, through sudo.
            if (l.partial && !asRoot) {
                partial = true
                if (host.about.hasSudoPassword) {
                    asRoot = true
                    loadLogs(null)
                }
            }
        }.onFailure { note = (it.message ?: it.toString()) to true }
    }

    suspend fun loadPane() {
        val s = selected ?: return
        val session = conn.session ?: return
        when (pane) {
            Pane.STATUS -> withContext(Dispatchers.IO) { runCatching { session.serviceDetail(s.unit) } }
                .onSuccess { if (selected?.unit == s.unit) detail = it }
            Pane.LOGS -> loadLogs(null)
            Pane.UNIT -> {
                val r = withContext(Dispatchers.IO) { runCatching { session.serviceUnitFile(s.unit) } }
                if (selected?.unit == s.unit) unitFile = r.getOrElse { it.message ?: it.toString() }
            }
        }
    }

    fun select(s: ServiceInfo) {
        selected = s
        detail = null
        unitFile = null
        logs = emptyList()
        cursor = null
        partial = false
        asRoot = false
        follow = false
        note = null
        scope.launch { loadPane() }
    }

    /**
     * Once approved (#110): whether it worked; null when it could not run
     * (the screen or its connection is gone).
     */
    suspend fun actNow(s: uniffi.opnterm_mobile.ServiceInfo, choice: ServiceActionChoice): Boolean? {
        if (!scope.isActive) return null
        val session = conn.session ?: return null
        busy = true
        note = "${choice.label}…" to false
        val r = withContext(Dispatchers.IO) {
            runCatching { state.core.serviceAction(session, host.id, s, choice.action) }
        }
        note = r.fold({ it to false }, { (it.message ?: it.toString()) to true })
        busy = false
        if (scope.isActive) {
            scope.launch {
                reload()
                loadPane()
            }
        }
        return r.isSuccess
    }

    fun act(choice: ServiceActionChoice) {
        val s = selected ?: return
        // Once approved, when a rule holds it (#110).
        val what = "${choice.label} ${s.name}"
        val item = uniffi.opnterm_mobile.ApprovalItem(host.id, uniffi.opnterm_mobile.ApprovalAction.Service(s.unit, choice.action), what, s.unit, null)
        state.guard(listOf(item), "$what on ${host.name}") { actNow(s, choice) }
    }

    LaunchedEffect(status) {
        when (val st = status) {
            SessionStatus.Connected -> {
                pinned = withContext(Dispatchers.IO) { runCatching { state.core.pinnedServices(host.id) }.getOrDefault(emptyList()) }
                reload()
            }
            is SessionStatus.Closed -> note = st.reason to true
            SessionStatus.Connecting -> {}
        }
    }
    // The list every 10 seconds; new log lines every 2 while following.
    LaunchedEffect(status) {
        while (status == SessionStatus.Connected) {
            delay(10_000)
            if (!busy) reload()
        }
    }
    LaunchedEffect(follow, selected?.unit) {
        while (follow && pane == Pane.LOGS) {
            delay(2_000)
            val c = cursor
            if (!busy && c != null) loadLogs(c)
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = {
                    Text(
                        selected?.let { "${it.name} on ${host.name}" }
                            ?: if (tool == SvcTool.JOBS) "Scheduled jobs on ${host.name}" else "Services on ${host.name}",
                        maxLines = 1, overflow = TextOverflow.Ellipsis)
                },
                navigationIcon = { IconButton(onClick = { back() }) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") } },
                actions = {
                    if (tool == SvcTool.JOBS && selected == null) {
                        IconButton(onClick = { jobsRefresh++ }) { Icon(Icons.Filled.Refresh, "Refresh") }
                    } else if (listing is SvcListing.Ready) {
                        IconButton(enabled = !busy, onClick = { scope.launch { reload(); loadPane() } }) { Icon(Icons.Filled.Refresh, "Refresh") }
                    }
                },
            )
        },
    ) { pad ->
        Column(Modifier.fillMaxSize().padding(pad)) {
            // Services and Scheduled jobs sit side by side on the list; a service's own page has none.
            if (selected == null) {
                TabRow(selectedTabIndex = tool.ordinal) {
                    SvcTool.entries.forEach { t ->
                        Tab(selected = tool == t, onClick = { tool = t }, text = { Text(t.title) })
                    }
                }
            }
            if (tool == SvcTool.JOBS && selected == null) {
                JobsPane(state, host, { conn.session }, status == SessionStatus.Connected, jobsRefresh)
            } else when (val l = listing) {
                SvcListing.Loading -> if (note == null) {
                    Row(Modifier.fillMaxWidth().padding(24.dp), horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
                        CircularProgressIndicator(Modifier.padding(4.dp))
                        Text("Connecting to ${host.name}…")
                    }
                } else {
                    NoteText(note)
                }
                SvcListing.NoSystemd -> Text(
                    "This host does not use systemd (no systemctl), so it has no services to show here.",
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(24.dp),
                )
                is SvcListing.Ready -> {
                    val s = selected
                    if (s == null) {
                        ServiceList(
                            servicesShown(l.all, filter, search, pinned),
                            pinned = pinned,
                            filter = filter,
                            onFilter = { filter = it },
                            search = search,
                            onSearch = { search = it },
                            onPick = { select(it) },
                            onPin = { unit ->
                                scope.launch {
                                    withContext(Dispatchers.IO) { runCatching { state.core.toggleServicePin(host.id, unit) } }
                                        .onSuccess { pinned = it }
                                        .onFailure { note = (it.message ?: it.toString()) to true }
                                }
                            },
                        )
                    } else {
                        Column(Modifier.fillMaxSize().padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            if (s.description.isNotEmpty()) {
                                Text(s.description, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                serviceActions(s).forEach { a ->
                                    OutlinedButton(enabled = a.fits && !busy, onClick = { if (a.confirmTitle != null) asking = a else act(a) }) {
                                        Text(a.label)
                                    }
                                }
                            }
                            NoteText(note)
                            TabRow(selectedTabIndex = pane.ordinal) {
                                Pane.entries.forEach { p ->
                                    Tab(selected = pane == p, onClick = { pane = p; scope.launch { loadPane() } }, text = { Text(p.title) })
                                }
                            }
                            when (pane) {
                                Pane.STATUS -> StatusRows(detail)
                                Pane.LOGS -> LogsPane(
                                    lines = lines,
                                    onLines = { lines = it; scope.launch { loadLogs(null) } },
                                    follow = follow,
                                    onFollow = { follow = it },
                                    since = since,
                                    onSince = { since = it },
                                    until = until,
                                    onUntil = { until = it },
                                    search = logSearch,
                                    onSearch = { logSearch = it },
                                    onApply = { scope.launch { loadLogs(null) } },
                                    partial = partial,
                                    viaSudo = asRoot,
                                    shown = serviceLogSearch(logs, logSearch),
                                )
                                Pane.UNIT -> Mono(unitFile ?: "Reading the unit file…")
                            }
                        }
                    }
                }
            }
        }
    }

    prompts.firstOrNull()?.let { p -> PromptDialog(conn, p) }
    asking?.let { a ->
        AlertDialog(
            onDismissRequest = { asking = null },
            title = { Text(a.confirmTitle ?: a.label) },
            text = { a.confirmBody?.let { Text(it) } },
            confirmButton = {
                TextButton(onClick = { asking = null; act(a) }) { Text(a.label) }
            },
            dismissButton = { TextButton(onClick = { asking = null }) { Text("Cancel") } },
        )
    }
}

@Composable
internal fun NoteText(note: Pair<String, Boolean>?) {
    note?.let { (text, err) ->
        Text(
            text,
            style = MaterialTheme.typography.bodySmall,
            color = if (err) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
private fun ServiceList(
    shown: List<ServiceInfo>,
    pinned: List<String>,
    filter: ServicesFilter,
    onFilter: (ServicesFilter) -> Unit,
    search: String,
    onSearch: (String) -> Unit,
    onPick: (ServiceInfo) -> Unit,
    onPin: (String) -> Unit,
) {
    Column(Modifier.fillMaxSize()) {
        FlowRow(Modifier.padding(horizontal = 16.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            FILTERS.forEach { (f, label) ->
                FilterChip(selected = filter == f, onClick = { onFilter(f) }, label = { Text(label) })
            }
        }
        OutlinedTextField(
            search,
            onSearch,
            label = { Text("Search services") },
            singleLine = true,
            modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp),
        )
        if (shown.isEmpty()) {
            Text("No service matches.", color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(16.dp))
        }
        LazyColumn(contentPadding = PaddingValues(bottom = 24.dp)) {
            items(shown, key = { it.unit }) { s ->
                Row(
                    Modifier.fillMaxWidth().clickable { onPick(s) }.padding(start = 16.dp, end = 4.dp, top = 6.dp, bottom = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Box(Modifier.size(9.dp).background(stateColour(s), CircleShape))
                    Column(Modifier.weight(1f)) {
                        Text(
                            s.name,
                            fontWeight = if (s.failed) FontWeight.SemiBold else FontWeight.Normal,
                            color = if (s.failed) MaterialTheme.colorScheme.error else Color.Unspecified,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        Text(
                            s.state + if (s.enabled) " · starts at boot" else "",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    val on = s.unit in pinned
                    IconButton(onClick = { onPin(s.unit) }) {
                        Icon(
                            if (on) Icons.Filled.Star else Icons.Filled.StarBorder,
                            if (on) "Unpin ${s.name}" else "Pin ${s.name} to the top",
                            tint = if (on) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun stateColour(s: ServiceInfo): Color = when {
    s.failed -> MaterialTheme.colorScheme.error
    s.running -> Color(0xFF2A7B70)
    s.state == "inactive" || s.state == "exited" -> MaterialTheme.colorScheme.outline
    else -> Color(0xFFC79A2A)
}

@Composable
private fun StatusRows(rows: List<ServiceDetailRow>?) {
    if (rows == null) {
        Text("Reading the status…", color = MaterialTheme.colorScheme.onSurfaceVariant)
        return
    }
    Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        rows.forEach { r ->
            Row {
                Text(r.label, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.width(110.dp))
                Text(r.value, modifier = Modifier.weight(1f))
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
private fun LogsPane(
    lines: Int,
    onLines: (Int) -> Unit,
    follow: Boolean,
    onFollow: (Boolean) -> Unit,
    since: String,
    onSince: (String) -> Unit,
    until: String,
    onUntil: (String) -> Unit,
    search: String,
    onSearch: (String) -> Unit,
    onApply: () -> Unit,
    partial: Boolean,
    viaSudo: Boolean,
    shown: List<String>,
) {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            listOf(100, 200, 500, 1000).forEach { n ->
                FilterChip(selected = lines == n, onClick = { onLines(n) }, label = { Text("$n") })
            }
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Switch(checked = follow, onCheckedChange = onFollow)
                Text("Follow live")
            }
        }
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            OutlinedTextField(since, onSince, label = { Text("Since (-1h, today)") }, singleLine = true, modifier = Modifier.weight(1f))
            OutlinedTextField(until, onUntil, label = { Text("Until") }, singleLine = true, modifier = Modifier.weight(1f))
        }
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            OutlinedTextField(search, onSearch, label = { Text("Search the log") }, singleLine = true, modifier = Modifier.weight(1f))
            TextButton(onClick = onApply) { Text("Load") }
        }
        if (partial) {
            Text(
                if (viaSudo) {
                    "Read through sudo, as this user does not see the whole system journal."
                } else {
                    "This user does not see the whole system journal: save the host’s sudo password to read every line."
                },
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        Mono(if (shown.isEmpty()) "No log lines." else shown.joinToString("\n"))
    }
}

@Composable
private fun Mono(text: String) {
    SelectionContainer {
        Text(
            text,
            fontFamily = FontFamily.Monospace,
            fontSize = 12.sp,
            softWrap = false,
            modifier = Modifier
                .fillMaxWidth()
                .background(MaterialTheme.colorScheme.surfaceVariant, MaterialTheme.shapes.small)
                .verticalScroll(rememberScrollState())
                .horizontalScroll(rememberScrollState())
                .padding(10.dp),
        )
    }
}
