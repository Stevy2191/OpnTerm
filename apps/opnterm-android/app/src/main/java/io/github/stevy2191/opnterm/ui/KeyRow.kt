// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ArrowDownward
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material.icons.filled.Close
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.stevy2191.opnterm.term.Modifiers
import io.github.stevy2191.opnterm.term.TerminalView
import uniffi.opnterm_mobile.KeyAction
import uniffi.opnterm_mobile.KeyCode
import uniffi.opnterm_mobile.KeyDef
import uniffi.opnterm_mobile.KeyPage
import uniffi.opnterm_mobile.KeyRowsPage
import uniffi.opnterm_mobile.Session
import uniffi.opnterm_mobile.keyCatalog
import uniffi.opnterm_mobile.keyPageKeys
import uniffi.opnterm_mobile.keyPageNext
import uniffi.opnterm_mobile.keyPageTitle
import uniffi.opnterm_mobile.keyPages
import uniffi.opnterm_mobile.keyRowsJson

/** What pressing a key on the screen needs besides the session. */
class KeyHandler(
    private val session: () -> Session?,
    private val view: TerminalView,
    private val modifiers: () -> Modifiers,
    private val setModifiers: (Modifiers) -> Unit,
    private val onPaste: () -> Unit,
    private val onFind: () -> Unit,
) {
    /**
     * Presses `key`. Ctrl and Alt are the screen's: they latch for the next
     * key, which then goes through the terminal view so they apply; every
     * other key is the core's ([Session.press]). Any key but a modifier
     * uses the latch up, whether or not it could carry it (Tab, an arrow,
     * Paste), unless the modifier is locked.
     */
    fun press(key: KeyDef) {
        val m = modifiers()
        val a = key.action
        when (a) {
            is KeyAction.Modifier -> setModifiers(
                if (a.name == "Ctrl") m.copy(ctrl = !m.ctrl) else m.copy(alt = !m.alt),
            )
            KeyAction.Paste -> onPaste()
            KeyAction.Find -> onFind()
            is KeyAction.Text ->
                if ((m.ctrl || m.alt) && a.text.length == 1 && a.text[0] >= ' ') view.typeText(a.text) else session()?.press(a)
            is KeyAction.Key -> {
                val code = keyCodeOf(a.name)
                if ((m.ctrl || m.alt) && code != null) view.key(code) else session()?.press(a)
            }
            else -> session()?.press(a)
        }
        if (a !is KeyAction.Modifier && (m.ctrl || m.alt) && !m.locked) setModifiers(Modifiers.NONE)
    }

    /** Whether `key` is a latched modifier that is on now. */
    fun active(key: KeyDef): Boolean {
        val a = key.action
        return a is KeyAction.Modifier && (if (a.name == "Ctrl") modifiers().ctrl else modifiers().alt)
    }
}

/** The key a [KeyAction.Key] name stands for (the core's own table). */
private fun keyCodeOf(name: String): KeyCode? = when (name) {
    "Esc" -> KeyCode.Escape
    "Tab" -> KeyCode.Tab
    "Left" -> KeyCode.Left
    "Up" -> KeyCode.Up
    "Down" -> KeyCode.Down
    "Right" -> KeyCode.Right
    "Home" -> KeyCode.Home
    "End" -> KeyCode.End
    "PgUp" -> KeyCode.PageUp
    "PgDn" -> KeyCode.PageDown
    "Ins" -> KeyCode.Insert
    "Del" -> KeyCode.Delete
    else -> name.removePrefix("F").toIntOrNull()?.takeIf { name.startsWith("F") && it in 1..12 }?.let { KeyCode.F(it.toUByte()) }
}

/** One key: a tile in the theme's panel colour; Fill sudo and a latched modifier use the accent. */
@Composable
fun KeyTile(key: KeyDef, active: Boolean, modifier: Modifier = Modifier, height: androidx.compose.ui.unit.Dp = 40.dp, onClick: () -> Unit) {
    val accent = MaterialTheme.colorScheme.primary
    val sudo = key.action is KeyAction.FillSudo
    val shape = RoundedCornerShape(7.dp)
    Box(
        modifier
            .let {
                when {
                    active -> it.background(accent, shape)
                    sudo -> it.background(accent.copy(alpha = 0.13f), shape).border(BorderStroke(1.dp, accent), shape)
                    else -> it.background(MaterialTheme.colorScheme.surfaceVariant, shape)
                }
            }
            .clickable(onClick = onClick)
            .widthIn(min = 40.dp)
            .height(height)
            .padding(horizontal = 10.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            key.label,
            fontFamily = FontFamily.Monospace,
            fontSize = 13.sp,
            color = when {
                active -> MaterialTheme.colorScheme.onPrimary
                sudo -> accent
                else -> MaterialTheme.colorScheme.onSurface
            },
            maxLines = 1,
        )
    }
}

