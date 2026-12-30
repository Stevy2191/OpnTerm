// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import android.net.Uri
import android.os.Build
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.automirrored.filled.OpenInNew
import androidx.compose.material.icons.filled.BugReport
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Code
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.Lightbulb
import androidx.compose.material.icons.filled.Star
import androidx.compose.material.icons.filled.SystemUpdate
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInParent
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.core.content.edit
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.AppState
import io.github.stevy2191.opnterm.Screen
import kotlin.math.roundToInt
import uniffi.opnterm_mobile.AboutInfo
import uniffi.opnterm_mobile.EditorRow
import uniffi.opnterm_mobile.HostDefaultsSection
import uniffi.opnterm_mobile.HostSectionsInfo
import uniffi.opnterm_mobile.ProfileChoice
import uniffi.opnterm_mobile.SettingsGroupInfo
import uniffi.opnterm_mobile.SettingsPageInfo
import uniffi.opnterm_mobile.SettingsSearchHit
import uniffi.opnterm_mobile.SnippetInfo
import uniffi.opnterm_mobile.WorkspaceInfo
import uniffi.opnterm_mobile.aboutInfo
import uniffi.opnterm_mobile.hostDefaultsSections
import uniffi.opnterm_mobile.hostDefaultsFor
import uniffi.opnterm_mobile.hostDefaultsIntro
import uniffi.opnterm_mobile.settingsGroups

// ---------------------------------------------------------------------------
// Pieces shared by the Settings screens
// ---------------------------------------------------------------------------

/** The screen a Settings page or search hit opens (`key` as in `settings_groups`). */
fun settingsTarget(key: String, row: String? = null): Screen = when (key) {
    "networks" -> Screen.Networks
    "servers" -> Screen.Servers
    "credentials" -> Screen.Credentials
    else -> Screen.SettingsPage(key, row)
}

