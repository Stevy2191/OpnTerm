// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.Card
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import io.github.stevy2191.opnterm.Screen
import io.github.stevy2191.opnterm.session.SessionStatus
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.opnterm_mobile.HostInfo
import uniffi.opnterm_mobile.HostMetricsInfo
import uniffi.opnterm_mobile.MetricsPoint

/** A read every 5 seconds while the screen shows, as the desktop's Metrics tab. */
private const val READ_EVERY_MS = 5_000L

/** Live points kept in memory: the last 10 minutes. */
private const val LIVE_SPAN_MS = 10 * 60_000L

/** The server's stored history is read again every minute. */
private const val HISTORY_EVERY_MS = 60_000L

/**
 * Host Metrics (#109): one host's CPU, load, memory and swap, disks,
 * network interfaces, uptime, OS and logins, read live over the host's own
 * command connection (directly or through the server, as the host is set),
 * with graphs of the last day when its server monitors it, else of the
 * live reads.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun MetricsScreen(state: AppState, host: HostInfo) {
    val conn = remember(host.id) { state.sessions.tmuxList(host) }
    DisposableEffect(conn) { onDispose { conn.session?.disconnect() } }
    val status by conn.status.collectAsStateWithLifecycle()
    val prompts by conn.prompts.collectAsStateWithLifecycle()
    var now by remember { mutableStateOf<HostMetricsInfo?>(null) }
    var live by remember { mutableStateOf<List<MetricsPoint>>(emptyList()) }
    var history by remember { mutableStateOf<List<MetricsPoint>>(emptyList()) }
    var note by remember { mutableStateOf<String?>(null) }
    var reading by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    BackHandler { state.go(Screen.Tools) }

    suspend fun read() {
        val session = conn.session ?: return
        if (reading) return
        reading = true
        val r = withContext(Dispatchers.IO) { runCatching { state.core.hostMetrics(session, host.id) } }
        reading = false
        r.onSuccess { m ->
            now = m
            note = m.noMetrics
            val cut = m.point.atMs - LIVE_SPAN_MS
            live = (live + m.point).filter { it.atMs >= cut }
        }.onFailure { note = it.message ?: it.toString() }
    }

    LaunchedEffect(status) {
        when (val st = status) {
            SessionStatus.Connected -> while (true) {
                read()
                delay(READ_EVERY_MS)
            }
            is SessionStatus.Closed -> note = st.reason
            SessionStatus.Connecting -> {}
        }
    }
    LaunchedEffect(host.id) {
        while (true) {
            history = withContext(Dispatchers.IO) { runCatching { state.core.hostMetricsHistory(host.id) }.getOrDefault(emptyList()) }
            delay(HISTORY_EVERY_MS)
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Metrics on ${host.name}", maxLines = 1, overflow = TextOverflow.Ellipsis) },
                navigationIcon = { IconButton(onClick = { state.go(Screen.Tools) }) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") } },
                actions = {
                    IconButton(onClick = { scope.launch { read() } }, modifier = Modifier.testTag("metrics-refresh")) {
                        Icon(Icons.Filled.Refresh, "Refresh")
                    }
                },
            )
        },
    ) { pad ->
        Column(
            Modifier.fillMaxSize().padding(pad).verticalScroll(rememberScrollState()).padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (status == SessionStatus.Connecting && now == null) {
                Text("Connecting to ${host.name}…", color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            note?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            val m = now ?: return@Column

            // Graphs: the server's last day where it has one, else the live reads.
            val stored = history.isNotEmpty()
            val points = if (stored) history + live.filter { it.atMs > (history.lastOrNull()?.atMs ?: 0L) } else live
            val span = if (stored) "Last 24 hours" else "Last 10 minutes, while open"
            // Without figures of its own (a Mac, a switch) or stored ones,
            // empty CPU and Memory cards would say nothing.
            val figures = m.foundAnything || stored
            if (figures) Card(Modifier.fillMaxWidth()) {
                Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    MetricTitle("CPU")
                    MetricFigure(m.cpu?.let { "%.0f %%".format(it) } ?: "—", m.cores?.let { "$it cores" + (m.cpuModel?.let { model -> ", $model" } ?: "") })
                    m.load?.let { MetricLine("Load", it) }
                    MetricGraph(points.map { it.atMs to it.cpu }, MaterialTheme.colorScheme.primary)
                    MetricCaption(span)
                }
            }
            if (figures) Card(Modifier.fillMaxWidth()) {
                Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    MetricTitle("Memory")
                    MetricFigure(m.memoryUsed?.let { "%.0f %%".format(it) } ?: "—", m.memory)
                    m.swap?.let { MetricLine("Swap", it) }
                    MetricGraph(points.map { it.atMs to it.mem }, MaterialTheme.colorScheme.tertiary)
                    MetricCaption(span)
                }
            }
            if (m.disks.isNotEmpty()) {
                Card(Modifier.fillMaxWidth()) {
                    Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        MetricTitle("Disks")
                        for (d in m.disks) {
                            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                                Text(d.mount, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                                Text("%.0f %%".format(d.used), fontWeight = FontWeight.Medium)
                            }
                            LinearProgressIndicator(
                                progress = { d.used / 100f },
                                modifier = Modifier.fillMaxWidth(),
                                color = if (d.used >= 90f) MaterialTheme.colorScheme.error else meterColor(),
                            )
                            MetricCaption(d.text)
                        }
                    }
                }
            }
            if (m.interfaces.isNotEmpty()) {
                Card(Modifier.fillMaxWidth()) {
                    Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        MetricTitle("Network")
                        for (i in m.interfaces) {
                            Text(i.name + (i.state?.let { " ($it)" } ?: ""), fontWeight = FontWeight.Medium)
                            if (i.addresses.isNotEmpty()) MetricCaption(i.addresses.joinToString(", "))
                            i.rates?.let { MetricCaption(it) }
                        }
                    }
                }
            }
            Card(Modifier.fillMaxWidth()) {
                Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    MetricTitle("System")
                    m.os?.let { MetricLine("OS", it) }
                    m.kernel?.let { MetricLine("Kernel", it) }
                    m.hostname?.let { MetricLine("Host name", it) }
                    m.uptime?.let { MetricLine("Up for", it) }
                }
            }
            Card(Modifier.fillMaxWidth()) {
                Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    MetricTitle("Logins")
                    m.loginsNote?.let { MetricCaption(it) }
                    for (l in m.logins) {
                        Text(l.user + (l.from?.let { " from $it" } ?: ""), fontWeight = FontWeight.Medium)
                        MetricCaption(if (l.stillLoggedIn) "${l.whenText}, still logged in" else l.whenText)
                    }
                }
            }
        }
    }
    prompts.firstOrNull()?.let { p -> PromptDialog(conn, p) }
}

@Composable
private fun MetricTitle(text: String) {
    Text(text, style = MaterialTheme.typography.titleMedium)
}

@Composable
private fun MetricFigure(big: String, small: String?) {
    Row(verticalAlignment = androidx.compose.ui.Alignment.Bottom, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(big, style = MaterialTheme.typography.headlineMedium)
        small?.let { Text(it, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(bottom = 4.dp)) }
    }
}

@Composable
private fun MetricLine(label: String, value: String) {
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Text(label, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(value)
    }
}

@Composable
private fun MetricCaption(text: String) {
    Text(text, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

/**
 * A line of percentages (0 to 100) over time; a missing figure breaks the
 * line. Nothing to draw with fewer than two points.
 */
@Composable
private fun MetricGraph(values: List<Pair<Long, Float?>>, colour: Color) {
    val known = values.filter { it.second != null }
    val grid = MaterialTheme.colorScheme.outlineVariant
    if (known.size < 2) {
        MetricCaption("The graph fills in as figures come in.")
        return
    }
    val start = values.first().first
    val end = values.last().first.coerceAtLeast(start + 1)
    Canvas(Modifier.fillMaxWidth().height(80.dp)) {
        fun x(t: Long) = (t - start).toFloat() / (end - start).toFloat() * size.width
        fun y(v: Float) = size.height - v.coerceIn(0f, 100f) / 100f * size.height
        for (level in listOf(0f, 50f, 100f)) {
            drawLine(grid, Offset(0f, y(level)), Offset(size.width, y(level)), strokeWidth = 1f)
        }
        val path = Path()
        var open = false
        for ((t, v) in values) {
            if (v == null) {
                open = false
                continue
            }
            if (open) path.lineTo(x(t), y(v)) else path.moveTo(x(t), y(v))
            open = true
        }
        drawPath(path, colour, style = Stroke(width = 2.dp.toPx()))
    }
}
