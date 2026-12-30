// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import android.net.Uri
import android.provider.OpenableColumns
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.InsertDriveFile
import androidx.compose.material.icons.filled.Archive
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.CreateNewFolder
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.Link
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Upload
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Scaffold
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
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import io.github.stevy2191.opnterm.Screen
import io.github.stevy2191.opnterm.session.OpenSession
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.opnterm_mobile.ArchiveFormat
import uniffi.opnterm_mobile.FileItem
import uniffi.opnterm_mobile.Files
import uniffi.opnterm_mobile.TransferListener
import uniffi.opnterm_mobile.archiveKind
import uniffi.opnterm_mobile.archiveSuggest
import uniffi.opnterm_mobile.extractFolder
import uniffi.opnterm_mobile.parentPath
import uniffi.opnterm_mobile.remoteFileName

/** A copy under way: what, how far, how big (when known). */
private data class Transfer(val name: String, val done: Long, val total: Long?)

private fun size(bytes: Long): String = when {
    bytes < 1024 -> "$bytes B"
    bytes < 1024 * 1024 -> "${bytes / 1024} KB"
    bytes < 1024L * 1024 * 1024 -> "%.1f MB".format(bytes / 1048576.0)
    else -> "%.1f GB".format(bytes / 1073741824.0)
}

/**
 * The folders Back returns to, after going from the folder `from` to `to`:
 * the way here, from the folder Files opened in. Back there leaves, so
 * returning to it by any way starts over.
 */
internal fun trailAfter(trail: List<String>, from: String?, to: String): List<String> = when {
    from == null || from == to -> trail
    trail.firstOrNull() == to -> emptyList()
    else -> trail + from
}

/**
 * Files: the host's folders over SFTP, opened from an SSH session (its
 * questions come here as in the terminal). Tap a folder to open it, a file
 * to save it on the phone; long-press for Rename and Delete; Upload copies
 * a file from the phone into the folder shown. The phone's Back returns to
 * the folder before, and leaves from the one Files opened in; the up arrow
 * goes to the parent.
 */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)
