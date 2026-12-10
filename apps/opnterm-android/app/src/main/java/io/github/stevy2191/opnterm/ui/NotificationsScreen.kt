// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.text.format.DateUtils
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Inbox
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Card
import androidx.compose.material3.Checkbox
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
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
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import io.github.stevy2191.opnterm.Screen
import io.github.stevy2191.opnterm.notify.UnifiedPushSetup
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.opnterm_mobile.NoticeItem
import uniffi.opnterm_mobile.PushChoices
import uniffi.opnterm_mobile.newPushTopic
import uniffi.opnterm_mobile.pushKinds

/**
 * The ntfy link that subscribes the ntfy app to `topic` on `ntfyUrl`
 * (ntfy://host[:port]/topic, with ?secure=false for an http:// server).
 */
private fun ntfyLink(ntfyUrl: String, topic: String): String {
    val u = Uri.parse(ntfyUrl)
    val host = u.host ?: return "ntfy://ntfy.sh/$topic"
    val port = if (u.port > 0) ":${u.port}" else ""
    val plain = if (u.scheme == "http") "?secure=false" else ""
    return "ntfy://$host$port/$topic$plain"
}

/** Settings > Notifications (#111): a section per linked server. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun NotificationsScreen(state: AppState, activity: FragmentActivity) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var choices by remember { mutableStateOf<List<PushChoices>?>(null) }
    // What a section's last action said (a test's result, an error).
    val notes = remember { mutableStateMapOf<String, String>() }
    var wanted by remember { mutableStateOf(UnifiedPushSetup.wanted(context)) }
    var newTopicFor by remember { mutableStateOf<PushChoices?>(null) }
    val kinds = remember { pushKinds() }

    fun load() {
        scope.launch {
            choices = withContext(Dispatchers.IO) { state.core.pushChoices() }
            wanted = UnifiedPushSetup.wanted(context)
        }
    }
    LaunchedEffect(Unit) { load() }

    /** Saves `c`'s choices; the section shows the server's answer. */
    fun save(c: PushChoices) {
        scope.launch {
            val r = withContext(Dispatchers.IO) {
                runCatching { state.core.savePushChoices(c.accountId, c.topic, c.kinds, c.privateMode) }
            }
            r.onSuccess { saved ->
                choices = choices?.map { if (it.accountId == saved.accountId) saved else it }
                notes.remove(c.accountId)
            }.onFailure { notes[c.accountId] = it.message ?: it.toString() }
        }
    }

    fun setUnified(c: PushChoices, on: Boolean) {
        val id = c.accountId
        if (on) {
            notes[id] = "Registering with the ntfy app…"
            UnifiedPushSetup.turnOn(activity, state.core, id) { err ->
                scope.launch {
                    notes[id] = err ?: "On. Notifications from this server now come through the ntfy app."
                    wanted = UnifiedPushSetup.wanted(context)
                }
            }
            wanted = wanted + id
        } else {
            scope.launch {
                val err = withContext(Dispatchers.IO) { UnifiedPushSetup.turnOff(context, state.core, id) }
                if (err != null) notes[id] = err else notes.remove(id)
                wanted = UnifiedPushSetup.wanted(context)
            }
        }
    }

    BackHandler { state.go(Screen.Settings) }
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Notifications") },
                navigationIcon = {
                    IconButton(onClick = { state.go(Screen.Settings) }) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") }
                },
                actions = {
                    IconButton(onClick = { state.go(Screen.Notices) }) { Icon(Icons.Filled.Inbox, "Notifications list") }
                },
            )
        },
    ) { pad ->
        LazyColumn(Modifier.fillMaxSize().padding(pad)) {
            item {
                ListItem(
                    headlineContent = { Text("Notifications list") },
                    supportingContent = { Text("What your servers sent in the last 30 days") },
                    modifier = Modifier.clickable { state.go(Screen.Notices) },
                )
            }
            val list = choices
            if (list == null) {
                item { Text("Asking your servers…", Modifier.padding(16.dp)) }
            } else if (list.isEmpty()) {
                item {
                    Text(
                        "Link an OpnTerm server (Settings > Servers) to get notifications from it.",
                        Modifier.padding(16.dp),
                    )
                }
            }
            items(list ?: emptyList(), key = { it.accountId }) { c ->
                ServerPushCard(
                    c = c,
                    kinds = kinds.map { it.id to it.label },
                    note = notes[c.accountId],
                    unified = c.accountId in wanted,
                    onSave = { save(it) },
                    onNewTopic = { newTopicFor = c },
                    onCopy = {
                        val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                        cm.setPrimaryClip(ClipData.newPlainText("ntfy topic", c.topic))
                        state.toast("Topic copied")
                    },
                    onSubscribe = {
                        try {
                            context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(ntfyLink(c.ntfyUrl, c.topic))))
                        } catch (e: ActivityNotFoundException) {
                            notes[c.accountId] = "Install the ntfy app from F-Droid or Google Play"
                        }
                    },
                    onTest = {
                        notes[c.accountId] = "Sending…"
                        scope.launch {
                            val r = withContext(Dispatchers.IO) { runCatching { state.core.sendTestPush(c.accountId) } }
                            notes[c.accountId] = r.getOrElse { it.message ?: it.toString() }
                        }
                    },
                    onUnified = { setUnified(c, it) },
                )
            }
        }
    }

    newTopicFor?.let { c ->
        AlertDialog(
            onDismissRequest = { newTopicFor = null },
            title = { Text("Make a new topic?") },
            text = {
                Text(
                    "Anyone who knows a topic can read what is pushed to it. After a new one, subscribe " +
                        "to it in the ntfy app again (and remove the old one).",
                )
            },
            confirmButton = {
                TextButton(onClick = {
                    newTopicFor = null
                    save(c.copy(topic = newPushTopic()))
                }) { Text("Make a new topic") }
            },
            dismissButton = { TextButton(onClick = { newTopicFor = null }) { Text("Cancel") } },
        )
    }
}

