// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.foundation.text.KeyboardOptions
import io.github.stevy2191.opnterm.AppState
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.isActive
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import uniffi.opnterm_mobile.ApprovalAction
import uniffi.opnterm_mobile.ApprovalItem
import uniffi.opnterm_mobile.HostInfo
import uniffi.opnterm_mobile.JobInfo
import uniffi.opnterm_mobile.JobInput
import uniffi.opnterm_mobile.JobsFilter
import uniffi.opnterm_mobile.JobsKind
import uniffi.opnterm_mobile.JobsListing
import uniffi.opnterm_mobile.Session
import uniffi.opnterm_mobile.jobCronPreview
import uniffi.opnterm_mobile.jobApprovalLine
import uniffi.opnterm_mobile.jobDeleteConfirm
import uniffi.opnterm_mobile.jobInputLine
import uniffi.opnterm_mobile.jobInputDefaults
import uniffi.opnterm_mobile.jobsShown

private val JOB_FILTERS = listOf(
    JobsFilter.ALL to "All",
    JobsFilter.FAILED to "Failed",
    JobsFilter.PAUSED to "Paused",
)

private val JOB_KINDS = listOf(
    JobsKind.HOURLY to "Hourly",
    JobsKind.DAILY to "Daily",
    JobsKind.WEEKLY to "Weekly",
    JobsKind.MONTHLY to "Monthly",
    JobsKind.CUSTOM to "Custom",
)

/** The weekday chips, Monday first; the numbers are cron's (Sunday is 0). */
private val DAY_CHIPS = listOf("Mo" to 1, "Tu" to 2, "We" to 3, "Th" to 4, "Fr" to 5, "Sa" to 6, "Su" to 0)

/** What the New / Edit sheet is open for. */
private sealed interface JobSheet {
    data object New : JobSheet
    data class Edit(val job: JobInfo) : JobSheet
}