/** A row of a Settings list or page: a title, a line under it, a chevron or a control. */
@Composable
fun SettingRow(
    title: String,
    detail: String? = null,
    modifier: Modifier = Modifier,
    chevron: Boolean = false,
    trailing: (@Composable () -> Unit)? = null,
    onClick: (() -> Unit)? = null,
) {
    Row(
        modifier
            .fillMaxWidth()
            .heightIn(min = 52.dp)
            .let { if (onClick != null) it.clickable(onClick = onClick) else it }
            .padding(horizontal = 16.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column(Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.bodyLarge)
            if (detail != null) {
                Text(detail, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
        trailing?.invoke()
        if (chevron) Icon(Icons.AutoMirrored.Filled.KeyboardArrowRight, null, tint = MaterialTheme.colorScheme.onSurfaceVariant)
    }
    HorizontalDivider()
}

/** "THIS PHONE", "SYNCED": a group of the list. */
@Composable
private fun GroupLabel(text: String) {
    Text(
        text.uppercase(),
        style = MaterialTheme.typography.labelMedium,
        letterSpacing = androidx.compose.ui.unit.TextUnit(0.08f, androidx.compose.ui.unit.TextUnitType.Em),
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 18.dp, bottom = 6.dp),
    )
}

/** The tag of a page ("This device only"): muted text with an accent dot. */
@Composable
fun PageTag(tag: String) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        Box(Modifier.size(6.dp).background(MaterialTheme.colorScheme.primary, CircleShape))
        Text(tag, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

/**
 * A Settings page: the top bar with Back, the page's tag and intro, then its
 * rows. `content` gets `anchor`: put it on a row's modifier so a search hit
 * can scroll to it (`scrollTo` is the row key).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SettingsPageFrame(
    title: String,
    tag: String?,
    intro: String?,
    onBack: () -> Unit,
    scrollTo: String? = null,
    actions: @Composable RowScope.() -> Unit = {},
    content: @Composable ColumnScope.(anchor: (String) -> Modifier) -> Unit,
) {
    val scroll = rememberScrollState()
    val tops = remember { mutableStateMapOf<String, Int>() }
    var scrolled by remember { mutableStateOf(false) }
    val top = scrollTo?.let { tops[it] }
    LaunchedEffect(scrollTo, top) {
        if (!scrolled && top != null) {
            scrolled = true
            scroll.scrollTo(top)
        }
    }
    val anchor = { key: String -> Modifier.onGloballyPositioned { tops[key] = it.positionInParent().y.roundToInt() } }
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(title) },
                navigationIcon = { IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") } },
                actions = actions,
            )
        },
    ) { pad ->
        Column(Modifier.fillMaxSize().padding(pad).verticalScroll(scroll)) {
            if (tag != null || !intro.isNullOrEmpty()) {
                Column(Modifier.padding(horizontal = 16.dp, vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    if (tag != null) PageTag(tag)
                    if (!intro.isNullOrEmpty()) {
                        Text(intro, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
                HorizontalDivider()
            }
            content(anchor)
        }
    }
}

/** A line of help under a page's rows. */
@Composable
private fun PageNote(text: String) {
    Text(
        text,
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(horizontal = 16.dp, vertical = 14.dp),
    )
}

private fun pageOf(groups: List<SettingsGroupInfo>, key: String): Pair<SettingsGroupInfo, SettingsPageInfo>? =
    groups.firstNotNullOfOrNull { g -> g.pages.firstOrNull { it.key == key }?.let { g to it } }

// ---------------------------------------------------------------------------
// The list
// ---------------------------------------------------------------------------

/** The Settings list: a search, the groups with a summary line under each page, About. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SettingsListContent(
    groups: List<SettingsGroupInfo>,
    about: SettingsPageInfo,
    summaries: Map<String, String>,
    query: String,
    onQuery: (String) -> Unit,
    placeholder: String,
    hits: List<SettingsSearchHit>,
    noMatch: String,
    banner: @Composable () -> Unit,
    onOpen: (key: String, row: String?) -> Unit,
) {
    Scaffold(topBar = { TopAppBar(title = { Text("Settings") }) }) { pad ->
        Column(Modifier.fillMaxSize().padding(pad).verticalScroll(rememberScrollState())) {
            androidx.compose.material3.OutlinedTextField(
                query, onQuery,
                placeholder = { Text(placeholder) },
                singleLine = true,
                trailingIcon = {
                    if (query.isNotEmpty()) {
                        IconButton(onClick = { onQuery("") }) { Icon(Icons.Filled.Close, "Clear the search") }
                    }
                },
                modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 10.dp),
            )
            if (query.isNotBlank()) {
                if (hits.isEmpty()) {
                    PageNote(noMatch)
                } else {
                    hits.forEach { h ->
                        SettingRow(
                            h.label,
                            listOfNotNull(h.pageLabel, h.note).joinToString(" · "),
                            chevron = true,
                        ) { onOpen(h.pageKey, h.rowKey) }
                    }
                }
                return@Column
            }
            banner()
            groups.forEach { g ->
                GroupLabel(g.label)
                g.pages.forEach { p -> SettingRow(p.label, summaries[p.key], chevron = true) { onOpen(p.key, null) } }
            }
            Box(Modifier.size(16.dp))
            SettingRow(about.label, summaries[about.key], chevron = true) { onOpen(about.key, null) }
        }
    }
}

/** Settings: the groups This phone and Synced, with a search, and About. */
@Composable
fun SettingsScreen(state: AppState) {
    val groups = remember { settingsGroups() }
    val about = remember { uniffi.opnterm_mobile.settingsAboutPage() }
    val servers by state.servers.collectAsStateWithLifecycle()
    val workspaces by state.workspaces.collectAsStateWithLifecycle()
    val look by state.look.collectAsStateWithLifecycle()
    val autoLock by state.autoLockMinutes.collectAsStateWithLifecycle()
    val pasteImages by state.pasteImages.collectAsStateWithLifecycle()
    val keyRows by state.keyRows.collectAsStateWithLifecycle()
    val networksLine by state.networksLine.collectAsStateWithLifecycle()
    val unread by state.unreadNotices.collectAsStateWithLifecycle()
    val update by state.updater.state.collectAsStateWithLifecycle()
    val shown = shownWorkspaceNow(state)
    var query by androidx.compose.runtime.saveable.rememberSaveable { mutableStateOf("") }
    androidx.activity.compose.BackHandler { state.go(Screen.Home) }
    LaunchedEffect(Unit) {
        state.reloadNetworksLine()
        state.reloadUnreadNotices()
    }
    val summaries = remember(servers, workspaces, look, autoLock, pasteImages, keyRows, networksLine, unread, shown) {
        mapOf(
            "general" to if (unread > 0) "$unread new notifications" else "Updates · notifications",
            "appearance" to lookLabel(state) + if (look.accent != null) " · own accent" else "",
            "terminal" to (if (keyRows != null) "Own key rows" else "Key rows") + " · paste images " + if (pasteImages) "on" else "off",
            "unlock" to unlockSummary(state.biometric.enabled, autoLock),
            "workspaces" to workspaces.joinToString(" · ") { it.name }.ifEmpty { "This phone's workspace" },
            "host-defaults" to (shown?.let { runCatching { state.core.workspaceDefaultsSummary(it) }.getOrNull() } ?: "Unlock to see them"),
            "networks" to (networksLine ?: "WireGuard networks to reach hosts through"),
            "servers" to when (servers.size) {
                0 -> "Sync hosts and snippets with an OpnTerm server"
                1 -> AppState.serverLabel(servers[0])
                else -> "${servers.size} servers"
            },
            "credentials" to "Passwords and keys your hosts share",
            "about" to aboutVersion(),
        )
    }
    val hits = remember(query) { if (query.isBlank()) emptyList() else uniffi.opnterm_mobile.settingsSearch(query) }
    SettingsListContent(
        groups, about, summaries, query, { query = it },
        uniffi.opnterm_mobile.settingsSearchPlaceholder(), hits, uniffi.opnterm_mobile.settingsNoMatch(),
        banner = { UpdateBanner(state, update) },
        onOpen = { key, row -> state.go(settingsTarget(key, row)) },
    )
}

private fun aboutVersion() = aboutInfo(Build.VERSION.RELEASE, Build.MODEL).version

/** "Fingerprint on · lock after 5 minutes". */
fun unlockSummary(fingerprint: Boolean, autoLock: Int): String =
    (if (fingerprint) "Fingerprint on" else "Fingerprint off") + " · " +
        if (autoLock == 0) "never auto-locks" else "lock " + AppState.autoLockLabel(autoLock).lowercase()

// ---------------------------------------------------------------------------
// The pages of This phone
// ---------------------------------------------------------------------------

/** The page `screen` names. */
@Composable
fun SettingsPageScreen(state: AppState, screen: Screen.SettingsPage) {
    BackHandler { state.go(Screen.Settings) }
    when (screen.key) {
        "general" -> SettingsGeneral(state, screen.row)
        "appearance" -> SettingsAppearance(state, screen.row)
        "terminal" -> SettingsTerminal(state, screen.row)
        "unlock" -> SettingsUnlock(state, screen.row)
        "workspaces" -> SettingsWorkspaces(state, screen.row)
        "host-defaults" -> HostDefaultsScreen(state, screen.row)
        "about" -> AboutScreen(state, screen.row)
        else -> LaunchedEffect(Unit) { state.go(Screen.Settings) }
    }
}

/** Title, tag and intro of a page from the shared list. */
@Composable
private fun pageHeader(key: String): Triple<String, String?, String?> {
    val groups = remember { settingsGroups() }
    val found = pageOf(groups, key)
    return Triple(found?.second?.label ?: key, found?.first?.tag, found?.second?.intro)
}

/** General: Check for updates and Notifications. */
@Composable
fun GeneralContent(
    banner: @Composable () -> Unit,
    updateDetail: String,
    canCheck: Boolean,
    notificationsDetail: String,
    title: String,
    tag: String?,
    intro: String?,
    scrollTo: String?,
    onBack: () -> Unit,
    onCheck: () -> Unit,
    onNotifications: () -> Unit,
) {
    SettingsPageFrame(title, tag, intro, onBack, scrollTo) { anchor ->
        banner()
        SettingRow("Check for updates", updateDetail, anchor("general.check-updates"), trailing = {
            Icon(Icons.Filled.SystemUpdate, null, tint = MaterialTheme.colorScheme.onSurfaceVariant)
        }, onClick = if (canCheck) onCheck else null)
        SettingRow("Notifications", notificationsDetail, anchor("general.notifications"), chevron = true, onClick = onNotifications)
    }
}

@Composable
private fun SettingsGeneral(state: AppState, row: String?) {
    val (title, tag, intro) = pageHeader("general")
    val update by state.updater.state.collectAsStateWithLifecycle()
    val unread by state.unreadNotices.collectAsStateWithLifecycle()
    LaunchedEffect(Unit) { state.reloadUnreadNotices() }
    GeneralContent(
        banner = { UpdateBanner(state, update) },
        updateDetail = if (state.updater.supported) "Look for a newer OpnTerm now" else "Debug builds don't update themselves",
        canCheck = state.updater.supported,
        notificationsDetail = if (unread > 0) "$unread new" else "Push from your servers through ntfy",
        title = title, tag = tag, intro = intro, scrollTo = row,
        onBack = { state.go(Screen.Settings) },
        onCheck = { state.checkForUpdates(force = true) },
        onNotifications = { state.go(Screen.Notifications) },
    )
}

/** Appearance: Colour theme, Accent colour, Terminal theme, Host stats. */
@Composable
private fun SettingsAppearance(state: AppState, row: String?) {
    val (title, tag, intro) = pageHeader("appearance")
    val servers by state.servers.collectAsStateWithLifecycle()
    val look by state.look.collectAsStateWithLifecycle()
    val hostStats by state.hostStats.collectAsStateWithLifecycle()
    var appearance by remember { mutableStateOf(false) }
    var terminalTheme by remember { mutableStateOf(false) }
    SettingsPageFrame(title, tag, intro, { state.go(Screen.Settings) }, row) { anchor ->
        val name = remember(look, servers) { lookLabel(state) }
        SettingRow("Colour theme", name, anchor("appearance.colour-theme"), chevron = true) { appearance = true }
        SettingRow("Accent colour", look.accent ?: "From the theme", anchor("appearance.accent"), chevron = true) { appearance = true }
        val terminal = remember(look, servers) { terminalThemeLabel(state) }
        SettingRow("Terminal theme", "$terminal. A host can have its own, in its About.", anchor("appearance.terminal-theme"), chevron = true) {
            terminalTheme = true
        }
        SettingRow(
            "Host stats",
            "Show the host's CPU, memory and root disk under its name, every 3 seconds",
            anchor("appearance.host-stats"),
            trailing = { Switch(checked = hostStats, onCheckedChange = { state.setHostStats(it) }) },
        ) { state.setHostStats(!hostStats) }
    }
    if (appearance) AppearanceDialog(state) { appearance = false }
    if (terminalTheme) TerminalThemeDialog(state) { terminalTheme = false }
}

/** Terminal & keyboard: Keyboard, Paste images, When I close a server tab. */
@Composable
private fun SettingsTerminal(state: AppState, row: String?) {
    val (title, tag, intro) = pageHeader("terminal")
    val pasteImages by state.pasteImages.collectAsStateWithLifecycle()
    val keyRows by state.keyRows.collectAsStateWithLifecycle()
    val closeServerTab by state.sessions.closeSetting.collectAsStateWithLifecycle()
    var keyboard by remember { mutableStateOf(false) }
    var choosing by remember { mutableStateOf(false) }
    SettingsPageFrame(title, tag, intro, { state.go(Screen.Settings) }, row) { anchor ->
        SettingRow("Keyboard", "The keys of each page of the key row", anchor("terminal.keyboard"), chevron = true) { keyboard = true }
        SettingRow(
            "Paste images",
            "Copy a pasted or shared image to the host and type its path",
            anchor("terminal.paste-images"),
            trailing = { Switch(checked = pasteImages, onCheckedChange = { state.setPasteImages(it) }) },
        ) { state.setPasteImages(!pasteImages) }
        SettingRow("When I close a server tab", closeServerTabLabel(closeServerTab), anchor("terminal.close-server-tab"), chevron = true) {
            choosing = true
        }
    }
    if (keyboard) KeyboardSettingsDialog(keyRows, onSave = { state.setKeyRows(it) }) { keyboard = false }
    if (choosing) {
        CloseServerTabDialog(closeServerTab, onChoose = { state.sessions.setCloseServerTab(it); choosing = false }) { choosing = false }
    }
}

/** Unlock: Lock now, Auto-lock, Unlock with fingerprint. */
@Composable
private fun SettingsUnlock(state: AppState, row: String?) {
    val (title, tag, intro) = pageHeader("unlock")
    val autoLock by state.autoLockMinutes.collectAsStateWithLifecycle()
    val bio = state.biometric
    var fingerprint by remember { mutableStateOf(bio.enabled) }
    var choosing by remember { mutableStateOf(false) }
    val context = LocalContext.current
    SettingsPageFrame(title, tag, intro, { state.go(Screen.Settings) }, row) { anchor ->
        SettingRow("Lock now", "Open sessions keep running", anchor("unlock.lock-now")) { state.lock() }
        SettingRow("Auto-lock", AppState.autoLockLabel(autoLock), anchor("unlock.auto-lock"), chevron = true) { choosing = true }
        when {
            fingerprint -> SettingRow(
                "Unlock with fingerprint",
                "On: the master password stays in the phone's secure hardware",
                anchor("unlock.fingerprint"),
                trailing = { Switch(checked = true, onCheckedChange = { bio.disable(); fingerprint = false }) },
            ) { bio.disable(); fingerprint = false }
            bio.available() -> SettingRow(
                "Turn on fingerprint unlock",
                "It is offered the next time you unlock with the master password: tap to be asked then.",
                anchor("unlock.fingerprint"),
                chevron = true,
            ) {
                context.getSharedPreferences("ui", android.content.Context.MODE_PRIVATE).edit { putBoolean("asked_biometric", false) }
                state.toast("OpnTerm will offer it the next time you unlock with your password")
            }
            else -> SettingRow("Unlock with fingerprint", "No fingerprint is set up on this phone", anchor("unlock.fingerprint"))
        }
    }
    if (choosing) AutoLockDialog(autoLock, onChoose = { state.setAutoLock(it); choosing = false }) { choosing = false }
}

// ---------------------------------------------------------------------------
// Synced: Workspaces
// ---------------------------------------------------------------------------

/** Workspaces: the ones on this phone (tap to show one), and the account on a server. */
@Composable
private fun SettingsWorkspaces(state: AppState, row: String?) {
    val (title, tag, intro) = pageHeader("workspaces")
    val workspaces by state.workspaces.collectAsStateWithLifecycle()
    val shown = shownWorkspaceNow(state)
    WorkspacesContent(
        title, tag, intro, row, workspaces, shown,
        onBack = { state.go(Screen.Settings) },
        onShow = { state.setWorkspacePick(it) },
        onAccount = { state.go(Screen.Servers) },
        onMembers = { state.go(Screen.Members(it)) },
    )
}

@Composable
fun WorkspacesContent(
    title: String,
    tag: String?,
    intro: String?,
    row: String?,
    workspaces: List<WorkspaceInfo>,
    shown: String?,
    onBack: () -> Unit,
    onShow: (String) -> Unit,
    onAccount: () -> Unit,
    onMembers: (String) -> Unit,
) {
    SettingsPageFrame(title, tag, intro, onBack, row) { anchor ->
        Column(anchor("workspaces.list")) {
            workspaces.forEach { w ->
                SettingRow(
                    w.name,
                    listOfNotNull(w.server?.let { "Synced with $it" } ?: "On this phone only", w.role?.let { "shared, you are $it" }).joinToString(" \u00b7 "),
                    trailing = { if (w.id == shown) Icon(Icons.Filled.Check, "Shown", tint = MaterialTheme.colorScheme.primary) },
                ) { onShow(w.id) }
                if (w.server != null && !w.guest) {
                    androidx.compose.material3.TextButton(onClick = { onMembers(w.id) }, modifier = Modifier.padding(start = 8.dp)) {
                        Text("Members of ${w.name}\u2026")
                    }
                }
            }
        }
        SettingRow(
            "Account",
            "Sign in, sign out or unlock a server; the account's workspaces appear above",
            anchor("workspaces.account"),
            chevron = true,
            onClick = onAccount,
        )
        PageNote("The one with the check is the workspace Hosts and Snippets show.")
    }
}

// ---------------------------------------------------------------------------
// Synced: Host defaults
// ---------------------------------------------------------------------------

/** Rows of Host defaults the phone cannot edit yet (they need the lists of hosts, networks or credentials). */
private val NOT_ON_PHONE = setOf("SignInAs", "JumpHosts", "Network")

/** The id of a row on the Host defaults page: "host-defaults.scrollback". */
private fun defaultsKey(r: EditorRow) = "host-defaults.${r.id.lowercase()}"

/**
 * Host defaults: what every host in the workspace starts with, in the host
 * editor's sections (Connection, Terminal, Monitoring, Routing, Security).
 */
@Composable
fun HostDefaultsContent(
    title: String,
    tag: String?,
    intro: String,
    scrollTo: String?,
    workspaceName: String?,
    workspaceChoices: List<Pair<String, String>>,
    onPickWorkspace: (String) -> Unit,
    kind: String,
    kinds: List<ProfileChoice>,
    onPickKind: (String) -> Unit,
    sections: List<HostDefaultsSection>,
    info: HostSectionsInfo?,
    draft: SectionsDraft?,
    profiles: List<ProfileChoice>,
    agentHint: String,
    snippets: List<SnippetInfo>,
    problem: String?,
    dirty: Boolean,
    onSave: () -> Unit,
    onBack: () -> Unit,
) {
    SettingsPageFrame(
        title, tag, intro, onBack, scrollTo,
        actions = { TextButton(enabled = dirty, onClick = onSave) { Text("Save") } },
    ) { anchor ->
        if (workspaceChoices.size > 1 && workspaceName != null) {
            Column(Modifier.padding(horizontal = 16.dp, vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text("Workspace", style = MaterialTheme.typography.titleSmall)
                Picker(workspaceName, workspaceChoices, onPickWorkspace)
            }
            HorizontalDivider()
        }
        val kindName = kinds.firstOrNull { it.id == kind }?.name ?: ""
        val (forLabel, everyHost, forText) = remember(kindName) { hostDefaultsFor(kindName) }
        Column(Modifier.padding(horizontal = 16.dp, vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(forLabel, style = MaterialTheme.typography.titleSmall)
            Picker(kindName.ifEmpty { everyHost }, listOf(everyHost to "") + kinds.map { it.name to it.id }, onPickKind)
            Text(forText, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        HorizontalDivider()
        if (info == null || draft == null) {
            PageNote(problem ?: "Loading…")
            return@SettingsPageFrame
        }
        CompositionLocalProvider(LocalOwnLabel provides if (kind.isEmpty()) "Set for the workspace" else "Set for this device type") {
            sections.forEach { s ->
                if (s.rows.isEmpty()) return@forEach
                Text(
                    s.label,
                    style = MaterialTheme.typography.titleMedium,
                    color = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 16.dp, bottom = 4.dp),
                )
                // The type is what a type's defaults are for.
                s.rows.filter { kind.isEmpty() || it.id != "DeviceType" }.forEach { r ->
                    Column(
                        anchor(defaultsKey(r)).padding(horizontal = 16.dp, vertical = 8.dp),
                        verticalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        if (r.label.isNotEmpty()) Text(r.label, style = MaterialTheme.typography.titleSmall)
                        if (r.help.isNotEmpty()) {
                            Text(r.help, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                        when (r.id) {
                            in NOT_ON_PHONE -> Text(
                                "Set on the desktop or the web. Hosts on this phone still follow it.",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                            "SudoPassword" -> DraftRow("FillSudo", info, draft, profiles, agentHint, snippets)
                            else -> DraftRow(r.id, info, draft, profiles, agentHint, snippets)
                        }
                    }
                    HorizontalDivider()
                }
            }
        }
        problem?.let { PageNote(it) }
    }
}

@Composable
fun HostDefaultsScreen(state: AppState, row: String?) {
    val (title, tag, _) = pageHeader("host-defaults")
    val workspaces by state.workspaces.collectAsStateWithLifecycle()
    val allSnippets by state.snippets.collectAsStateWithLifecycle()
    val initial = shownWorkspaceNow(state)
    var picked by androidx.compose.runtime.saveable.rememberSaveable { mutableStateOf<String?>(null) }
    val ws = picked ?: initial ?: workspaces.firstOrNull()?.id
    val sections = remember { hostDefaultsSections() }
    val agentHint = remember { state.core.hostEditorAgentHint() }
    var kind by androidx.compose.runtime.saveable.rememberSaveable { mutableStateOf("") }
    var kinds by remember(ws) { mutableStateOf<List<ProfileChoice>>(emptyList()) }
    var info by remember(ws, kind) { mutableStateOf<HostSectionsInfo?>(null) }
    var draft by remember(ws, kind) { mutableStateOf<SectionsDraft?>(null) }
    var start by remember(ws, kind) { mutableStateOf<uniffi.opnterm_mobile.HostSectionsInput?>(null) }
    var profiles by remember { mutableStateOf<List<ProfileChoice>>(emptyList()) }
    var problem by remember(ws, kind) { mutableStateOf<String?>(null) }
    var leaving by remember { mutableStateOf<(() -> Unit)?>(null) }
    var reload by remember { mutableStateOf(0) }
    LaunchedEffect(ws, kind, reload) {
        val id = ws ?: return@LaunchedEffect
        runCatching {
            kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.Default) {
                Triple(state.core.workspaceDefaults(id, kind), state.core.deviceProfiles(), state.core.workspaceDefaultKinds(id))
            }
        }.onSuccess { (i, p, k) ->
            info = i
            profiles = p
            kinds = k
            draft = SectionsDraft(i).also { start = it.input() }
            problem = null
        }.onFailure { problem = it.message ?: "Unlock the workspace to see its Host defaults." }
    }
    val dirty = draft?.let { it.input() != start } ?: false
    fun save(then: () -> Unit) {
        val id = ws ?: return
        val d = draft ?: return
        runCatching { state.core.saveWorkspaceDefaults(id, kind, d.input()) }
            .onSuccess { changed ->
                if (changed) state.toast("Host defaults saved")
                state.reloadHosts()
                reload++
                then()
            }
            .onFailure { problem = it.message }
    }
    val back = { state.guardUnsaved = false; state.go(Screen.Settings) }
    val tryBack = { if (dirty) leaving = back else back() }
    BackHandler { tryBack() }
    // Leaving by the bottom tabs (or anything else that calls state.go) asks
    // the same question: AppState holds the move until it is answered.
    LaunchedEffect(dirty) { state.guardUnsaved = dirty }
    DisposableEffect(Unit) { onDispose { state.guardUnsaved = false } }
    val wanted by state.unsavedLeave.collectAsStateWithLifecycle()
    LaunchedEffect(wanted) {
        wanted?.let { target ->
            state.unsavedLeave.value = null
            leaving = { state.guardUnsaved = false; state.go(target) }
        }
    }
    HostDefaultsContent(
        title, tag, hostDefaultsIntro(), row,
        workspaces.firstOrNull { it.id == ws }?.name,
        workspaces.map { it.name to it.id },
        { id -> if (dirty && id != ws) leaving = { picked = id } else picked = id },
        kind, kinds,
        { k -> if (dirty && k != kind) leaving = { kind = k } else kind = k },
        sections, info, draft, profiles, agentHint,
        allSnippets.filter { it.workspaceId == ws },
        problem, dirty,
        onSave = { save {} },
        onBack = tryBack,
    )
    leaving?.let { go ->
        AlertDialog(
            onDismissRequest = { leaving = null },
            title = { Text("Save your changes?") },
            text = { Text("Host defaults changed. Hosts that follow them pick the new values up when you save.") },
            confirmButton = { TextButton(onClick = { leaving = null; save(go) }) { Text("Save") } },
            dismissButton = {
                Row {
                    TextButton(onClick = { leaving = null }) { Text("Keep editing") }
                    TextButton(onClick = { leaving = null; go() }) { Text("Discard") }
                }
            },
        )
    }
}

// ---------------------------------------------------------------------------
// About
// ---------------------------------------------------------------------------

/** About: the logo, the version, the GitHub links and the note that nothing about your hosts is sent. */
@Composable
fun AboutContent(
    info: AboutInfo,
    scrollTo: String?,
    banner: @Composable () -> Unit,
    canCheck: Boolean,
    logo: @Composable (Dp) -> Unit,
    onBack: () -> Unit,
    onOpen: (String) -> Unit,
    onCopyVersion: () -> Unit,
    onCheck: () -> Unit,
    onCredits: () -> Unit,
) {
    SettingsPageFrame("About", null, null, onBack, scrollTo) { anchor ->
        Column(
            Modifier.fillMaxWidth().padding(top = 28.dp, bottom = 20.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            logo(72.dp)
            Text("OpnTerm", style = MaterialTheme.typography.titleLarge)
            Text(
                "${info.version} · Android · GPL-3.0",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = TextAlign.Center,
            )
        }
        banner()
        HorizontalDivider()
        SettingRow(
            "Version", info.versionLine, anchor("about.version"),
            trailing = { Icon(Icons.Filled.ContentCopy, "Copy the version", tint = MaterialTheme.colorScheme.onSurfaceVariant) },
            onClick = onCopyVersion,
        )
        if (canCheck) {
            SettingRow("Check for updates", null, trailing = {
                Icon(Icons.Filled.SystemUpdate, null, tint = MaterialTheme.colorScheme.onSurfaceVariant)
            }, onClick = onCheck)
        }
        LinkRow(Icons.Filled.Star, info.starTitle, info.starText, anchor("about.star")) { onOpen(info.starUrl) }
        LinkRow(Icons.Filled.BugReport, info.reportTitle, info.reportText, anchor("about.report")) { onOpen(info.reportUrl) }
        LinkRow(Icons.Filled.Lightbulb, info.featureTitle, info.featureText, anchor("about.feature")) { onOpen(info.featureUrl) }
        Column(anchor("about.links")) {
            info.links.forEach { l -> LinkRow(Icons.Filled.Code, l.label, l.url.removePrefix("https://")) { onOpen(l.url) } }
        }
        SettingRow("Colour themes", "Their authors and licences", anchor("about.colour-themes"), chevron = true, onClick = onCredits)
        PageNote(info.note)
    }
}

@Composable
private fun LinkRow(icon: androidx.compose.ui.graphics.vector.ImageVector, title: String, detail: String, modifier: Modifier = Modifier, onClick: () -> Unit) {
    SettingRow(
        title, detail, modifier,
        trailing = {
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                Icon(icon, null, tint = MaterialTheme.colorScheme.primary)
                Icon(Icons.AutoMirrored.Filled.OpenInNew, "Opens in your browser", tint = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        },
        onClick = onClick,
    )
}

@Composable
fun AboutScreen(state: AppState, row: String?) {
    val context = LocalContext.current
    val update by state.updater.state.collectAsStateWithLifecycle()
    var credits by remember { mutableStateOf(false) }
    val info = remember { aboutInfo(Build.VERSION.RELEASE, Build.MODEL) }
    AboutContent(
        info, row,
        banner = { UpdateBanner(state, update) },
        canCheck = state.updater.supported,
        logo = { AppMark(it) },
        onBack = { state.go(Screen.Settings) },
        onOpen = { url ->
            runCatching {
                context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            }.onFailure { state.toast("No browser to open the link") }
        },
        onCopyVersion = {
            context.getSystemService(ClipboardManager::class.java)
                .setPrimaryClip(ClipData.newPlainText("OpnTerm version", info.versionLine))
            state.toast("Version copied")
        },
        onCheck = { state.checkForUpdates(force = true) },
        onCredits = { credits = true },
    )
    if (credits) ThemeCreditsDialog { credits = false }
}