/**
 * The extra-key row: the page's label on the left (a tap shows the next
 * page) and the page's keys, scrolling sideways. It stays when the soft
 * keyboard is hidden.
 */
@Composable
fun KeyRow(page: KeyPage, keys: List<KeyDef>, handler: KeyHandler, onNextPage: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surface).padding(start = 6.dp, top = 4.dp, bottom = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Column(
            Modifier.width(52.dp).height(40.dp).clickable(onClick = onNextPage),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.Center,
        ) {
            Text("⌃⌄", fontSize = 10.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
            Text(keyPageTitle(page), fontSize = 9.sp, letterSpacing = 0.8.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        Row(
            Modifier.weight(1f).horizontalScroll(rememberScrollState(), reverseScrolling = false),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            for (k in keys) KeyTile(k, handler.active(k)) { handler.press(k) }
        }
    }
}

/** The page after `page`, from the core. */
fun nextKeyPage(page: KeyPage): KeyPage = keyPageNext(page)

/**
 * Settings > Keyboard: the keys of each page, in order. Remove a key, move
 * it, add any key to a page, or reset a page to the defaults. Saved as the
 * device's `key_rows` setting.
 */
@Composable
fun KeyboardSettingsDialog(rows: String?, onSave: (String?) -> Unit, onDismiss: () -> Unit) {
    val pages = remember { keyPages() }
    val catalog = remember { keyCatalog() }
    // Each page's labels, from what is stored (else the defaults).
    val chosen = remember { pages.associateWith { p -> mutableStateListOf<String>().apply { addAll(keyPageKeys(p, rows).map { it.label }) } } }
    var page by remember { mutableStateOf(pages.first()) }
    var adding by remember { mutableStateOf(false) }
    val labels = chosen.getValue(page)
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Keyboard") },
        text = {
            Column {
                Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                    for (p in pages) {
                        TextButton(onClick = { page = p }) {
                            Text(
                                keyPageTitle(p),
                                fontWeight = if (p == page) FontWeight.Bold else FontWeight.Normal,
                                color = if (p == page) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    }
                }
                LazyColumn(Modifier.height(280.dp)) {
                    itemsIndexed(labels.toList()) { i, label ->
                        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                            Text(label, fontFamily = FontFamily.Monospace, modifier = Modifier.weight(1f))
                            IconButton(enabled = i > 0, onClick = { labels.add(i - 1, labels.removeAt(i)) }) { Icon(Icons.Filled.ArrowUpward, "Move up") }
                            IconButton(enabled = i < labels.size - 1, onClick = { labels.add(i + 1, labels.removeAt(i)) }) { Icon(Icons.Filled.ArrowDownward, "Move down") }
                            IconButton(onClick = { labels.removeAt(i) }) { Icon(Icons.Filled.Close, "Remove $label") }
                        }
                        HorizontalDivider()
                    }
                }
                Row {
                    TextButton(onClick = { adding = true }) { Text("Add a key") }
                    TextButton(onClick = {
                        labels.clear()
                        labels.addAll(keyPageKeys(page, null).map { it.label })
                    }) { Text("Reset page") }
                }
                Text(
                    "Fill sudo is added by itself while a sudo prompt is showing.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            if (adding) {
                val menuItems = catalog.filter { it.label !in labels }
                DropdownMenu(expanded = true, onDismissRequest = { adding = false }) {
                    for (k in menuItems) {
                        DropdownMenuItem(text = { Text(k.label, fontFamily = FontFamily.Monospace) }, onClick = {
                            labels.add(k.label)
                            adding = false
                        })
                    }
                }
            }
        },
        confirmButton = {
            TextButton(onClick = {
                // Only the pages that differ are stored; the rest keep following the defaults.
                val changed = pages.filter { p -> chosen.getValue(p).toList() != keyPageKeys(p, null).map { it.label } }
                onSave(if (changed.isEmpty()) null else keyRowsJson(changed.map { KeyRowsPage(it, chosen.getValue(it).toList()) }))
                onDismiss()
            }) { Text("Save") }
        },
        dismissButton = {
            Row {
                TextButton(onClick = { onSave(null); onDismiss() }) { Text("Reset all") }
                TextButton(onClick = onDismiss) { Text("Cancel") }
            }
        },
    )
}