/**
 * A host's scheduled jobs (page 6): crontabs, /etc/cron.d and systemd timers
 * over the Services screen's own command connection. Run now, Pause and
 * Resume work for every job; Edit and Delete (which asks first) for crontab
 * jobs only. Root goes through the host's sudo password, which stays in the
 * Rust core. Every call runs off the main thread.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun JobsPane(
    state: AppState,
    host: HostInfo,
    session: () -> Session?,
    connected: Boolean,
    refreshKey: Int,
) {
    var listing by remember { mutableStateOf<JobsListing?>(null) }
    var asRoot by remember { mutableStateOf(false) }
    var filter by remember { mutableStateOf(JobsFilter.ALL) }
    var search by remember { mutableStateOf("") }
    var note by remember { mutableStateOf<Pair<String, Boolean>?>(null) }
    var busy by remember { mutableStateOf(false) }
    var sheet by remember { mutableStateOf<JobSheet?>(null) }
    var deleting by remember { mutableStateOf<JobInfo?>(null) }
    val scope = rememberCoroutineScope()

    suspend fun reload() {
        val s = session() ?: return
        val r = withContext(Dispatchers.IO) { runCatching { state.core.jobsList(s, host.id, asRoot) } }
        r.onSuccess { listing = it }.onFailure { note = (it.message ?: it.toString()) to true }
    }

    /**
     * One write, once approved when a rule holds it (a Service action; the
     * approvers read `text`, the job's cron line): what it said is the note;
     * the list is read again either way. `label` is the note's, `title` the
     * request's. Returns whether it worked; null when it could not run (the
     * screen or its connection is gone).
     */
    suspend fun changeNow(label: String, call: (Session) -> String): Boolean? {
        if (!scope.isActive) return null
        val s = session() ?: return null
        busy = true
        note = "$label…" to false
        val r = withContext(Dispatchers.IO) { runCatching { call(s) } }
        note = r.fold({ it to false }, { (it.message ?: it.toString()) to true })
        reload()
        busy = false
        return r.isSuccess
    }

    fun change(label: String, title: String, text: String, call: (Session) -> String) {
        if (session() == null) return
        val item = ApprovalItem(host.id, ApprovalAction.Job, title, "", text)
        state.guard(listOf(item), "$title on ${host.name}") { changeNow(label, call) }
    }

    LaunchedEffect(connected, refreshKey, asRoot) {
        if (connected) reload()
    }
    LaunchedEffect(connected) {
        while (connected) {
            delay(15_000)
            if (!busy && sheet == null && deleting == null) reload()
        }
    }

    val l = listing
    Column(Modifier.fillMaxSize()) {
        if (l == null) {
            if (note == null) {
                Row(
                    Modifier.fillMaxWidth().padding(24.dp),
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    CircularProgressIndicator(Modifier.padding(4.dp))
                    Text("Reading the scheduled jobs on ${host.name}…")
                }
            } else {
                NoteText(note)
            }
            return@Column
        }
        FlowRow(
            Modifier.padding(horizontal = 16.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            JOB_FILTERS.forEach { (f, label) ->
                FilterChip(selected = filter == f, onClick = { filter = f }, label = { Text(label) })
            }
            Button(enabled = !busy, onClick = { sheet = JobSheet.New }) { Text("+ New job") }
        }
        if (l.counts.isNotEmpty()) {
            Text(
                l.counts,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 2.dp),
            )
        }
        OutlinedTextField(
            search,
            { search = it },
            label = { Text("Search jobs") },
            singleLine = true,
            modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp),
        )
        // Other users' crontabs: never an error wall, a note and the way to read them.
        if (l.needsSudo && asRoot) {
            Text(
                "needs sudo: the saved sudo password was refused, so other users' crontabs are not shown. Check it in the host's editor (About).",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp),
            )
        }
        if (l.needsSudo && !asRoot) {
            Row(Modifier.padding(horizontal = 16.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(
                    if (host.about.hasSudoPassword) {
                        "needs sudo: other users' crontabs are not shown."
                    } else {
                        "needs sudo: other users' crontabs are not shown. Save the host's sudo password in its editor (About) to read them."
                    },
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.weight(1f),
                )
                if (host.about.hasSudoPassword) {
                    TextButton(enabled = !busy, onClick = { asRoot = true }) { Text("Read with sudo") }
                }
            }
        }
        note?.let { Column(Modifier.padding(horizontal = 16.dp)) { NoteText(it) } }
        val shown = jobsShown(l.jobs, filter, search)
        if (shown.isEmpty()) {
            Text(
                if (l.jobs.isEmpty()) "No scheduled jobs on this host." else "No job matches.",
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(16.dp),
            )
        }
        LazyColumn(Modifier.weight(1f), contentPadding = PaddingValues(bottom = 24.dp)) {
            // The index is in the key: two jobs with the same marker cannot crash the list.
            itemsIndexed(shown, key = { i, it -> "$i:" + it.id + it.sourceKind + it.sourceName + it.occurrence }) { _, j ->
                JobRow(
                    j,
                    busy = busy,
                    onRunNow = { change("Starting ${j.name}", "Run ${j.name}", jobApprovalLine(j)) { state.core.jobRunNow(it, host.id, j) } },
                    onPause = { change("Pausing ${j.name}", "Pause ${j.name}", jobApprovalLine(j)) { state.core.jobPause(it, host.id, j) } },
                    onResume = { change("Resuming ${j.name}", "Resume ${j.name}", jobApprovalLine(j)) { state.core.jobResume(it, host.id, j) } },
                    onEdit = { sheet = JobSheet.Edit(j) },
                    onDelete = { deleting = j },
                )
            }
            item {
                Text(
                    "Reads crontabs, /etc/cron.d and systemd timers. Results come from the journal and syslog.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(16.dp),
                )
            }
        }
    }

    sheet?.let { sh ->
        JobSheetPanel(
            sh,
            host = host,
            busy = busy,
            onCancel = { sheet = null },
            onSave = { input, onError ->
                if (session() == null) {
                    onError("The connection to ${host.name} is closed.")
                } else {
                    // The cron line the approvers read; an input that makes no line is said now.
                    val line = runCatching { jobInputLine(input, (sh as? JobSheet.Edit)?.job) }
                    line.onFailure { onError(it.message ?: it.toString()) }
                    line.onSuccess { text ->
                        val title = when (sh) {
                            JobSheet.New -> "Add ${input.name}"
                            is JobSheet.Edit -> "Edit ${sh.job.name}"
                        }
                        val item = ApprovalItem(host.id, ApprovalAction.Job, title, "", text)
                        state.guard(listOf(item), "$title on ${host.name}") {
                            val s = session()
                            if (!scope.isActive || s == null) {
                                null
                            } else {
                                busy = true
                                val r = withContext(Dispatchers.IO) {
                                    runCatching {
                                        when (sh) {
                                            JobSheet.New -> state.core.jobAdd(s, host.id, input)
                                            is JobSheet.Edit -> state.core.jobEdit(s, host.id, sh.job, input)
                                        }
                                    }
                                }
                                r.onSuccess {
                                    note = it to false
                                    sheet = null
                                }.onFailure { onError(it.message ?: it.toString()) }
                                reload()
                                busy = false
                                r.isSuccess
                            }
                        }
                    }
                }
            },
        )
    }
    deleting?.let { j ->
        val q = jobDeleteConfirm(j)
        AlertDialog(
            onDismissRequest = { deleting = null },
            title = { Text(q.getOrNull(0) ?: "Delete ${j.name}?") },
            text = { Text(q.getOrNull(1) ?: "") },
            confirmButton = {
                TextButton(onClick = {
                    deleting = null
                    change("Deleting ${j.name}", "Delete ${j.name}", jobApprovalLine(j)) { state.core.jobDelete(it, host.id, j) }
                }) { Text("Delete") }
            },
            dismissButton = { TextButton(onClick = { deleting = null }) { Text("Cancel") } },
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun JobRow(
    j: JobInfo,
    busy: Boolean,
    onRunNow: () -> Unit,
    onPause: () -> Unit,
    onResume: () -> Unit,
    onEdit: () -> Unit,
    onDelete: () -> Unit,
) {
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Text(
            j.name,
            fontWeight = if (j.failed) FontWeight.SemiBold else FontWeight.Normal,
            color = when {
                j.failed -> MaterialTheme.colorScheme.error
                j.paused -> muted
                else -> MaterialTheme.colorScheme.onSurface
            },
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Text(
            j.command,
            fontFamily = FontFamily.Monospace,
            fontSize = 12.sp,
            color = muted,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Text("${j.scheduleWords} · ${j.sourceLabel}", style = MaterialTheme.typography.bodySmall, color = muted)
        Text(
            "${j.lastText} · next ${j.nextText}",
            style = MaterialTheme.typography.bodySmall,
            color = if (j.failed) MaterialTheme.colorScheme.error else muted,
        )
        FlowRow(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            if (j.paused) {
                OutlinedButton(enabled = !busy, onClick = onResume) { Text("Resume") }
            } else {
                OutlinedButton(enabled = !busy, onClick = onRunNow) { Text("Run now") }
                TextButton(enabled = !busy, onClick = onPause) { Text("Pause") }
            }
            // cron.d files and timers are not ours to rewrite: no Edit or Delete.
            if (j.editable) {
                TextButton(enabled = !busy, onClick = onEdit) { Text("Edit") }
                TextButton(enabled = !busy, onClick = onDelete) { Text("Delete") }
            }
        }
    }
}

/** The New / Edit sheet: name, command, when it runs, who runs it, alert. */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
private fun JobSheetPanel(
    sheet: JobSheet,
    host: HostInfo,
    busy: Boolean,
    onCancel: () -> Unit,
    onSave: (JobInput, (String) -> Unit) -> Unit,
) {
    val editing = (sheet as? JobSheet.Edit)?.job
    val d = remember(sheet) { editing?.let { jobInputDefaults(it) } }
    var name by remember(sheet) { mutableStateOf(editing?.name ?: "") }
    var command by remember(sheet) { mutableStateOf(editing?.command ?: "") }
    var kind by remember(sheet) { mutableStateOf(d?.kind ?: JobsKind.DAILY) }
    var days by remember(sheet) { mutableStateOf(d?.days?.map { it.toInt() } ?: listOf(0)) }
    var hour by remember(sheet) { mutableStateOf((d?.hour?.toInt() ?: 4).toString()) }
    var minute by remember(sheet) { mutableStateOf((d?.minute?.toInt() ?: 0).toString()) }
    var dom by remember(sheet) { mutableStateOf((d?.dayOfMonth?.toInt() ?: 1).toString()) }
    var custom by remember(sheet) { mutableStateOf(d?.custom ?: "") }
    var asRoot by remember(sheet) { mutableStateOf(false) }
    // Per job, kept in the crontab line; the host's Scheduled job alerts stays the master switch.
    var alert by remember(sheet) { mutableStateOf(editing?.alert ?: true) }
    var error by remember(sheet) { mutableStateOf<String?>(null) }

    // Out-of-range numbers become 255 so the core says what is wrong.
    val input = JobInput(
        name = name.trim(),
        command = command.trim(),
        kind = kind,
        days = days.map { it.toByte() }.toByteArray(),
        hour = hour.trim().toUByteOrNull() ?: 255.toUByte(),
        minute = minute.trim().toUByteOrNull() ?: 255.toUByte(),
        dayOfMonth = dom.trim().toUByteOrNull() ?: 255.toUByte(),
        custom = custom.trim(),
        asRoot = asRoot,
        alert = alert,
    )
    val preview = remember(input) { runCatching { jobCronPreview(input) } }
    val valid = input.name.isNotEmpty() && input.command.isNotEmpty() && preview.isSuccess

    ModalBottomSheet(
        onDismissRequest = onCancel,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        modifier = Modifier.testTag("job-sheet"),
    ) {
        Column(
            Modifier.fillMaxWidth().imePadding().verticalScroll(rememberScrollState()).padding(horizontal = 16.dp).padding(bottom = 16.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(if (editing == null) "New scheduled job" else "Edit scheduled job", style = MaterialTheme.typography.titleLarge)
            OutlinedTextField(name, { name = it }, label = { Text("Name") }, singleLine = true, modifier = Modifier.fillMaxWidth())
            OutlinedTextField(
                command,
                { command = it },
                label = { Text("Command") },
                singleLine = true,
                textStyle = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
                modifier = Modifier.fillMaxWidth(),
            )
            Text("Runs", style = MaterialTheme.typography.titleSmall)
            FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                JOB_KINDS.forEach { (k, label) ->
                    FilterChip(selected = kind == k, onClick = { kind = k }, label = { Text(label) })
                }
            }
            if (kind == JobsKind.WEEKLY) {
                FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    DAY_CHIPS.forEach { (label, n) ->
                        FilterChip(
                            selected = n in days,
                            onClick = { days = if (n in days) days - n else days + n },
                            label = { Text(label) },
                        )
                    }
                }
            }
            if (kind == JobsKind.MONTHLY) {
                OutlinedTextField(
                    dom,
                    { dom = it },
                    label = { Text("Day of month") },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                    modifier = Modifier.fillMaxWidth(),
                )
            }
            if (kind == JobsKind.CUSTOM) {
                OutlinedTextField(
                    custom,
                    { custom = it },
                    label = { Text("Cron expression (5 fields)") },
                    singleLine = true,
                    textStyle = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
                    modifier = Modifier.fillMaxWidth(),
                )
            } else {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    if (kind != JobsKind.HOURLY) {
                        OutlinedTextField(
                            hour,
                            { hour = it },
                            label = { Text("Hour") },
                            singleLine = true,
                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                            modifier = Modifier.weight(1f),
                        )
                    }
                    OutlinedTextField(
                        minute,
                        { minute = it },
                        label = { Text(if (kind == JobsKind.HOURLY) "At minute" else "Minute") },
                        singleLine = true,
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                        modifier = Modifier.weight(1f),
                    )
                }
            }
            preview.fold(
                { Text("cron: $it", fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodySmall) },
                { Text(it.message ?: it.toString(), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error) },
            )
            // The user of an existing job cannot change; only new jobs choose.
            if (editing == null) {
                Text("Run as", style = MaterialTheme.typography.titleSmall)
                FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    FilterChip(selected = !asRoot, onClick = { asRoot = false }, label = { Text(host.username?.takeIf { it.isNotBlank() } ?: "this user") })
                    FilterChip(
                        selected = asRoot,
                        enabled = host.about.hasSudoPassword,
                        onClick = { asRoot = true },
                        label = { Text("root (sudo)") },
                    )
                }
                if (!host.about.hasSudoPassword) {
                    Text(
                        "To run as root, save the host's sudo password in its editor (About).",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            Row(verticalAlignment = Alignment.CenterVertically) {
                Checkbox(alert, { alert = it })
                Text("Alert me if it fails")
            }
            Text(
                "Needs Scheduled job alerts turned on for this host. " +
                    "A failed run is recorded in the host's system log (opnterm-job).",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            error?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error) }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                TextButton(onClick = onCancel) { Text("Cancel") }
                Button(
                    enabled = valid && !busy,
                    onClick = {
                        error = null
                        onSave(input) { error = it }
                    },
                ) { Text(if (editing == null) "Add job" else "Save") }
            }
        }
    }
}
