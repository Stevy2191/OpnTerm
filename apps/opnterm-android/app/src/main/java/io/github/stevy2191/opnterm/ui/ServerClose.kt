// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Checkbox
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import io.github.stevy2191.opnterm.session.ServerCloseNote
import uniffi.opnterm_mobile.serverCloseChoices
import uniffi.opnterm_mobile.serverCloseTexts

/** Settings > Terminal > "When I close a server tab": its choices, as `(key, label)`. */
fun closeServerTabChoices(): List<Pair<String, String>> =
    serverCloseChoices().map { it[0] to it[1] }

/** The label of setting `key`. */
fun closeServerTabLabel(key: String): String =
    closeServerTabChoices().find { it.first == key }?.second ?: closeServerTabChoices().first().second

/**
 * A closed session on the server waiting for the user (#116): "End the
 * session of … on the server?" with Don't ask again, or the note that a
 * session running tmux kept running, with End it.
 */
@Composable
fun ServerCloseDialogs(state: AppState) {
    val note by state.sessions.closeNote.collectAsStateWithLifecycle()
    when (val n = note) {
        null -> {}
        is ServerCloseNote.Ask -> {
            val texts = remember(n) { serverCloseTexts(n.host) }
            var remember by remember(n) { mutableStateOf(false) }
            AlertDialog(
                // Dismissed: it keeps running (nothing is lost).
                onDismissRequest = { state.sessions.answerCloseNote(false) },
                title = { Text(texts.askTitle) },
                text = {
                    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                        Text(texts.askBody)
                        Row(
                            Modifier.fillMaxWidth().clickable { remember = !remember },
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Checkbox(checked = remember, onCheckedChange = { remember = it })
                            Text("Don’t ask again")
                        }
                    }
                },
                confirmButton = {
                    TextButton(onClick = { state.sessions.answerCloseNote(true, remember) }) { Text("End session") }
                },
                dismissButton = {
                    TextButton(onClick = { state.sessions.answerCloseNote(false, remember) }) { Text("Keep running") }
                },
            )
        }
        is ServerCloseNote.KeptTmux -> {
            val texts = remember(n) { serverCloseTexts(n.host) }
            AlertDialog(
                onDismissRequest = { state.sessions.answerCloseNote(false) },
                text = { Text(texts.keptTmux) },
                confirmButton = {
                    TextButton(onClick = { state.sessions.answerCloseNote(false) }) { Text("OK") }
                },
                dismissButton = {
                    TextButton(onClick = { state.sessions.answerCloseNote(true) }) { Text("End it") }
                },
            )
        }
    }
}

/** "Media Server has a session running since 14:02": Attach / Start a new one (#116). */
@Composable
fun ReattachDialog(state: AppState) {
    val offer by state.reattach.collectAsStateWithLifecycle()
    val r = offer ?: return
    AlertDialog(
        onDismissRequest = { state.answerReattach(false) },
        title = { Text(r.session.title) },
        text = { Text(r.session.body) },
        confirmButton = { TextButton(onClick = { state.answerReattach(true) }) { Text("Attach") } },
        dismissButton = { TextButton(onClick = { state.answerReattach(false) }) { Text("Start a new one") } },
    )
}

/** Chooses Settings > Terminal > "When I close a server tab". */
@Composable
fun CloseServerTabDialog(current: String, onChoose: (String) -> Unit, onDismiss: () -> Unit) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("When I close a server tab") },
        text = {
            Column {
                Text(
                    "For a host that runs on the server. Kept running, a session can be attached to " +
                        "again and counts toward your sessions there. One that runs tmux keeps running.",
                    modifier = Modifier.padding(bottom = 8.dp),
                )
                closeServerTabChoices().forEach { (key, label) ->
                    Row(
                        Modifier.fillMaxWidth().clickable { onChoose(key) }.padding(vertical = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        RadioButton(selected = key == current, onClick = { onChoose(key) })
                        Text(label)
                    }
                }
            }
        },
        confirmButton = {},
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}