@Composable
fun FilesScreen(state: AppState, open: OpenSession, fromTools: Boolean) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val prompts by open.prompts.collectAsStateWithLifecycle()
    var files by remember { mutableStateOf<Files?>(null) }
    var path by rememberSaveable { mutableStateOf<String?>(null) }
    var trail by rememberSaveable { mutableStateOf(listOf<String>()) }
    val showHidden by state.showHidden.collectAsStateWithLifecycle()
    var more by remember { mutableStateOf(false) }
    var entries by remember { mutableStateOf<List<FileItem>>(emptyList()) }
    var error by remember { mutableStateOf<String?>(null) }
    var loading by remember { mutableStateOf(true) }
    var transfer by remember { mutableStateOf<Transfer?>(null) }
    var naming by remember { mutableStateOf<FileItem?>(null) }
    var newFolder by remember { mutableStateOf(false) }
    var deleting by remember { mutableStateOf<FileItem?>(null) }
    var saving by remember { mutableStateOf<FileItem?>(null) }
    // Compress and Extract: the items chosen (paths), the dialog's items,
    // what is running on the host, and why it failed.
    var selected by remember { mutableStateOf<Set<String>>(emptySet()) }
    var compressing by remember { mutableStateOf<List<FileItem>?>(null) }
    var working by remember { mutableStateOf<String?>(null) }
    var archiveError by remember { mutableStateOf<String?>(null) }
    val busy = transfer != null || working != null
    val back = { state.go(if (fromTools) Screen.Tools else Screen.Terminal(open.id)) }
    fun openFolder(to: String) {
        trail = trailAfter(trail, path, to)
        path = to
    }
    BackHandler {
        when {
            selected.isNotEmpty() -> selected = emptySet()
            trail.isNotEmpty() && !busy -> {
                path = trail.last()
                trail = trail.dropLast(1)
            }
            else -> back()
        }
    }

    fun load(p: String) {
        val f = files ?: return
        loading = true
        scope.launch {
            val r = withContext(Dispatchers.IO) { runCatching { f.list(p) } }
            r.onSuccess { entries = it; error = null }.onFailure { error = it.message }
            loading = false
        }
    }

    // Open SFTP once; close it on leaving.
    LaunchedEffect(open.id) {
        val r = withContext(Dispatchers.IO) {
            runCatching {
                val f = open.session!!.openFiles()
                // The host's "Files open in" folder (#103), else home.
                f to (path ?: uniffi.opnterm_mobile.filesStart(open.host.about.filesPath, f.home()))
            }
        }
        r.onSuccess { (f, home) -> files = f; path = home }
            .onFailure { error = it.message; loading = false }
    }
    DisposableEffect(open.id) {
        onDispose {
            val f = files
            if (f != null) {
                f.cancel()
                kotlin.concurrent.thread { runCatching { f.disconnect(); f.close() } }
            }
        }
    }
    LaunchedEffect(files, path) { path?.let { load(it) } }
    LaunchedEffect(path) { selected = emptySet() }

    // Runs Compress or Extract on the host, then shows the folder again.
    fun archiveRun(label: String, done: String, work: (Files) -> Unit) {
        val f = files ?: return
        working = label
        scope.launch {
            val r = withContext(Dispatchers.IO) { runCatching { work(f) } }
            working = null
            r.onSuccess { state.toast(done) }.onFailure { archiveError = it.message ?: it.toString() }
            path?.let { load(it) }
        }
    }

    fun extract(item: FileItem, folder: String?) {
        val dir = path ?: return
        archiveRun("Extracting ${item.name}", "${item.name} extracted") { it.extract(dir, item.name, folder) }
    }

    fun toggle(item: FileItem) {
        selected = if (item.path in selected) selected - item.path else selected + item.path
    }

    fun copy(name: String, total: Long?, work: (TransferListener) -> String) {
        transfer = Transfer(name, 0, total)
        val listener = object : TransferListener {
            override fun onProgress(done: ULong) {
                scope.launch { transfer = transfer?.copy(done = done.toLong()) }
            }
        }
        scope.launch {
            val r = withContext(Dispatchers.IO) { runCatching { work(listener) } }
            transfer = null
            r.onSuccess { state.toast(it) }.onFailure { state.toast(it.message ?: it.toString()) }
            path?.let { load(it) }
        }
    }

    val saveTo = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("*/*")) { uri: Uri? ->
        val item = saving
        saving = null
        val f = files
        if (uri == null || item == null || f == null) return@rememberLauncherForActivityResult
        copy(item.name, item.size?.toLong()) { l ->
            context.contentResolver.openFileDescriptor(uri, "wt")!!.use { pfd ->
                f.download(item.path, "/proc/self/fd/${pfd.fd}", l)
            }
            "Saved ${item.name}"
        }
    }
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri: Uri? ->
        val f = files
        val dir = path
        if (uri == null || f == null || dir == null) return@rememberLauncherForActivityResult
        var name = "upload"
        var total: Long? = null
        context.contentResolver.query(uri, null, null, null, null)?.use { c ->
            if (c.moveToFirst()) {
                c.getColumnIndex(OpenableColumns.DISPLAY_NAME).takeIf { it >= 0 }?.let { name = c.getString(it) ?: name }
                c.getColumnIndex(OpenableColumns.SIZE).takeIf { it >= 0 && !c.isNull(it) }?.let { total = c.getLong(it) }
            }
        }
        copy(name, total) { l ->
            context.contentResolver.openFileDescriptor(uri, "r")!!.use { pfd ->
                f.upload("/proc/self/fd/${pfd.fd}", dir, name, l)
            }
            "Uploaded $name"
        }
    }

    fun openItem(item: FileItem) {
        val f = files ?: return
        when {
            item.folder -> openFolder(item.path)
            item.link -> scope.launch {
                val folder = withContext(Dispatchers.IO) { runCatching { f.isFolder(item.path) }.getOrDefault(false) }
                if (folder) openFolder(item.path) else { saving = item; saveTo.launch(item.name) }
            }
            else -> { saving = item; saveTo.launch(remoteFileName(item.path)) }
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = {
                    Column {
                        Text(
                            if (selected.isNotEmpty()) "${selected.size} selected" else "Files: ${open.host.name}",
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        path?.let {
                            Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                    }
                },
                navigationIcon = { IconButton(onClick = back) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") } },
                actions = {
                    val p = path
                    if (files != null && selected.isNotEmpty()) {
                        IconButton(enabled = !busy, onClick = {
                            compressing = entries.filter { it.path in selected }
                        }) { Icon(Icons.Filled.Archive, "Compress the selected items") }
                        IconButton(onClick = { selected = emptySet() }) { Icon(Icons.Filled.Close, "Clear the selection") }
                    } else if (files != null && p != null) {
                        IconButton(enabled = p != "/" && !busy, onClick = { openFolder(parentPath(p)) }) {
                            Icon(Icons.Filled.ArrowUpward, "Up a folder")
                        }
                        IconButton(enabled = !busy, onClick = { newFolder = true }) { Icon(Icons.Filled.CreateNewFolder, "New folder") }
                        IconButton(enabled = !busy, onClick = { pick.launch(arrayOf("*/*")) }) { Icon(Icons.Filled.Upload, "Upload") }
                        Box {
                            IconButton(onClick = { more = true }) { Icon(Icons.Filled.MoreVert, "More") }
                            DropdownMenu(expanded = more, onDismissRequest = { more = false }) {
                                DropdownMenuItem(
                                    text = { Text("Show hidden files") },
                                    leadingIcon = { if (showHidden) Icon(Icons.Filled.Check, "On") },
                                    onClick = { more = false; state.setShowHidden(!showHidden) },
                                )
                            }
                        }
                    }
                },
            )
        },
    ) { pad ->
        Column(Modifier.fillMaxSize().padding(pad)) {
            transfer?.let { t ->
                Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp)) {
                    Text(
                        "${t.name}: ${size(t.done)}" + (t.total?.let { " of ${size(it)}" } ?: ""),
                        style = MaterialTheme.typography.bodySmall,
                    )
                    val total = t.total
                    if (total != null && total > 0) {
                        LinearProgressIndicator(progress = { (t.done.toFloat() / total).coerceIn(0f, 1f) }, modifier = Modifier.fillMaxWidth())
                    } else {
                        LinearProgressIndicator(Modifier.fillMaxWidth())
                    }
                    TextButton(onClick = { files?.cancel() }) { Text("Cancel") }
                }
            }
            working?.let { w ->
                Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp)) {
                    Text("$w on the host\u2026", style = MaterialTheme.typography.bodySmall)
                    LinearProgressIndicator(Modifier.fillMaxWidth())
                }
            }
            if (loading && !busy) LinearProgressIndicator(Modifier.fillMaxWidth())
            error?.let { Text(it, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(16.dp)) }
            val shown = if (showHidden) entries else entries.filterNot { it.name.startsWith(".") }
            LazyColumn(Modifier.fillMaxSize().testTag("files")) {
                if (shown.isEmpty() && !loading && error == null && files != null) {
                    item {
                        Text(
                            if (entries.isEmpty()) "This folder is empty." else "Only hidden files here. Show them from the menu at the top.",
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.padding(16.dp),
                        )
                    }
                }
                items(shown, key = { it.path }) { item ->
                    var menu by remember { mutableStateOf(false) }
                    Box {
                        ListItem(
                            leadingContent = {
                                Icon(
                                    when {
                                        item.path in selected -> Icons.Filled.CheckCircle
                                        item.folder -> Icons.Filled.Folder
                                        item.link -> Icons.Filled.Link
                                        else -> Icons.AutoMirrored.Filled.InsertDriveFile
                                    },
                                    null,
                                )
                            },
                            headlineContent = { Text(item.name, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                            supportingContent = if (!item.folder && item.size != null) {
                                { Text(size(item.size!!.toLong())) }
                            } else {
                                null
                            },
                            modifier = Modifier.combinedClickable(
                                enabled = !busy,
                                onClick = { if (selected.isNotEmpty()) toggle(item) else openItem(item) },
                                onLongClick = { if (selected.isNotEmpty()) toggle(item) else menu = true },
                            ),
                        )
                        DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                            if (!item.folder) {
                                DropdownMenuItem(text = { Text("Save to phone") }, onClick = {
                                    menu = false
                                    saving = item
                                    saveTo.launch(item.name)
                                })
                            }
                            DropdownMenuItem(text = { Text("Select") }, onClick = { menu = false; selected = setOf(item.path) })
                            DropdownMenuItem(text = { Text("Compress\u2026") }, onClick = { menu = false; compressing = listOf(item) })
                            if (!item.folder && archiveKind(item.name) != null) {
                                DropdownMenuItem(text = { Text("Extract here") }, onClick = { menu = false; extract(item, null) })
                                val folder = extractFolder(item.name)
                                DropdownMenuItem(
                                    text = { Text("Extract to \u201c$folder\u201d") },
                                    onClick = { menu = false; extract(item, folder) },
                                )
                            }
                            DropdownMenuItem(text = { Text("Rename") }, onClick = { menu = false; naming = item })
                            DropdownMenuItem(text = { Text("Delete") }, onClick = { menu = false; deleting = item })
                        }
                    }
                }
            }
        }
    }

    fun run(done: String, work: (Files) -> Unit) {
        val f = files ?: return
        scope.launch {
            val r = withContext(Dispatchers.IO) { runCatching { work(f) } }
            r.onSuccess { state.toast(done) }.onFailure { state.toast(it.message ?: it.toString()) }
            path?.let { load(it) }
        }
    }

    naming?.let { item ->
        NameDialog("Rename", item.name, onClose = { naming = null }) { name ->
            naming = null
            run("Renamed to $name") { it.rename(item.path, name) }
        }
    }
    if (newFolder) {
        NameDialog("New folder", "", onClose = { newFolder = false }) { name ->
            newFolder = false
            val dir = path ?: return@NameDialog
            run("Folder $name made") { it.newFolder(dir, name) }
        }
    }
    deleting?.let { item ->
        AlertDialog(
            onDismissRequest = { deleting = null },
            title = { Text("Delete ${item.name}?") },
            text = { Text(if (item.folder) "The folder and everything in it are deleted from the host." else "The file is deleted from the host.") },
            confirmButton = {
                TextButton(onClick = {
                    deleting = null
                    run("${item.name} deleted") { it.delete(item.path, item.folder) }
                }) { Text("Delete", color = MaterialTheme.colorScheme.error) }
            },
            dismissButton = { TextButton(onClick = { deleting = null }) { Text("Cancel") } },
        )
    }
    compressing?.let { chosen ->
        CompressDialog(chosen, onClose = { compressing = null }) { name, format ->
            compressing = null
            selected = emptySet()
            val dir = path ?: return@CompressDialog
            archiveRun("Compressing to $name", "$name made") { it.compress(dir, chosen.map { c -> c.name }, name, format) }
        }
    }
    archiveError?.let { e ->
        AlertDialog(
            onDismissRequest = { archiveError = null },
            title = { Text("It didn\u2019t work") },
            text = { Text(e) },
            confirmButton = { TextButton(onClick = { archiveError = null }) { Text("OK") } },
        )
    }
    prompts.firstOrNull()?.let { p -> PromptDialog(open, p) }
}

