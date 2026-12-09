// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import android.net.Uri
import android.provider.OpenableColumns
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.FileOpen
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.OffsetMapping
import androidx.compose.ui.text.input.TransformedText
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import io.github.stevy2191.opnterm.AppState
import io.github.stevy2191.opnterm.Screen
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.opnterm_mobile.ScriptInfo
import uniffi.opnterm_mobile.ScriptInput
import uniffi.opnterm_mobile.scriptColours
import uniffi.opnterm_mobile.scriptKinds
import uniffi.opnterm_mobile.scriptParams
import uniffi.opnterm_mobile.scriptWarning

/** The largest file Import reads (the library takes 128 KiB; a UTF-16 file is twice its text). */
private const val MAX_READ = 512 * 1024

/** Colours the editor's text as a script of `kind` (the text itself is unchanged). */
private class ScriptColours(private val kind: String, private val colours: Map<String, SpanStyle>) :
    VisualTransformation {
    override fun filter(text: AnnotatedString): TransformedText {
        val b = AnnotatedString.Builder(text.text)
        for (s in scriptColours(kind, text.text)) {
            val style = colours[s.token] ?: continue
            val end = minOf(s.end.toInt(), text.length)
            if (s.start.toInt() < end) b.addStyle(style, s.start.toInt(), end)
        }
        return TransformedText(b.toAnnotatedString(), OffsetMapping.Identity)
    }

    override fun equals(other: Any?) = other is ScriptColours && other.kind == kind
    override fun hashCode() = kind.hashCode()
}

