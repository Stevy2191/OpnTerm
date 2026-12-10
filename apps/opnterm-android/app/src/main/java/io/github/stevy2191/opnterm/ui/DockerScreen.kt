// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import android.content.Intent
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
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.ScrollableTabRow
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
import androidx.compose.ui.platform.LocalContext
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
import uniffi.opnterm_mobile.ContainerInfo
import uniffi.opnterm_mobile.DockerFilter
import uniffi.opnterm_mobile.DockerInspect
import uniffi.opnterm_mobile.DockerListing
import uniffi.opnterm_mobile.DockerLogLine
import uniffi.opnterm_mobile.DockerProject
import uniffi.opnterm_mobile.DockerProjectChoice
import uniffi.opnterm_mobile.DockerResourceKind
import uniffi.opnterm_mobile.DockerResources
import uniffi.opnterm_mobile.DockerRow
import uniffi.opnterm_mobile.HostInfo
import uniffi.opnterm_mobile.dockerActions
import uniffi.opnterm_mobile.dockerGrouped
import uniffi.opnterm_mobile.dockerLogsAdd
import uniffi.opnterm_mobile.dockerLogsFileName
import uniffi.opnterm_mobile.dockerLogsShown
import uniffi.opnterm_mobile.dockerProjectActions
import uniffi.opnterm_mobile.dockerPruneQuestion

/** Whether the host has the Docker tool turned on (#106). */
fun HostInfo.hasDocker(): Boolean =
    protocol == "ssh" && about.features.any { it.key == "docker" && it.on }

private sealed interface DockerState {
    data object Loading : DockerState
    data object NoDocker : DockerState
    data object Denied : DockerState
    data class Ready(val all: List<ContainerInfo>) : DockerState
}

private enum class Section(val title: String, val kind: DockerResourceKind?) {
    CONTAINERS("Containers", null),
    IMAGES("Images", DockerResourceKind.IMAGES),
    VOLUMES("Volumes", DockerResourceKind.VOLUMES),
    NETWORKS("Networks", DockerResourceKind.NETWORKS),
}

private enum class DPane(val title: String) { LOGS("Logs"), STATS("Stats"), INSPECT("Inspect") }

private val DFILTERS = listOf(
    DockerFilter.ALL to "All",
    DockerFilter.RUNNING to "Running",
    DockerFilter.STOPPED to "Stopped",
    DockerFilter.PROBLEMS to "Problems",
)

/** A question asked before an action: its title, body, button and what it does. */
private data class Asking(val title: String, val body: String, val button: String, val go: () -> Unit)

/**
 * A host's Docker (#106): containers grouped by Compose project, with
 * filters and search; container actions (Remove asks first) and project
 * actions (Down asks first); a container's logs (follow live, last N,
 * search, timestamps, share), live stats, inspect (environment values shown
 * when tapped) and Shell; and images, volumes and networks with prune. Over
 * its own command connection, as the tmux list; through sudo (the password
 * stays in the Rust core) when the user may not use Docker.
 */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
