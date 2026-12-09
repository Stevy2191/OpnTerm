// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import android.net.Uri
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Add
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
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
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import io.github.stevy2191.opnterm.AppState
import io.github.stevy2191.opnterm.Screen
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.opnterm_mobile.DestinationInfo
import uniffi.opnterm_mobile.RunDetail
import uniffi.opnterm_mobile.RunInput
import uniffi.opnterm_mobile.RunSummary
import uniffi.opnterm_mobile.RunTargetChoice
import uniffi.opnterm_mobile.ScriptInfo

/** The "at once" choices. */
private val RUN_PARALLEL = listOf(1, 2, 4, 8, 16, 32)

@Composable
private fun runTone(tone: String): Color = when (tone) {
    "ok" -> Color(0xFF2E7D32)
    "bad" -> MaterialTheme.colorScheme.error
    "busy" -> MaterialTheme.colorScheme.primary
    else -> MaterialTheme.colorScheme.onSurfaceVariant
}

/**
 * Running scripts on hosts (#19): the runs of this phone, a run's hosts
 * with their output and Cancel, and a new run (the script, hosts, its
 * parameters, sudo and how many hosts at once). `scriptId`: start with a
 * new run of that script.
 */
@OptIn(ExperimentalMaterial3Api::class, androidx.compose.foundation.layout.ExperimentalLayoutApi::class)
@Composable
fun RunsScreen(state: AppState, scriptId: String?) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var runs by remember { mutableStateOf<List<RunSummary>>(emptyList()) }
    var shown by remember { mutableStateOf<String?>(null) }
    var detail by remember { mutableStateOf<RunDetail?>(null) }
    var host by remember { mutableStateOf(0) }
    var creating by remember { mutableStateOf(scriptId != null) }
    var note by remember { mutableStateOf<Pair<String, Boolean>?>(null) }

    // The form.
    var scripts by remember { mutableStateOf<List<ScriptInfo>>(emptyList()) }
    var script by remember { mutableStateOf(scriptId) }
    var targets by remember { mutableStateOf<List<RunTargetChoice>>(emptyList()) }
    val checked = remember { mutableStateMapOf<String, Boolean>() }
    val values = remember { mutableStateMapOf<String, String>() }
    var sudo by remember { mutableStateOf(false) }
    var sudoPassword by remember { mutableStateOf("") }
    var parallel by remember { mutableStateOf(4) }
    var destinations by remember { mutableStateOf<List<DestinationInfo>>(emptyList()) }
    var destination by remember { mutableStateOf<String?>(null) }

    fun back() {
        when {
            creating && runs.isNotEmpty() -> creating = false
            shown != null && !creating -> { shown = null; detail = null }
            else -> state.go(Screen.Tools)
        }
    }
    BackHandler { back() }

    // While the screen is shown: the list and the open run, every second.
    LaunchedEffect(Unit) {
        scripts = withContext(Dispatchers.IO) { runCatching { state.core.scripts() }.getOrDefault(emptyList()) }
        destinations = withContext(Dispatchers.IO) { runCatching { state.core.destinations() }.getOrDefault(emptyList()) }
        while (true) {
            val id = shown
            val (l, d) = withContext(Dispatchers.IO) {
                state.core.runs() to id?.let { state.core.runDetail(it) }
            }
            runs = l
            detail = d
            if (l.isEmpty() && shown == null) creating = true
            delay(1000)
        }
    }
    LaunchedEffect(script) {
        val s = script ?: return@LaunchedEffect
        targets = withContext(Dispatchers.IO) { runCatching { state.core.runTargets(s) }.getOrDefault(emptyList()) }
        checked.keys.retainAll(targets.map { it.hostId }.toSet())
        values.clear()
    }

    var saving by remember { mutableStateOf<Triple<String, Int, String>?>(null) }
    val saveTo = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("text/plain")) { uri: Uri? ->
        val f = saving
        saving = null
        if (uri == null || f == null) return@rememberLauncherForActivityResult
        scope.launch {
            val r = withContext(Dispatchers.IO) {
                runCatching {
                    val file = state.core.runFile(f.first, f.second.toUInt(), f.third) ?: error("The file is gone.")
                    context.contentResolver.openOutputStream(uri, "wt")!!.use { it.write(file.bytes) }
                    file.name
                }
            }
            note = r.fold({ "Saved $it." to false }, { (it.message ?: it.toString()) to true })
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = {
                    Text(
                        when {
                            creating -> "New run"
                            detail != null -> detail!!.run.title
                            else -> "Runs"
                        },
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                },
                navigationIcon = {
                    IconButton(onClick = { back() }) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") }
                },
                actions = {
                    if (!creating) {
                        IconButton(onClick = { creating = true; note = null }) { Icon(Icons.Filled.Add, "New run") }
                    }
                },
            )
        },
    ) { pad ->
        val d = detail
        when {
            creating -> {
                val current = scripts.find { it.id == script }
                val onHost = current?.warning != null
                val missing = targets.count { checked[it.hostId] == true && !it.hasSudoPassword }
                Column(
                    Modifier.fillMaxSize().padding(pad).verticalScroll(rememberScrollState()).padding(16.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    note?.let { (t, err) -> RunsNote(t, err) }
                    Text("Script", style = MaterialTheme.typography.titleSmall)
                    if (scripts.isEmpty()) {
                        Text("No scripts yet. Import or make one in Scripts.", style = MaterialTheme.typography.bodySmall)
                    }
                    androidx.compose.foundation.layout.FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        for (s in scripts) {
                            FilterChip(
                                selected = script == s.id,
                                onClick = { script = s.id },
                                label = { Text("${s.name} · ${s.kindLabel}") },
                            )
                        }
                    }
                    current?.let {
                        Text(
                            it.warning ?: "A device script types its commands into a terminal session on each host, " +
                                "and keeps the files it writes on this phone.",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    if (current != null) {
                        Text("Hosts (${checked.count { it.value }} checked)", style = MaterialTheme.typography.titleSmall)
                        if (targets.isEmpty()) {
                            Text("No host can run it.", style = MaterialTheme.typography.bodySmall)
                        }
                        for ((folder, hosts) in targets.groupBy { it.folder }) {
                            val all = hosts.all { checked[it.hostId] == true }
                            Row(
                                Modifier.fillMaxWidth().clickable {
                                    for (h in hosts) checked[h.hostId] = !all
                                },
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Checkbox(all, { v -> for (h in hosts) checked[h.hostId] = v })
                                Text(folder.ifBlank { "No folder" }, fontWeight = FontWeight.SemiBold)
                            }
                            for (h in hosts) {
                                Row(
                                    Modifier.fillMaxWidth().padding(start = 24.dp).clickable {
                                        checked[h.hostId] = checked[h.hostId] != true
                                    },
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Checkbox(checked[h.hostId] == true, { v -> checked[h.hostId] = v })
                                    Column {
                                        Text(h.name)
                                        Text(h.address, style = MaterialTheme.typography.bodySmall)
                                    }
                                }
                            }
                        }
                        for (p in current.params) {
                            OutlinedTextField(
                                values[p.name] ?: "",
                                { values[p.name] = it },
                                Modifier.fillMaxWidth(),
                                label = { Text(if (p.description.isBlank()) p.name else "${p.name} (${p.description})") },
                                singleLine = true,
                            )
                        }
                        if (onHost) {
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                Switch(sudo, { sudo = it })
                                Text("  Run with sudo (as root)")
                            }
                            if (sudo && missing > 0) {
                                OutlinedTextField(
                                    sudoPassword,
                                    { sudoPassword = it },
                                    Modifier.fillMaxWidth(),
                                    label = {
                                        Text(
                                            if (missing == 1) "Sudo password (1 host without a saved one)"
                                            else "Sudo password ($missing hosts without a saved one)",
                                        )
                                    },
                                    singleLine = true,
                                    visualTransformation = PasswordVisualTransformation(),
                                )
                            }
                        }
                        Text("Hosts at once", style = MaterialTheme.typography.titleSmall)
                        Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                            for (n in RUN_PARALLEL) {
                                FilterChip(selected = parallel == n, onClick = { parallel = n }, label = { Text("$n") })
                            }
                        }
                        val ws = current.workspaceId
                        val usable = destinations.filter { it.workspaceId == ws }
                        if (usable.isNotEmpty()) {
                            Text(
                                if (onHost) "Save each host's output to" else "Save files to",
                                style = MaterialTheme.typography.titleSmall,
                            )
                            androidx.compose.foundation.layout.FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                FilterChip(
                                    selected = destination == null,
                                    onClick = { destination = null },
                                    label = { Text(if (onHost) "Nowhere" else "This phone (Save each file)") },
                                )
                                for (dst in usable) {
                                    FilterChip(
                                        selected = destination == dst.id,
                                        onClick = { destination = dst.id },
                                        label = { Text(dst.name) },
                                    )
                                }
                            }
                            usable.find { it.id == destination }?.let {
                                Text(
                                    "${it.summary} · ${it.keep}",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                        }
                        Button(
                            enabled = checked.any { it.value },
                            onClick = {
                                if (onHost && sudo && missing > 0 && sudoPassword.isEmpty()) {
                                    note = "Type the sudo password: some of the hosts have none saved." to true
                                } else {
                                    val ids = targets.map { it.hostId }.filter { checked[it] == true }
                                    val input = RunInput(
                                        current.id,
                                        ids,
                                        current.params.associate { it.name to (values[it.name] ?: "") },
                                        onHost && sudo,
                                        sudoPassword.ifEmpty { null },
                                        parallel.toUInt(),
                                        destination?.takeIf { d -> usable.any { it.id == d } },
                                    )
                                    sudoPassword = ""
                                    scope.launch {
                                        val r = withContext(Dispatchers.IO) { runCatching { state.core.startRun(input) } }
                                        r.onSuccess { id ->
                                            note = null
                                            shown = id
                                            host = 0
                                            creating = false
                                            detail = withContext(Dispatchers.IO) { state.core.runDetail(id) }
                                        }.onFailure { note = (it.message ?: it.toString()) to true }
                                    }
                                }
                            },
                        ) { Text("Run") }
                    }
                }
            }
            shown != null && d != null -> {
                val h = d.hosts.getOrNull(host)
                Column(
                    Modifier.fillMaxSize().padding(pad).padding(16.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    note?.let { (t, err) -> RunsNote(t, err) }
                    Text(
                        listOfNotNull(d.run.outcome, d.run.detail, d.run.took, d.run.counts).joinToString(" · "),
                        color = runTone(d.run.tone),
                        style = MaterialTheme.typography.bodySmall,
                    )
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        if (d.run.live) {
                            Button(onClick = {
                                scope.launch { withContext(Dispatchers.IO) { state.core.cancelRun(d.run.id) } }
                            }) { Text("Cancel") }
                        } else {
                            d.run.scriptId?.let { sid ->
                                OutlinedButton(onClick = { script = sid; creating = true }) { Text("Run again") }
                            }
                            OutlinedButton(onClick = {
                                scope.launch {
                                    withContext(Dispatchers.IO) { state.core.deleteRun(d.run.id) }
                                    shown = null
                                    detail = null
                                }
                            }) { Text("Delete", color = MaterialTheme.colorScheme.error) }
                        }
                    }
                    LazyColumn(Modifier.fillMaxWidth().heightIn(max = 220.dp)) {
                        items(d.hosts.size) { i ->
                            val t = d.hosts[i]
                            ListItem(
                                leadingContent = {
                                    Box(Modifier.size(10.dp).background(runTone(t.tone), CircleShape))
                                },
                                headlineContent = { Text(t.name, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                                supportingContent = { Text(t.summary, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                                modifier = Modifier
                                    .clickable { host = i }
                                    .background(if (i == host) MaterialTheme.colorScheme.secondaryContainer else Color.Transparent),
                            )
                        }
                    }
                    if (h != null) {
                        if (h.files.isNotEmpty()) {
                            Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                for (f in h.files) {
                                    OutlinedButton(onClick = {
                                        saving = Triple(d.run.id, host, f)
                                        saveTo.launch(f)
                                    }) { Text("Save $f") }
                                }
                            }
                        }
                        SelectionContainer(
                            Modifier.fillMaxWidth().weight(1f)
                                .background(MaterialTheme.colorScheme.surfaceVariant)
                                .verticalScroll(rememberScrollState())
                                .padding(8.dp),
                        ) {
                            Text(
                                h.log.ifEmpty { if (d.run.live) "Waiting for output…" else "No output." },
                                fontFamily = FontFamily.Monospace,
                                style = MaterialTheme.typography.bodySmall,
                            )
                        }
                    }
                }
            }
            else -> LazyColumn(Modifier.fillMaxSize().padding(pad)) {
                note?.let { (t, err) -> item { RunsNote(t, err) } }
                items(runs, key = { it.id }) { r ->
                    ListItem(
                        headlineContent = { Text(r.title, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                        supportingContent = {
                            Text("${r.outcome} · ${r.counts}", color = runTone(r.tone), maxLines = 1, overflow = TextOverflow.Ellipsis)
                        },
                        modifier = Modifier.clickable { shown = r.id; host = 0; note = null },
                    )
                }
            }
        }
    }
}

@Composable
private fun RunsNote(text: String, error: Boolean) {
    Text(
        text,
        Modifier.padding(vertical = 6.dp),
        color = if (error) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.primary,
        style = MaterialTheme.typography.bodySmall,
    )
}