/** Compress: ZIP or gzipped tar, and the archive's name (made in the same folder). */
@Composable
private fun CompressDialog(items: List<FileItem>, onClose: () -> Unit, onDone: (String, ArchiveFormat) -> Unit) {
    val names = items.map { it.name }
    var format by remember { mutableStateOf(ArchiveFormat.ZIP) }
    var name by remember { mutableStateOf(archiveSuggest(names, ArchiveFormat.ZIP)) }
    var edited by remember { mutableStateOf(false) }
    fun choose(f: ArchiveFormat) {
        format = f
        if (!edited) name = archiveSuggest(names, f)
    }
    FormDialog(
        onDismissRequest = onClose,
        title = { Text(if (items.size == 1) "Compress ${items[0].name}" else "Compress ${items.size} items") },
        text = {
            Column {
                listOf(ArchiveFormat.ZIP to "ZIP (.zip)", ArchiveFormat.TAR_GZ to "Gzipped tar (.tar.gz)").forEach { (f, l) ->
                    Row(
                        Modifier.fillMaxWidth().clickable { choose(f) }.padding(vertical = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        RadioButton(selected = format == f, onClick = { choose(f) })
                        Text(l)
                    }
                }
                OutlinedTextField(
                    value = name,
                    onValueChange = { name = it; edited = true },
                    singleLine = true,
                    label = { Text("Archive name") },
                )
                Text(
                    "Made on the host with its own zip or tar, next to the items. Nothing is overwritten.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(top = 8.dp),
                )
            }
        },
        confirmButton = { TextButton(enabled = name.isNotBlank(), onClick = { onDone(name.trim(), format) }) { Text("Compress") } },
        dismissButton = { TextButton(onClick = onClose) { Text("Cancel") } },
    )
}

@Composable
private fun NameDialog(title: String, start: String, onClose: () -> Unit, onDone: (String) -> Unit) {
    var name by remember { mutableStateOf(start) }
    FormDialog(
        onDismissRequest = onClose,
        title = { Text(title) },
        text = { OutlinedTextField(value = name, onValueChange = { name = it }, singleLine = true, label = { Text("Name") }) },
        confirmButton = { TextButton(enabled = name.isNotBlank(), onClick = { onDone(name.trim()) }) { Text("OK") } },
        dismissButton = { TextButton(onClick = onClose) { Text("Cancel") } },
    )
}