fun DockerScreen(state: AppState, host: HostInfo) {
    val conn = remember(host.id) { state.sessions.tmuxList(host) }
    DisposableEffect(conn) { onDispose { conn.session?.disconnect() } }
    val status by conn.status.collectAsStateWithLifecycle()
    val prompts by conn.prompts.collectAsStateWithLifecycle()
    val context = LocalContext.current
    var listing by remember { mutableStateOf<DockerState>(DockerState.Loading) }
    var sudo by remember { mutableStateOf(false) }
    var section by remember { mutableStateOf(Section.CONTAINERS) }
    var filter by remember { mutableStateOf(DockerFilter.ALL) }
    var search by remember { mutableStateOf("") }
    var selected by remember { mutableStateOf<ContainerInfo?>(null) }
    var pane by remember { mutableStateOf(DPane.LOGS) }
    var logs by remember { mutableStateOf<List<DockerLogLine>>(emptyList()) }
    var lines by remember { mutableStateOf(200) }
    var follow by remember { mutableStateOf(false) }
    var timestamps by remember { mutableStateOf(false) }
    var logSearch by remember { mutableStateOf("") }
    var stats by remember { mutableStateOf<List<DockerRow>?>(null) }
    var inspect by remember { mutableStateOf<DockerInspect?>(null) }
    var revealed by remember { mutableStateOf<Set<String>>(emptySet()) }
    var resources by remember { mutableStateOf<DockerResources?>(null) }
    var note by remember { mutableStateOf<Pair<String, Boolean>?>(null) }
    var asking by remember { mutableStateOf<Asking?>(null) }
    var busy by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    fun err(t: Throwable) = (t.message ?: t.toString()) to true
    fun back() {
        if (selected != null) {
            selected = null
            follow = false
        } else {
            state.go(Screen.Tools)
        }
    }
    BackHandler { back() }

    suspend fun loadResources() {
        val session = conn.session ?: return
        val all = (listing as? DockerState.Ready)?.all ?: emptyList()
        withContext(Dispatchers.IO) { runCatching { state.core.dockerResources(session, host.id, sudo, all) } }
            .onSuccess { resources = it }
            .onFailure { note = err(it) }
    }

    suspend fun reload() {
        val session = conn.session ?: return
        val r = withContext(Dispatchers.IO) { runCatching { state.core.dockerList(session, host.id, sudo) } }
        r.onSuccess { l ->
            when (l) {
                is DockerListing.NoDocker -> listing = DockerState.NoDocker
                is DockerListing.Denied -> listing = DockerState.Denied
                is DockerListing.Containers -> {
                    sudo = l.sudo
                    listing = DockerState.Ready(l.list)
                    selected = selected?.let { s -> l.list.find { it.name == s.name } ?: s }
                }
            }
        }.onFailure { note = err(it) }
        if (section != Section.CONTAINERS) loadResources()
    }

    suspend fun loadLogs(since: String?) {
        val s = selected ?: return
        val session = conn.session ?: return
        val r = withContext(Dispatchers.IO) {
            runCatching { state.core.dockerLogs(session, host.id, sudo, s.name, lines.toUInt(), since) }
        }
        r.onSuccess { l ->
            if (selected?.name != s.name) return
            logs = if (since == null) l else dockerLogsAdd(logs, l, 10_000u)
        }.onFailure { if (since == null) note = err(it) }
    }

    suspend fun loadPane() {
        val s = selected ?: return
        val session = conn.session ?: return
        when (pane) {
            DPane.LOGS -> loadLogs(null)
            DPane.STATS -> withContext(Dispatchers.IO) { runCatching { state.core.dockerStats(session, host.id, sudo, s.name) } }
                .onSuccess { if (selected?.name == s.name) stats = it }
            DPane.INSPECT -> withContext(Dispatchers.IO) { runCatching { state.core.dockerInspect(session, host.id, sudo, s.name) } }
                .onSuccess { if (selected?.name == s.name) inspect = it }
                .onFailure { note = err(it) }
        }
    }

    fun select(c: ContainerInfo) {
        selected = c
        logs = emptyList()
        stats = null
        inspect = null
        revealed = emptySet()
        follow = false
        note = null
        scope.launch { loadPane() }
    }

    /** Runs a change (`work` returns what to say), then lists again. */
    fun change(working: String, work: suspend () -> String) {
        busy = true
        note = working to false
        scope.launch {
            val r = withContext(Dispatchers.IO) { runCatching { work() } }
            note = r.fold({ it to false }, { err(it) })
            busy = false
            resources = null
            reload()
            if (selected != null) loadPane()
        }
    }

    /**
     * A held action, once approved (#110): whether it worked; null when it
     * could not run (the screen or its connection is gone).
     */
    suspend fun changeNow(working: String, work: suspend () -> String): Boolean? {
        if (!scope.isActive || conn.session == null) return null
        busy = true
        note = working to false
        val r = withContext(Dispatchers.IO) { runCatching { work() } }
        note = r.fold({ it to false }, { err(it) })
        busy = false
        resources = null
        if (scope.isActive) {
            scope.launch {
                reload()
                if (selected != null) loadPane()
            }
        }
        return r.isSuccess
    }

    LaunchedEffect(status) {
        when (val st = status) {
            SessionStatus.Connected -> reload()
            is SessionStatus.Closed -> note = st.reason to true
            SessionStatus.Connecting -> {}
        }
    }
    // The list every 10 seconds; stats or new log lines every 2.
    LaunchedEffect(status) {
        while (status == SessionStatus.Connected) {
            delay(10_000)
            if (!busy) reload()
        }
    }
    LaunchedEffect(follow, pane, selected?.name) {
        while (selected != null && (pane == DPane.STATS || (pane == DPane.LOGS && follow))) {
            delay(2_000)
            if (busy) continue
            if (pane == DPane.STATS) loadPane() else loadLogs(logs.lastOrNull()?.time)
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = {
                    Text(
                        selected?.let { "${it.name} on ${host.name}" } ?: "Docker on ${host.name}" + if (sudo) " (sudo)" else "",
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                },
                navigationIcon = { IconButton(onClick = { back() }) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") } },
                actions = {
                    if (listing is DockerState.Ready) {
                        IconButton(enabled = !busy, onClick = { scope.launch { reload(); loadPane() } }) { Icon(Icons.Filled.Refresh, "Refresh") }
                    }
                },
            )
        },
    ) { pad ->
        Column(Modifier.fillMaxSize().padding(pad)) {
            when (val l = listing) {
                DockerState.Loading -> if (note == null) {
                    Row(Modifier.fillMaxWidth().padding(24.dp), horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
                        CircularProgressIndicator(Modifier.padding(4.dp))
                        Text("Connecting to ${host.name}…")
                    }
                } else {
                    DNote(note)
                }
                DockerState.NoDocker -> Text(
                    "Docker is not installed on this host (no docker command).",
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(24.dp),
                )
                DockerState.Denied -> Column(Modifier.padding(24.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Text(
                        "This user may not use Docker. Save the host's sudo password in its editor (About) to use it through sudo, or add the user to the docker group.",
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    OutlinedButton(onClick = { scope.launch { reload() } }) { Text("Try again") }
                }
                is DockerState.Ready -> {
                    val s = selected
                    if (s == null) {
                        ScrollableTabRow(selectedTabIndex = section.ordinal, edgePadding = 8.dp) {
                            Section.entries.forEach { sec ->
                                Tab(selected = section == sec, onClick = {
                                    section = sec
                                    note = null
                                    if (sec.kind != null && resources == null) scope.launch { loadResources() }
                                }, text = { Text(sec.title) })
                            }
                        }
                        val kind = section.kind
                        if (kind == null) {
                            ContainerList(
                                l.all,
                                filter = filter,
                                onFilter = { filter = it },
                                search = search,
                                onSearch = { search = it },
                                note = note,
                                busy = busy,
                                onPick = { select(it) },
                                onProject = { p, a ->
                                    val go = {
                                        // Once approved, when a rule holds it (#110).
                                        val what = "${a.label} ${p.name}"
                                        val item = uniffi.opnterm_mobile.ApprovalItem(host.id, uniffi.opnterm_mobile.ApprovalAction.Project(p.name, a.action), what, "Compose project", null)
                                        state.guard(listOf(item), "$what on ${host.name}") {
                                            changeNow("$what…") {
                                                state.core.dockerProjectAction(conn.session!!, host.id, sudo, p, a.action)
                                            }
                                        }
                                    }
                                    val t = a.confirmTitle
                                    if (t != null) asking = Asking(t, a.confirmBody ?: "", a.label, go) else go()
                                },
                            )
                        } else {
                            ResourceList(
                                kind = kind,
                                resources = resources,
                                note = note,
                                busy = busy,
                                onPrune = {
                                    val q = dockerPruneQuestion(kind)
                                    asking = Asking(q.title, q.body, "Remove") {
                                        val what = "Remove unused ${kind.name.lowercase()}"
                                        val item = uniffi.opnterm_mobile.ApprovalItem(host.id, uniffi.opnterm_mobile.ApprovalAction.Prune(kind), what, "", null)
                                        state.guard(listOf(item), "$what on ${host.name}") {
                                            changeNow("Removing…") { state.core.dockerPrune(conn.session!!, host.id, sudo, kind) }
                                        }
                                    }
                                },
                            )
                        }
                    } else {
                        Column(Modifier.fillMaxSize().padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            val facts = buildList {
                                add(DockerRow("Image", s.image))
                                add(DockerRow("Status", s.status))
                                if (s.ports.isNotEmpty()) add(DockerRow("Ports", s.ports))
                                s.project?.let { p -> add(DockerRow("Compose", p.name + (s.service?.let { " · $it" } ?: ""))) }
                            }
                            Rows(facts)
                            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                dockerActions(s).forEach { a ->
                                    OutlinedButton(enabled = a.fits && !busy, onClick = {
                                        val go = {
                                            val what = "${a.label} ${s.name}"
                                            val item = uniffi.opnterm_mobile.ApprovalItem(host.id, uniffi.opnterm_mobile.ApprovalAction.Container(s.name, a.action), what, s.image, null)
                                            state.guard(listOf(item), "$what on ${host.name}") {
                                                changeNow("${a.label}…") { state.core.dockerAction(conn.session!!, host.id, sudo, s, a.action) }
                                            }
                                        }
                                        val t = a.confirmTitle
                                        if (t != null) asking = Asking(t, a.confirmBody ?: "", a.label, go) else go()
                                    }) { Text(a.label) }
                                }
                                Button(enabled = s.up && !s.paused, onClick = { state.connectContainerShell(host, s.name, sudo) }) { Text("Shell") }
                            }
                            DNote(note)
                            TabRow(selectedTabIndex = pane.ordinal) {
                                DPane.entries.forEach { p ->
                                    Tab(selected = pane == p, onClick = { pane = p; scope.launch { loadPane() } }, text = { Text(p.title) })
                                }
                            }
                            when (pane) {
                                DPane.LOGS -> {
                                    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                        listOf(100, 200, 500, 1000).forEach { n ->
                                            FilterChip(selected = lines == n, onClick = { lines = n; scope.launch { loadLogs(null) } }, label = { Text("$n") })
                                        }
                                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                            Switch(checked = follow, onCheckedChange = { follow = it })
                                            Text("Follow live")
                                        }
                                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                            Switch(checked = timestamps, onCheckedChange = { timestamps = it })
                                            Text("Timestamps")
                                        }
                                    }
                                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                        OutlinedTextField(logSearch, { logSearch = it }, label = { Text("Search the log") }, singleLine = true, modifier = Modifier.weight(1f))
                                        TextButton(onClick = {
                                            val text = dockerLogsShown(logs, "", timestamps).joinToString("\n")
                                            val send = Intent(Intent.ACTION_SEND)
                                                .setType("text/plain")
                                                .putExtra(Intent.EXTRA_SUBJECT, dockerLogsFileName(s.name))
                                                .putExtra(Intent.EXTRA_TEXT, text)
                                            context.startActivity(Intent.createChooser(send, null))
                                        }) { Text("Share") }
                                    }
                                    val shown = dockerLogsShown(logs, logSearch, timestamps)
                                    DMono(if (shown.isEmpty()) "No log lines." else shown.joinToString("\n"))
                                }
                                DPane.STATS -> {
                                    val st = stats
                                    if (st == null) {
                                        Text(if (s.up) "Reading the stats…" else "It is not running.", color = MaterialTheme.colorScheme.onSurfaceVariant)
                                    } else {
                                        Rows(st)
                                    }
                                }
                                DPane.INSPECT -> InspectPane(inspect, revealed) { k ->
                                    revealed = if (k in revealed) revealed - k else revealed + k
                                }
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
            title = { Text(a.title) },
            text = { Text(a.body) },
            confirmButton = { TextButton(onClick = { asking = null; a.go() }) { Text(a.button) } },
            dismissButton = { TextButton(onClick = { asking = null }) { Text("Cancel") } },
        )
    }
}

@Composable
private fun DNote(note: Pair<String, Boolean>?) {
    note?.let { (text, err) ->
        Text(
            text,
            style = MaterialTheme.typography.bodySmall,
            color = if (err) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ContainerList(
    all: List<ContainerInfo>,
    filter: DockerFilter,
    onFilter: (DockerFilter) -> Unit,
    search: String,
    onSearch: (String) -> Unit,
    note: Pair<String, Boolean>?,
    busy: Boolean,
    onPick: (ContainerInfo) -> Unit,
    onProject: (DockerProject, DockerProjectChoice) -> Unit,
) {
    val groups = dockerGrouped(all, filter, search)
    Column(Modifier.fillMaxSize()) {
        FlowRow(Modifier.padding(horizontal = 16.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            DFILTERS.forEach { (f, label) ->
                FilterChip(selected = filter == f, onClick = { onFilter(f) }, label = { Text(label) })
            }
        }
        OutlinedTextField(
            search,
            onSearch,
            label = { Text("Search containers") },
            singleLine = true,
            modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp),
        )
        Box(Modifier.padding(horizontal = 16.dp)) { DNote(note) }
        if (groups.isEmpty()) {
            Text(
                if (all.isEmpty()) "No containers on this host." else "No container matches.",
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(16.dp),
            )
        }
        LazyColumn(contentPadding = PaddingValues(bottom = 24.dp)) {
            for (g in groups) {
                val p = g.project
                if (p != null) {
                    item(key = "project:${p.name}") {
                        Column(Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, top = 10.dp)) {
                            Text(p.name, fontWeight = FontWeight.SemiBold)
                            FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                dockerProjectActions(p).forEach { a ->
                                    TextButton(enabled = !busy, onClick = { onProject(p, a) }) {
                                        Text(a.label)
                                    }
                                }
                            }
                        }
                    }
                } else if (groups.size > 1) {
                    item(key = "project:none") {
                        Text("Not in a project", fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(start = 16.dp, top = 10.dp))
                    }
                }
                items(g.containers, key = { it.id }) { c ->
                    Row(
                        Modifier.fillMaxWidth().clickable { onPick(c) }.padding(horizontal = 16.dp, vertical = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        Box(Modifier.size(9.dp).background(toneColour(c.tone), CircleShape))
                        Column(Modifier.weight(1f)) {
                            Text(
                                c.name,
                                fontWeight = if (c.problem) FontWeight.SemiBold else FontWeight.Normal,
                                color = if (c.problem) MaterialTheme.colorScheme.error else Color.Unspecified,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            val use = if (c.cpu != null && c.memory != null) " · ${c.cpu} · ${c.memory}" else ""
                            Text(
                                "${c.state} · ${c.uptime}$use",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun ResourceList(
    kind: DockerResourceKind,
    resources: DockerResources?,
    note: Pair<String, Boolean>?,
    busy: Boolean,
    onPrune: () -> Unit,
) {
    Column(Modifier.fillMaxSize().padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(
                "Sizes and what uses each one.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.weight(1f),
            )
            OutlinedButton(enabled = !busy, onClick = onPrune) { Text("Prune unused") }
        }
        DNote(note)
        val list = if (resources == null) null else when (kind) {
            DockerResourceKind.IMAGES -> resources.images
            DockerResourceKind.VOLUMES -> resources.volumes
            DockerResourceKind.NETWORKS -> resources.networks
        }
        if (list == null) {
            Text("Reading…", color = MaterialTheme.colorScheme.onSurfaceVariant)
        } else if (list.isEmpty()) {
            Text("None.", color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        if (list != null) LazyColumn(contentPadding = PaddingValues(bottom = 24.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            items(list, key = { it.name }) { r ->
                val unused = r.usedBy.isEmpty()
                val used = if (unused) "unused" else "used by ${r.usedBy.joinToString(", ")}"
                Column(
                    Modifier.fillMaxWidth()
                        .background(MaterialTheme.colorScheme.surfaceVariant, MaterialTheme.shapes.small)
                        .padding(10.dp),
                ) {
                    Text(r.name, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    Text(
                        listOf(r.size, r.detail, used).filter { it.isNotEmpty() }.joinToString(" · "),
                        style = MaterialTheme.typography.bodySmall,
                        color = if (unused) Color(0xFFC79A2A) else MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        }
    }
}

@Composable
private fun InspectPane(inspect: DockerInspect?, revealed: Set<String>, onReveal: (String) -> Unit) {
    if (inspect == null) {
        Text("Reading the container…", color = MaterialTheme.colorScheme.onSurfaceVariant)
        return
    }
    Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Rows(inspect.facts)
        Heading("Environment (tap to show a value)")
        inspect.env.forEach { e ->
            val shown = e.label in revealed
            Text(
                "${e.label}=" + if (shown) e.value else "••••••",
                fontFamily = FontFamily.Monospace,
                fontSize = 12.sp,
                modifier = Modifier.fillMaxWidth().clickable { onReveal(e.label) },
            )
        }
        Heading("Mounts")
        if (inspect.mounts.isEmpty()) Text("None.") else inspect.mounts.forEach { Text(it) }
        Heading("Networks")
        if (inspect.networks.isEmpty()) Text("None.") else inspect.networks.forEach { Text(it) }
        Heading("Labels")
        Rows(inspect.labels)
    }
}

@Composable
private fun Heading(text: String) {
    Text(text, style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 8.dp))
}

@Composable
private fun Rows(rows: List<DockerRow>) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        rows.forEach { r ->
            Row {
                Text(r.label, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.width(110.dp))
                Text(r.value, modifier = Modifier.weight(1f))
            }
        }
    }
}

@Composable
private fun toneColour(tone: String): Color = when (tone) {
    "err" -> MaterialTheme.colorScheme.error
    "ok" -> Color(0xFF2A7B70)
    "warn" -> Color(0xFFC79A2A)
    else -> MaterialTheme.colorScheme.outline
}

@Composable
private fun DMono(text: String) {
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
