// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import android.net.Uri
import android.provider.OpenableColumns
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.InsertDriveFile
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material.icons.filled.CreateNewFolder
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.Link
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
import uniffi.opnterm_mobile.FileItem
import uniffi.opnterm_mobile.Files
import uniffi.opnterm_mobile.TransferListener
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
 * Files: the host's folders over SFTP, opened from an SSH session (its
 * questions come here as in the terminal). Tap a folder to open it, a file
 * to save it on the phone; long-press for Rename and Delete; Upload copies
 * a file from the phone into the folder shown.
 */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)
@Composable
fun FilesScreen(state: AppState, open: OpenSession, fromTools: Boolean) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val prompts by open.prompts.collectAsStateWithLifecycle()
    var files by remember { mutableStateOf<Files?>(null) }
    var path by rememberSaveable { mutableStateOf<String?>(null) }
    var entries by remember { mutableStateOf<List<FileItem>>(emptyList()) }
    var error by remember { mutableStateOf<String?>(null) }
    var loading by remember { mutableStateOf(true) }
    var transfer by remember { mutableStateOf<Transfer?>(null) }
    var naming by remember { mutableStateOf<FileItem?>(null) }
    var newFolder by remember { mutableStateOf(false) }
    var deleting by remember { mutableStateOf<FileItem?>(null) }
    var saving by remember { mutableStateOf<FileItem?>(null) }
    val back = { state.go(if (fromTools) Screen.Tools else Screen.Terminal(open.id)) }
    BackHandler {
        val p = path
        if (p != null && p != "/" && transfer == null) path = parentPath(p) else back()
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
            item.folder -> path = item.path
            item.link -> scope.launch {
                val folder = withContext(Dispatchers.IO) { runCatching { f.isFolder(item.path) }.getOrDefault(false) }
                if (folder) path = item.path else { saving = item; saveTo.launch(item.name) }
            }
            else -> { saving = item; saveTo.launch(remoteFileName(item.path)) }
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = {
                    Column {
                        Text("Files: ${open.host.name}", maxLines = 1, overflow = TextOverflow.Ellipsis)
                        path?.let {
                            Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                    }
                },
                navigationIcon = { IconButton(onClick = back) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") } },
                actions = {
                    val p = path
                    if (files != null && p != null) {
                        IconButton(enabled = p != "/" && transfer == null, onClick = { path = parentPath(p) }) {
                            Icon(Icons.Filled.ArrowUpward, "Up a folder")
                        }
                        IconButton(enabled = transfer == null, onClick = { newFolder = true }) { Icon(Icons.Filled.CreateNewFolder, "New folder") }
                        IconButton(enabled = transfer == null, onClick = { pick.launch(arrayOf("*/*")) }) { Icon(Icons.Filled.Upload, "Upload") }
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
            if (loading && transfer == null) LinearProgressIndicator(Modifier.fillMaxWidth())
            error?.let { Text(it, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(16.dp)) }
            LazyColumn(Modifier.fillMaxSize().testTag("files")) {
                items(entries, key = { it.path }) { item ->
                    var menu by remember { mutableStateOf(false) }
                    Box {
                        ListItem(
                            leadingContent = {
                                Icon(
                                    when {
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
                                enabled = transfer == null,
                                onClick = { openItem(item) },
                                onLongClick = { menu = true },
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
    prompts.firstOrNull()?.let { p -> PromptDialog(open, p) }
}

@Composable
private fun NameDialog(title: String, start: String, onClose: () -> Unit, onDone: (String) -> Unit) {
    var name by remember { mutableStateOf(start) }
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text(title) },
        text = { OutlinedTextField(value = name, onValueChange = { name = it }, singleLine = true, label = { Text("Name") }) },
        confirmButton = { TextButton(enabled = name.isNotBlank(), onClick = { onDone(name.trim()) }) { Text("OK") } },
        dismissButton = { TextButton(onClick = onClose) { Text("Cancel") } },
    )
}