/** The script library (#18): list, Import, New, then edit, Duplicate, Export and Delete. */
@OptIn(ExperimentalMaterial3Api::class, androidx.compose.foundation.layout.ExperimentalLayoutApi::class)
@Composable
fun ScriptsScreen(state: AppState) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var list by remember { mutableStateOf<List<ScriptInfo>>(emptyList()) }
    var editing by remember { mutableStateOf<ScriptInfo?>(null) }
    var name by remember { mutableStateOf("") }
    var description by remember { mutableStateOf("") }
    var kind by remember { mutableStateOf("bash") }
    var body by remember { mutableStateOf("") }
    var note by remember { mutableStateOf<Pair<String, Boolean>?>(null) }
    var confirm by remember { mutableStateOf<String?>(null) }
    var deleting by remember { mutableStateOf(false) }
    val kinds = remember { scriptKinds() }
    val scheme = MaterialTheme.colorScheme
    val colours = remember(scheme) {
        mapOf(
            "comment" to SpanStyle(color = scheme.onSurfaceVariant, fontStyle = FontStyle.Italic),
            "string" to SpanStyle(color = Color(0xFF2E7D32)),
            "keyword" to SpanStyle(color = scheme.primary),
            "variable" to SpanStyle(color = Color(0xFFB26A00)),
            "number" to SpanStyle(color = Color(0xFFB26A00)),
            "param" to SpanStyle(color = scheme.error, fontWeight = FontWeight.SemiBold),
        )
    }

    fun dirty(): Boolean {
        val e = editing ?: return false
        return e.name != name || e.description != description || e.kind != kind || e.body != body
    }

    fun load(s: ScriptInfo?) {
        editing = s
        name = s?.name ?: ""
        description = s?.description ?: ""
        kind = s?.kind ?: "bash"
        body = s?.body ?: ""
    }

    suspend fun reload(show: String? = null) {
        val r = withContext(Dispatchers.IO) { runCatching { state.core.scripts() } }
        r.onSuccess { l ->
            list = l
            val id = show ?: editing?.id
            if (id != null) load(l.find { it.id == id })
        }.onFailure { note = (it.message ?: it.toString()) to true }
    }

    fun call(done: String?, show: (String) -> String? = { null }, f: () -> String) {
        scope.launch {
            val r = withContext(Dispatchers.IO) { runCatching(f) }
            r.onSuccess { id ->
                note = done?.let { it to false }
                reload(show(id))
            }.onFailure { note = (it.message ?: it.toString()) to true }
        }
    }

    var afterLeave by remember { mutableStateOf<(() -> Unit)?>(null) }
    // Runs `then`, after asking about unsaved changes.
    fun leave(then: () -> Unit) {
        if (dirty()) {
            afterLeave = then
            confirm = "leave"
        } else {
            then()
        }
    }
    fun back() {
        if (editing != null) leave { load(null) } else state.go(Screen.Tools)
    }
    BackHandler { back() }
    LaunchedEffect(Unit) { reload() }

    val pick = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris: List<Uri> ->
        if (uris.isEmpty()) return@rememberLauncherForActivityResult
        scope.launch {
            val done = mutableListOf<String>()
            val failed = mutableListOf<String>()
            var last: String? = null
            for (uri in uris) {
                val file = displayName(context, uri) ?: "script"
                val r = withContext(Dispatchers.IO) {
                    runCatching {
                        val bytes = context.contentResolver.openInputStream(uri)!!.use { input ->
                            val out = java.io.ByteArrayOutputStream()
                            val buf = ByteArray(16 * 1024)
                            while (true) {
                                val n = input.read(buf)
                                if (n < 0) break
                                out.write(buf, 0, n)
                                if (out.size() > MAX_READ) error("$file is too large to be a script")
                            }
                            out.toByteArray()
                        }
                        state.core.importScript(null, file, bytes)
                    }
                }
                r.onSuccess { last = it; done += file }.onFailure { failed += "$file: ${it.message ?: it}" }
            }
            val lines = mutableListOf<String>()
            if (done.isNotEmpty()) lines += "Imported ${done.joinToString(", ")}."
            lines += failed
            note = lines.joinToString(" ") to failed.isNotEmpty()
            reload(if (editing == null || !dirty()) last else null)
        }
    }
    var exporting by remember { mutableStateOf<String?>(null) }
    val saveTo = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("*/*")) { uri: Uri? ->
        val id = exporting
        exporting = null
        if (uri == null || id == null) return@rememberLauncherForActivityResult
        scope.launch {
            val r = withContext(Dispatchers.IO) {
                runCatching {
                    val f = state.core.exportScript(id)
                    context.contentResolver.openOutputStream(uri, "wt")!!.use { it.write(f.bytes) }
                    f.name
                }
            }
            note = r.fold({ "Exported $it." to false }, { (it.message ?: it.toString()) to true })
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = {
                    val e = editing
                    Text(
                        if (e == null) "Scripts" else (name.ifBlank { "Untitled" } + if (dirty()) " •" else ""),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                },
                navigationIcon = {
                    IconButton(onClick = { back() }) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") }
                },
                actions = {
                    if (editing == null) {
                        IconButton(onClick = { pick.launch(arrayOf("*/*")) }) { Icon(Icons.Filled.FileOpen, "Import") }
                        IconButton(onClick = {
                            call("Made a new script.", show = { it }) { state.core.newScript(null, "New script", "bash") }
                        }) { Icon(Icons.Filled.Add, "New script") }
                    }
                },
            )
        },
    ) { pad ->
        val e = editing
        if (e == null) {
            LazyColumn(Modifier.fillMaxSize().padding(pad)) {
                note?.let { (t, err) ->
                    item { NoteLine(t, err) }
                }
                if (list.isEmpty()) {
                    item {
                        Text(
                            "No scripts yet. Import your .sh, .ps1, .py or .rhai files, or make a new one.",
                            Modifier.padding(16.dp),
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
                items(list, key = { it.id }) { s ->
                    ListItem(
                        headlineContent = { Text(s.name, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                        supportingContent = {
                            val line = listOf(s.kindLabel, s.description, s.workspace).filter { it.isNotBlank() }
                            Text(line.joinToString(" · "), maxLines = 1, overflow = TextOverflow.Ellipsis)
                        },
                        modifier = Modifier.clickable { note = null; load(s) },
                    )
                }
            }
        } else {
            val params = remember(kind, body) { scriptParams(kind, body) }
            Column(
                Modifier.fillMaxSize().padding(pad).verticalScroll(rememberScrollState()).padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                note?.let { (t, err) -> NoteLine(t, err) }
                Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedButton(enabled = !dirty(), onClick = { state.go(Screen.Runs(e.id)) }) { Text("Run on…") }
                    Button(enabled = dirty(), onClick = {
                        val input = ScriptInput(e.id, null, name, description, kind, body, e.profile)
                        call("Saved ${name.trim()}.") { state.core.saveScript(input) }
                    }) { Text("Save") }
                    OutlinedButton(enabled = dirty(), onClick = { load(e) }) { Text("Revert") }
                    OutlinedButton(onClick = {
                        leave { call("Made a copy.", show = { it }) { state.core.duplicateScript(e.id) } }
                    }) { Text("Duplicate") }
                    OutlinedButton(onClick = { exporting = e.id; saveTo.launch(e.exportName) }) { Text("Export") }
                    OutlinedButton(onClick = { deleting = true }) {
                        Text("Delete", color = MaterialTheme.colorScheme.error)
                    }
                }
                OutlinedTextField(name, { name = it }, Modifier.fillMaxWidth(), label = { Text("Name") }, singleLine = true)
                OutlinedTextField(
                    description, { description = it }, Modifier.fillMaxWidth(),
                    label = { Text("Description") }, singleLine = true,
                )
                androidx.compose.foundation.layout.FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    for (k in kinds) {
                        FilterChip(selected = kind == k.key, onClick = { kind = k.key }, label = { Text(k.label) })
                    }
                }
                Text(
                    "Parameters: " + if (params.isEmpty()) "none." else params.joinToString(", ") {
                        if (it.description.isBlank()) "{${it.name}}" else "{${it.name}} (${it.description})"
                    },
                    style = MaterialTheme.typography.bodySmall,
                )
                Text(
                    listOfNotNull(e.exportName, e.size, scriptWarning(kind))
                        .joinToString(" · "),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                val transform = remember(kind, colours) { ScriptColours(kind, colours) }
                OutlinedTextField(
                    body,
                    { body = it },
                    Modifier.fillMaxWidth().heightIn(min = 240.dp),
                    label = { Text("Script") },
                    textStyle = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
                    visualTransformation = transform,
                )
            }
        }
    }

    if (confirm == "leave") {
        AlertDialog(
            onDismissRequest = { confirm = null },
            title = { Text("Drop your changes to ${editing?.name}?") },
            text = { Text("They were not saved.") },
            confirmButton = {
                TextButton(onClick = {
                    confirm = null
                    afterLeave?.invoke()
                    afterLeave = null
                }) { Text("Drop changes") }
            },
            dismissButton = { TextButton(onClick = { confirm = null; afterLeave = null }) { Text("Keep editing") } },
        )
    }
    val e = editing
    if (deleting && e != null) {
        AlertDialog(
            onDismissRequest = { deleting = false },
            title = { Text("Delete ${e.name}?") },
            text = { Text("The script is deleted from this workspace, here and on the devices it syncs to.") },
            confirmButton = {
                TextButton(onClick = {
                    deleting = false
                    load(null)
                    call("Deleted ${e.name}.") { state.core.deleteScript(e.id); "" }
                }) { Text("Delete", color = MaterialTheme.colorScheme.error) }
            },
            dismissButton = { TextButton(onClick = { deleting = false }) { Text("Cancel") } },
        )
    }
}

@Composable
private fun NoteLine(text: String, error: Boolean) {
    Text(
        text,
        Modifier.padding(horizontal = 16.dp, vertical = 6.dp),
        color = if (error) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.primary,
        style = MaterialTheme.typography.bodySmall,
    )
}

/** The file's name, as the picker shows it. */
private fun displayName(context: android.content.Context, uri: Uri): String? =
    context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
        if (c.moveToFirst()) c.getString(0) else null
    } ?: uri.lastPathSegment