@Composable
private fun ServerPushCard(
    c: PushChoices,
    kinds: List<Pair<String, String>>,
    note: String?,
    unified: Boolean,
    onSave: (PushChoices) -> Unit,
    onNewTopic: () -> Unit,
    onCopy: () -> Unit,
    onSubscribe: () -> Unit,
    onTest: () -> Unit,
    onUnified: (Boolean) -> Unit,
) {
    Card(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp)) {
        Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(c.server, style = MaterialTheme.typography.titleMedium)
            Text(c.email, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            val error = c.error
            if (error != null) {
                Text(error)
                return@Column
            }
            if (!c.pushOn) {
                Text("An admin has not turned push notifications on for this server.")
                if (note != null) Text(note, color = MaterialTheme.colorScheme.primary)
                return@Column
            }
            Text("Pushed through ${c.ntfyUrl}")
            Text("Topic", style = MaterialTheme.typography.labelMedium)
            Text(c.topic, fontFamily = FontFamily.Monospace)
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedButton(onClick = onCopy) { Text("Copy") }
                OutlinedButton(onClick = onNewTopic) { Text("Make a new topic") }
            }
            OutlinedButton(onClick = onSubscribe) { Text("Subscribe in the ntfy app") }
            if (c.needsSignIn) {
                Text(
                    "This ntfy server needs a sign-in: sign in to it in the ntfy app too (ntfy app > Settings > Users).",
                    style = MaterialTheme.typography.bodySmall,
                )
            }
            Text("Send me", style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.Bold)
            kinds.forEach { (id, label) ->
                val on = id in c.kinds
                Row(
                    Modifier.fillMaxWidth().clickable {
                        onSave(c.copy(kinds = if (on) c.kinds - id else c.kinds + id))
                    },
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Checkbox(checked = on, onCheckedChange = { onSave(c.copy(kinds = if (on) c.kinds - id else c.kinds + id)) })
                    Text(label)
                }
            }
            SwitchRow("Only say that something needs attention", c.privateMode) {
                onSave(c.copy(privateMode = it))
            }
            SwitchRow("Receive in OpnTerm (UnifiedPush)", unified, onUnified)
            Text(
                "Through the ntfy app, without subscribing to the topic. The ntfy app’s default " +
                    "server must be ${c.ntfyUrl}.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            OutlinedButton(onClick = onTest) { Text("Send test") }
            if (note != null) Text(note, color = MaterialTheme.colorScheme.primary)
        }
    }
}

@Composable
private fun SwitchRow(label: String, on: Boolean, onChange: (Boolean) -> Unit) {
    Row(
        Modifier.fillMaxWidth().clickable { onChange(!on) },
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, Modifier.weight(1f))
        Switch(checked = on, onCheckedChange = onChange)
    }
}

/** The servers' notifications, newest first (#111). */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun NoticesScreen(state: AppState) {
    val scope = rememberCoroutineScope()
    var notices by remember { mutableStateOf<List<NoticeItem>?>(null) }
    val syncing by state.syncing.collectAsStateWithLifecycle()
    fun load() {
        scope.launch {
            notices = withContext(Dispatchers.IO) {
                val list = state.core.notices()
                state.core.markNoticesRead()
                list
            }
            state.reloadUnreadNotices()
        }
    }
    // Read again after each sync (it brings the new ones).
    LaunchedEffect(syncing) { if (!syncing) load() }
    BackHandler { state.go(Screen.Notifications) }
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Notifications list") },
                navigationIcon = {
                    IconButton(onClick = { state.go(Screen.Notifications) }) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back")
                    }
                },
                actions = {
                    IconButton(onClick = { state.syncNow() }, enabled = !syncing) { Icon(Icons.Filled.Refresh, "Refresh") }
                },
            )
        },
    ) { pad ->
        val list = notices
        LazyColumn(Modifier.fillMaxSize().padding(pad)) {
            if (list != null && list.isEmpty()) {
                item { Text("Nothing yet. Your servers’ notifications show here.", Modifier.padding(16.dp)) }
            }
            items(list ?: emptyList(), key = { it.accountId + it.id }) { n ->
                ListItem(
                    headlineContent = {
                        Text(n.title, fontWeight = if (n.unread) FontWeight.Bold else FontWeight.Normal)
                    },
                    supportingContent = {
                        Text(
                            n.kindLabel + " · " + DateUtils.getRelativeTimeSpanString(
                                n.atMs,
                                System.currentTimeMillis(),
                                DateUtils.MINUTE_IN_MILLIS,
                            ),
                        )
                    },
                    modifier = Modifier.clickable(enabled = n.link != null && n.link != "opnterm://notices") {
                        n.link?.let { state.openLink(it) }
                    },
                )
            }
        }
    }
}
