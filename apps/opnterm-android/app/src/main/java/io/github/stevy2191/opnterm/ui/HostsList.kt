// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ArrowDownward
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material.icons.filled.ChevronRight
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.ExpandMore
import androidx.compose.material.icons.filled.PushPin
import androidx.compose.material3.Checkbox
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.stevy2191.opnterm.AppState
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.material3.HorizontalDivider
import androidx.compose.ui.res.painterResource
import io.github.stevy2191.opnterm.R
import uniffi.opnterm_mobile.HostAction
import uniffi.opnterm_mobile.fitActions
import uniffi.opnterm_mobile.hostActions
import uniffi.opnterm_mobile.hostMoreMenu
import uniffi.opnterm_mobile.leaveHostLabel
import uniffi.opnterm_mobile.shareHostLabel
import uniffi.opnterm_mobile.FolderInfo
import uniffi.opnterm_mobile.HostInfo

/** One row of the host list (#103). */
sealed interface ListRow {
    val key: String

    data class Workspace(override val key: String, val label: String) : ListRow

    data class Folder(
        override val key: String,
        val id: String,
        val name: String,
        val depth: Int,
        val colour: Color?,
        val iconPath: String?,
        /** Hosts the server sees online (up, or up but needing attention). */
        val online: Int,
        val total: Int,
        /** The server checks some host in it: online/total means something. */
        val monitored: Boolean,
        val collapsed: Boolean,
    ) : ListRow

    data class Host(
        override val key: String,
        val host: HostInfo,
        val depth: Int,
        /** Hosts listed under it (shown). */
        val children: Int,
        val collapsed: Boolean,
        /** The host above it among its neighbours (Reorder), or null when it is first. */
        val before: String?,
        /** The one above that (to move above `before`). */
        val beforeThat: String?,
        val after: String?,
    ) : ListRow
}

/** The list's filter (the Filter button). */
data class HostFilter(
    val tags: Set<String> = emptySet(),
    /** "ssh", "telnet". */
    val protocols: Set<String> = emptySet(),
    /** "up", "down", "unchecked". */
    val status: Set<String> = emptySet(),
    val pinned: Boolean = false,
) {
    val active: Boolean get() = tags.isNotEmpty() || protocols.isNotEmpty() || status.isNotEmpty() || pinned
    val count: Int get() = tags.size + protocols.size + status.size + (if (pinned) 1 else 0)
}

/** A workspace that has hosts, and how many. */
data class WorkspaceHosts(val id: String, val label: String, val count: Int)

/** The workspaces with hosts other than `shown`, most hosts first. */
fun otherWorkspaces(hosts: List<HostInfo>, shown: String?, label: (HostInfo) -> String): List<WorkspaceHosts> =
    hosts.filter { it.workspaceId != shown }
        .groupBy { it.workspaceId }
        .map { (id, list) -> WorkspaceHosts(id, label(list.first()), list.size) }
        .sortedByDescending { it.count }

/** "up", "down", "attention", or null when no server checks it. */
fun statusOf(h: HostInfo, statuses: Map<String, String>): String? = statuses[h.id]

/** The search text: name, address, folder or a tag; "#tag" or "tag:x" match tags only, from their start (as on the desktop and web). */
fun matchesQuery(h: HostInfo, query: String): Boolean {
    val q = query.trim().lowercase()
    if (q.isEmpty()) return true
    val tag = q.removePrefix("#").takeIf { q.startsWith("#") } ?: q.removePrefix("tag:").takeIf { q.startsWith("tag:") }
    if (tag != null) return h.about.tags.any { it.lowercase().startsWith(tag.trim()) }
    return listOf(h.name, h.address, h.folder ?: "").any { it.lowercase().contains(q) } ||
        h.about.tags.any { it.lowercase().contains(q) }
}

fun matchesFilter(h: HostInfo, f: HostFilter, pinned: Set<String>, statuses: Map<String, String>): Boolean {
    if (f.tags.isNotEmpty() && h.about.tags.none { it in f.tags }) return false
    if (f.protocols.isNotEmpty() && h.protocol !in f.protocols) return false
    if (f.status.isNotEmpty()) {
        val s = when (statusOf(h, statuses)) {
            null -> "unchecked"
            "down" -> "down"
            else -> "up"
        }
        if (s !in f.status) return false
    }
    if (f.pinned && h.id !in pinned) return false
    return true
}

/**
 * The rows: per workspace, its folders as a tree (with their colour, icon
 * and online/total), the hosts in each, and under a host the hosts listed
 * under it. Pinned hosts first among their neighbours, then by `sort`.
 * While searching or filtering, only what matches shows (with the hosts
 * and folders it is under), opened.
 */
fun buildHostRows(
    hosts: List<HostInfo>,
    folders: List<FolderInfo>,
    query: String,
    filter: HostFilter,
    sort: String,
    pinned: Set<String>,
    statuses: Map<String, String>,
    lastConnected: Map<String, Long>,
    collapsed: Set<String>,
    workspaceLabel: (HostInfo) -> String?,
): List<ListRow> {
    val searching = query.isNotBlank() || filter.active
    val bySort: Comparator<HostInfo> = when (sort) {
        "address" -> compareBy<HostInfo> { it.address.lowercase() }
        "last" -> compareByDescending<HostInfo> { lastConnected[it.id] ?: 0L }
        "custom" -> compareBy<HostInfo> { it.about.orderKey }
        else -> compareBy<HostInfo> { it.name.lowercase() }
    }
    val order: Comparator<HostInfo> = compareBy<HostInfo> { if (it.id in pinned) 0 else 1 }
        .then(bySort)
        .thenBy { it.name.lowercase() }
    val out = mutableListOf<ListRow>()
    val byWorkspace = hosts.groupBy { it.workspaceId }
    for ((wsId, all) in byWorkspace) {
        val byId = all.associateBy { it.id }
        val matching = all.filter { matchesQuery(it, query) && matchesFilter(it, filter, pinned, statuses) }
        // What shows: the matching hosts and the hosts they are listed under.
        val shown = mutableSetOf<String>()
        for (h in matching) {
            var cur: HostInfo? = h
            var steps = 0
            while (cur != null && steps < 64 && shown.add(cur.id)) {
                cur = cur.about.parentId?.let { byId[it] }
                steps++
            }
        }
        if (shown.isEmpty() && searching) continue
        val label = workspaceLabel(all.first())
        if (label != null) out += ListRow.Workspace("w$wsId", label)
        val wsFolders = folders.filter { it.workspaceId == wsId }
        val folderIds = wsFolders.map { it.id }.toSet()
        fun folderOf(h: HostInfo) = h.about.folderId?.takeIf { it in folderIds }
        fun parentOf(h: HostInfo) = h.about.parentId?.takeIf { it in shown && it != h.id }
        // A folder's hosts and the folders inside it.
        fun subtree(f: String): Set<String> {
            val ids = mutableSetOf(f)
            var grew = true
            while (grew) {
                grew = wsFolders.filter { it.parentId in ids }.map { it.id }.let { ids.addAll(it) }
            }
            return ids
        }
        val visited = mutableSetOf<String>()
        fun emitHost(h: HostInfo, depth: Int, neighbours: List<HostInfo>) {
            if (!visited.add(h.id)) return
            val children = all.filter { it.id in shown && parentOf(it) == h.id }.sortedWith(order)
            val key = "h${h.id}"
            val isCollapsed = key in collapsed && !searching
            val i = neighbours.indexOfFirst { it.id == h.id }
            out += ListRow.Host(
                key, h, depth, children.size, isCollapsed,
                before = neighbours.getOrNull(i - 1)?.id,
                beforeThat = neighbours.getOrNull(i - 2)?.id,
                after = neighbours.getOrNull(i + 1)?.id,
            )
            if (!isCollapsed) children.forEach { emitHost(it, depth + 1, children) }
        }
        fun emitHostsIn(folder: String?, depth: Int) {
            val roots = all.filter { it.id in shown && folderOf(it) == folder && parentOf(it) == null }.sortedWith(order)
            roots.forEach { emitHost(it, depth, roots) }
        }
        fun emitFolders(parent: String?, depth: Int) {
            // A folder whose parent is gone shows at the top.
            val subs = wsFolders.filter { it.parentId == parent || (parent == null && it.parentId !in folderIds) }
                .let { list -> if (sort == "custom") list.sortedBy { it.orderKey } else list.sortedBy { it.name.lowercase() } }
            for (f in subs) {
                val inside = subtree(f.id)
                val inFolder = all.filter { folderOf(it) in inside }
                if (searching && inFolder.none { it.id in shown }) continue
                val key = "f${f.id}"
                val isCollapsed = key in collapsed && !searching
                val known = inFolder.filter { statuses[it.id] != null }
                out += ListRow.Folder(
                    key, f.id, f.name, depth, f.colourRgb?.let { lookColour(it) }, f.iconPath,
                    online = known.count { statuses[it.id] != "down" },
                    total = inFolder.size,
                    monitored = known.isNotEmpty(),
                    collapsed = isCollapsed,
                )
                if (!isCollapsed) {
                    emitFolders(f.id, depth + 1)
                    emitHostsIn(f.id, depth + 1)
                }
            }
        }
        emitFolders(null, 0)
        emitHostsIn(null, 0)
    }
    return out
}

private fun Modifier.indent(depth: Int) = padding(start = (16 + 18 * depth).dp)

@Composable
fun FolderRow(row: ListRow.Folder, onEdit: () -> Unit, onToggle: () -> Unit) {
    val tint = row.colour ?: MaterialTheme.colorScheme.onSurfaceVariant
    Row(
        Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(onClick = onToggle).indent(row.depth).padding(end = 4.dp, top = 2.dp, bottom = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Icon(
            if (row.collapsed) Icons.Filled.ChevronRight else Icons.Filled.ExpandMore,
            contentDescription = if (row.collapsed) "Expand ${row.name}" else "Collapse ${row.name}",
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.size(18.dp),
        )
        row.iconPath?.let { HostGlyph(it, tint, 18.dp) }
        Text(row.name, style = MaterialTheme.typography.labelLarge, color = tint, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis)
        Text(
            if (row.monitored) "${row.online}/${row.total}" else "${row.total}",
            style = MaterialTheme.typography.labelMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        IconButton(onClick = onEdit) {
            Icon(Icons.Filled.Edit, "Edit folder ${row.name}", Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

val StatusUp = Color(0xFF4CC38A)
val StatusAttention = Color(0xFFE0A83E)
val StatusDown = Color(0xFFE5534B)

/** A feature's pill on a row; tapping it opens the feature. */
@Composable
private fun FeaturePill(text: String, onClick: (() -> Unit)?) {
    Text(
        text,
        fontSize = 11.sp,
        fontWeight = FontWeight.Medium,
        color = if (onClick != null) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier
            .background(MaterialTheme.colorScheme.surfaceVariant, RoundedCornerShape(6.dp))
            .let { if (onClick != null) it.clickable(onClick = onClick) else it }
            .padding(horizontal = 8.dp, vertical = 4.dp),
    )
}

/** The icon of a host button (the monochrome set, in the theme's text colour). */
private fun hostActionIcon(a: HostAction): Int = when (a) {
    HostAction.TERMINAL -> R.drawable.host_terminal
    HostAction.FILES -> R.drawable.host_files
    HostAction.TMUX -> R.drawable.host_tmux
    HostAction.METRICS -> R.drawable.host_metrics
    HostAction.DOCKER -> R.drawable.host_docker
    HostAction.SERVICES -> R.drawable.host_services
    HostAction.TUNNELS -> R.drawable.host_tunnels
    HostAction.MORE -> R.drawable.host_more
}

private fun hostActionLabel(a: HostAction): String = when (a) {
    HostAction.TERMINAL -> "Open a terminal"
    HostAction.FILES -> "Open files (SFTP)"
    HostAction.TMUX -> "tmux sessions"
    HostAction.METRICS -> "Open metrics"
    HostAction.DOCKER -> "Docker"
    HostAction.SERVICES -> "Services"
    HostAction.TUNNELS -> "Tunnels"
    HostAction.MORE -> "More: edit, move, new host, rename, delete"
}

/** The feature key `onFeature` is told for a button. */
private fun hostActionKey(a: HostAction): String = when (a) {
    HostAction.TERMINAL -> "terminal"
    HostAction.FILES -> "files"
    HostAction.TMUX -> "tmux"
    HostAction.METRICS -> "metrics"
    HostAction.DOCKER -> "docker"
    HostAction.SERVICES -> "services"
    HostAction.TUNNELS -> "tunnels"
    HostAction.MORE -> "more"
}

/** One 40 x 36 button of a host card's row. */
@Composable
private fun HostButton(a: HostAction, onClick: () -> Unit) {
    val shape = RoundedCornerShape(6.dp)
    Box(
        Modifier
            .size(width = 40.dp, height = 36.dp)
            .background(MaterialTheme.colorScheme.background, shape)
            .border(1.dp, MaterialTheme.colorScheme.outline, shape)
            .clickable(onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Icon(painterResource(hostActionIcon(a)), hostActionLabel(a), Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurface)
    }
}

/**
 * A host's card (the HostButtons board): its icon (or initials), name with
 * a pin mark, `user@address:port` on their own lines, tags, the server's
 * status and a connected dot, and underneath the buttons that apply to the
 * host (the core's [HostInfo.about] `actions`, as many as fit). Long-press
 * for its menu; More has edit, move, new host, rename and delete.
 */
@OptIn(ExperimentalFoundationApi::class, ExperimentalLayoutApi::class)
@Composable
internal fun HostRow(
    h: HostInfo,
    connected: Boolean,
    onOpen: () -> Unit,
    onTmux: () -> Unit,
    pinned: Boolean,
    onPin: () -> Unit,
    onEdit: () -> Unit,
    onDelete: () -> Unit,
    parts: Set<String> = AppState.ROW_PARTS.map { it.first }.toSet(),
    status: String? = null,
    depth: Int = 0,
    children: Int = 0,
    collapsed: Boolean = false,
    onToggle: () -> Unit = {},
    onFeature: ((String) -> Unit)? = null,
    selecting: Boolean = false,
    selected: Boolean = false,
    onSelect: () -> Unit = {},
    reorder: Pair<(() -> Unit)?, (() -> Unit)?>? = null,
    onMove: (() -> Unit)? = null,
    onNew: (() -> Unit)? = null,
    onShare: (() -> Unit)? = null,
) {
    var menu by remember { mutableStateOf(false) }
    var more by remember { mutableStateOf(false) }
    val share = onShare?.let { run -> shareEntry(h)?.let { it to run } }
    val shape = RoundedCornerShape(10.dp)
    Box(Modifier.padding(horizontal = 8.dp, vertical = 3.dp)) {
        Column(
            Modifier
                .fillMaxWidth()
                .background(MaterialTheme.colorScheme.surfaceVariant, shape)
                .combinedClickable(
                    onClick = { if (selecting) onSelect() else if (h.canConnect) onOpen() else onEdit() },
                    onLongClick = { if (selecting) onSelect() else menu = true },
                )
                .padding(start = (4 + 18 * depth).dp, end = 4.dp, top = 8.dp, bottom = 8.dp),
        ) {
            Row(
                Modifier.fillMaxWidth().padding(end = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                if (selecting) Checkbox(checked = selected, onCheckedChange = { onSelect() })
                HostMark(h)
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                        Text(h.name, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyLarge, modifier = Modifier.weight(1f, fill = false))
                        if (pinned) Icon(Icons.Filled.PushPin, "Pinned", tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(14.dp))
                    }
                    val who = h.username?.takeIf { "username" in parts }?.let { "$it@" } ?: ""
                    val port = if ("port" in parts && h.port.toInt() != defaultPortOf(h.protocol)) ":${h.port}" else ""
                    val line = if ("address" in parts) "$who${h.address}$port" else who.removeSuffix("@")
                    if (line.isNotEmpty()) {
                        Text(line, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                    if ("tags" in parts && h.about.tags.isNotEmpty()) {
                        Text(
                            h.about.tags.take(4).joinToString("  ") { "#$it" },
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.primary,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    if ("pills" in parts) {
                        // The buttons below are the tools; the pill says what the host speaks.
                        FlowRow { FeaturePill(h.protocol.uppercase(), null) }
                    }
                }
                if (connected) StatusDot(Connected)
                if ("status" in parts && status != null) {
                    StatusDot(
                        when (status) {
                            "down" -> StatusDown
                            "up" -> StatusUp
                            else -> StatusAttention
                        },
                    )
                }
                if (reorder != null) {
                    IconButton(onClick = { reorder.first?.invoke() }, enabled = reorder.first != null) { Icon(Icons.Filled.ArrowUpward, "Move up") }
                    IconButton(onClick = { reorder.second?.invoke() }, enabled = reorder.second != null) { Icon(Icons.Filled.ArrowDownward, "Move down") }
                } else if (children > 0) {
                    IconButton(onClick = onToggle) {
                        Icon(
                            if (collapsed) Icons.Filled.ChevronRight else Icons.Filled.ExpandMore,
                            if (collapsed) "Show the $children hosts under ${h.name}" else "Hide the hosts under ${h.name}",
                        )
                    }
                }
            }
            // The button row: those that apply to the host, as many as fit.
            if (onFeature != null && !selecting && reorder == null) {
                BoxWithConstraints(Modifier.fillMaxWidth().padding(top = 8.dp, start = 4.dp)) {
                    val room = ((maxWidth.value + 6) / (40 + 6)).toInt().coerceAtLeast(2)
                    val actions = fitActions(h.about.actions.ifEmpty { hostActions(h.protocol) }, room.toUInt())
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        for (a in actions) {
                            if (a == HostAction.MORE) {
                                Box {
                                    HostButton(a) { more = true }
                                    HostMoreMenu(more, h.canEdit, { more = false }, pinned, onPin, onEdit, onDelete, onMove, onNew, share)
                                }
                            } else {
                                HostButton(a) { onFeature(hostActionKey(a)) }
                            }
                        }
                    }
                }
            }
        }
        DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
            if (h.canConnect) DropdownMenuItem(text = { Text("Connect") }, onClick = { menu = false; onOpen() })
            if (h.protocol == "ssh") DropdownMenuItem(text = { Text("tmux sessions") }, onClick = { menu = false; onTmux() })
            if (h.hasServices() && onFeature != null) {
                DropdownMenuItem(text = { Text("Services") }, onClick = { menu = false; onFeature("services") })
            }
            if (h.hasDocker() && onFeature != null) {
                DropdownMenuItem(text = { Text("Docker") }, onClick = { menu = false; onFeature("docker") })
            }
            DropdownMenuItem(text = { Text(if (pinned) "Unpin" else "Pin to top") }, onClick = { menu = false; onPin() })
            share?.let { (label, run) -> DropdownMenuItem(text = { Text(label) }, onClick = { menu = false; run() }) }
            // Not for a User of a shared workspace (#131).
            if (h.canEdit) {
                DropdownMenuItem(text = { Text("Edit") }, onClick = { menu = false; onEdit() })
                DropdownMenuItem(text = { Text("Delete") }, onClick = { menu = false; onDelete() })
            }
        }
    }
}

/** Share host\u2026 for its Owners, or its end for who it is shared with (#131). */
private fun shareEntry(h: HostInfo): String? = when {
    h.guest -> leaveHostLabel()
    h.canShare -> shareHostLabel()
    else -> null
}

/**
 * The More button's menu: the core's entries ([hostMoreMenu]) that this app
 * has (Duplicate and Export are on the desktop and web), then Pin. Rename
 * is the host's editor.
 */
@Composable
private fun HostMoreMenu(
    expanded: Boolean,
    canEdit: Boolean,
    onDismiss: () -> Unit,
    pinned: Boolean,
    onPin: () -> Unit,
    onEdit: () -> Unit,
    onDelete: () -> Unit,
    onMove: (() -> Unit)?,
    onNew: (() -> Unit)?,
    share: Pair<String, () -> Unit>?,
) {
    DropdownMenu(expanded = expanded, onDismissRequest = onDismiss) {
        for (label in hostMoreMenu()) {
            val run: (() -> Unit)? = when (label) {
                "Edit", "Rename" -> onEdit.takeIf { canEdit }
                "Move to workspace" -> onMove.takeIf { canEdit }
                "New host" -> onNew.takeIf { canEdit }
                "Delete" -> onDelete.takeIf { canEdit }
                else -> null
            }
            if (run != null) DropdownMenuItem(text = { Text(label) }, onClick = { onDismiss(); run() })
        }
        HorizontalDivider()
        share?.let { (label, run) -> DropdownMenuItem(text = { Text(label) }, onClick = { onDismiss(); run() }) }
        DropdownMenuItem(text = { Text(if (pinned) "Unpin" else "Pin to top") }, onClick = { onDismiss(); onPin() })
    }
}

fun defaultPortOf(protocol: String) = when (protocol) {
    "ssh" -> 22
    "telnet" -> 23
    else -> -1
}
