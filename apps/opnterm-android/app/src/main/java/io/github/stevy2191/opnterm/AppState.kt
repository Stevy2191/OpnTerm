// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm

import android.app.Application
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import io.github.stevy2191.opnterm.security.BiometricVault
import io.github.stevy2191.opnterm.update.Updater
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.opnterm_mobile.HostInfo
import uniffi.opnterm_mobile.WorkspaceGroupInfo
import uniffi.opnterm_mobile.HostInput
import uniffi.opnterm_mobile.FolderInfo
import uniffi.opnterm_mobile.AddedNetwork
import uniffi.opnterm_mobile.NetworkChoice
import uniffi.opnterm_mobile.NetworkFormInput
import uniffi.opnterm_mobile.NetworkInfo
import uniffi.opnterm_mobile.TestStepInfo
import uniffi.opnterm_mobile.SnippetInfo
import uniffi.opnterm_mobile.SnippetInput
import uniffi.opnterm_mobile.LinkCheck
import uniffi.opnterm_mobile.LinkStep
import uniffi.opnterm_mobile.ServerInfo
import uniffi.opnterm_mobile.ServerStatusCard
import uniffi.opnterm_mobile.WorkspaceInfo
import uniffi.opnterm_mobile.PastedImage
import uniffi.opnterm_mobile.LookPrefs
import uniffi.opnterm_mobile.defaultLook
import uniffi.opnterm_mobile.migratedLook
import uniffi.opnterm_mobile.ApprovalAction
import uniffi.opnterm_mobile.ApprovalItem
import uniffi.opnterm_mobile.ApprovalVerdict
import io.github.stevy2191.opnterm.session.OpenSession
import android.net.Uri
import android.widget.Toast

sealed interface Screen {
    data object Setup : Screen
    /** `recoveryKey`: shown once, right after the vault was created. */
    data class Recovery(val recoveryKey: String, val password: String) : Screen
    data object Unlock : Screen
    /** Quick connect, open sessions and pinned hosts. */
    data object Home : Screen
    data object Dashboard : Screen
    data object Hosts : Screen
    data object Snippets : Screen
    data object Networks : Screen
    data object Servers : Screen
    /** Members of a server workspace (#131); Back returns to Settings' Workspaces. */
    data class Members(val workspaceId: String) : Screen
    /** The saved passwords and keys (Settings' Credentials); Back returns to Settings. */
    data object Credentials : Screen
    /** One credential's page; Back returns to the list. */
    data class Credential(val id: String) : Screen
    data object Sessions : Screen
    data object Tools : Screen
    data object Settings : Screen
    /**
     * One page of Settings: "general", "appearance", "terminal", "unlock",
     * "workspaces", "host-defaults" or "about" (Servers, Networks and
     * Credentials have their own). `row`: the row to scroll to, from a
     * search. Back returns to Settings.
     */
    data class SettingsPage(val key: String, val row: String? = null) : Screen
    /** Search across open sessions, hosts and snippets (from Home). */
    data object Search : Screen
    /** A host's files, over the SFTP of an open SSH session; Back returns to Tools or the terminal. */
    data class Files(val sessionId: Long, val fromTools: Boolean) : Screen
    data class Terminal(val sessionId: Long) : Screen
    /**
     * The host's tmux sessions. `pick`: shown before a terminal (Connect
     * opens it in place of this screen; with none running, a new session
     * opens at once).
     */
    data class Tmux(val hostId: String, val pick: Boolean) : Screen
    /** The host's systemd services (#107); Back returns to Tools. */
    data class Services(val hostId: String) : Screen
    data class Docker(val hostId: String) : Screen
    /** The script library (#18); Back returns to Tools. */
    data object Scripts : Screen
    /** Scripts run on hosts (#19); `scriptId`: start a new run of it. */
    data class Runs(val scriptId: String?) : Screen
    /** Backup destinations (#21); Back returns to Tools. */
    data object Destinations : Screen
    /** Settings > Notifications (#111); Back returns to Settings. */
    data object Notifications : Screen
    /** The servers' notifications, newest first (#111). */
    data object Notices : Screen
    /** Requests a rule held for approval, and the rules (#110). */
    data object Approvals : Screen
    /** The linked servers' alerts on the hosts they monitor (#109); Back returns to Tools. */
    data object Alerts : Screen
    /** One host's metrics (#109); Back returns to Tools. */
    data class Metrics(val hostId: String) : Screen
    /** A host's tunnels, with every running one at the top (#109); Back returns to Tools. */
    data class Tunnels(val hostId: String) : Screen
}

/**
 * Where leaving a session returns after going from `from` to `to`: the screen
 * a terminal or tmux list was opened from. Going between sessions, or to a
 * session's files and back, keeps `back`.
 */
internal fun sessionBackAfter(back: Screen, from: Screen, to: Screen): Screen = when {
    to !is Screen.Terminal && to !is Screen.Tmux -> back
    from is Screen.Terminal || from is Screen.Tmux || from is Screen.Files -> back
    from == Screen.Setup || from == Screen.Unlock || from is Screen.Recovery -> Screen.Home
    else -> from
}

/** Navigation and the calls into the Rust core (off the main thread). */
class AppState(app: Application) : AndroidViewModel(app) {
    private val opn = app as OpnTermApp
    val core = opn.core
    val sessions = opn.sessions
    val biometric = BiometricVault(app)
    val updater = Updater(app)

    private val _screen = MutableStateFlow(startScreen())
    val screen: StateFlow<Screen> = _screen.asStateFlow()

    private val hostList = HostList<HostInfo, FolderInfo>({ core.hosts() }, { core.folders() })
    val hosts: StateFlow<List<HostInfo>> = hostList.hosts

    private val _snippets = MutableStateFlow<List<SnippetInfo>>(emptyList())
    val snippets: StateFlow<List<SnippetInfo>> = _snippets.asStateFlow()

    private val _networks = MutableStateFlow<List<NetworkInfo>>(emptyList())
    val networks: StateFlow<List<NetworkInfo>> = _networks.asStateFlow()

    /** The workspace's Network default. */
    private val _workspaceNetwork = MutableStateFlow<NetworkChoice>(NetworkChoice.Direct)
    val workspaceNetwork: StateFlow<NetworkChoice> = _workspaceNetwork.asStateFlow()

    /** "Home (WG) ↓ 2.5 MB ↑ 900 bytes" while a network is up. */
    private val _networksLine = MutableStateFlow<String?>(null)
    val networksLine: StateFlow<String?> = _networksLine.asStateFlow()

    private val uiPrefs = app.getSharedPreferences("ui", android.content.Context.MODE_PRIVATE)

    /** Lock the vault after this long in the background; 0 = never. */
    private val _autoLockMinutes = MutableStateFlow(uiPrefs.getInt(KEY_AUTO_LOCK, DEFAULT_AUTO_LOCK))
    val autoLockMinutes: StateFlow<Int> = _autoLockMinutes.asStateFlow()

    fun setAutoLock(minutes: Int) {
        uiPrefs.edit().putInt(KEY_AUTO_LOCK, minutes).apply()
        _autoLockMinutes.value = minutes
    }

    /** Linked server accounts. */
    private val _servers = MutableStateFlow<List<ServerInfo>>(emptyList())
    val servers: StateFlow<List<ServerInfo>> = _servers.asStateFlow()

    /** The unlocked workspaces, for choosing where a new host goes. */
    private val _workspaces = MutableStateFlow<List<WorkspaceInfo>>(emptyList())
    val workspaces: StateFlow<List<WorkspaceInfo>> = _workspaces.asStateFlow()

    private val _syncing = MutableStateFlow(false)
    val syncing: StateFlow<Boolean> = _syncing.asStateFlow()

    init {
        // Sync linked servers every minute while the app runs unlocked.
        viewModelScope.launch {
            while (true) {
                kotlinx.coroutines.delay(SYNC_EVERY_MS)
                if (core.isUnlocked() && _servers.value.isNotEmpty()) syncNow()
            }
        }
    }

    private val _busy = MutableStateFlow(false)
    val busy: StateFlow<Boolean> = _busy.asStateFlow()

    /** Pasting an image copies it to the host and types its path (#94). */
    private val _pasteImages = MutableStateFlow(uiPrefs.getBoolean(KEY_PASTE_IMAGES, true))
    val pasteImages: StateFlow<Boolean> = _pasteImages.asStateFlow()

    fun setPasteImages(on: Boolean) {
        uiPrefs.edit().putBoolean(KEY_PASTE_IMAGES, on).apply()
        _pasteImages.value = on
    }

    /**
     * The look (#112): skin or colour theme, the pair "Match system" uses,
     * accent colour and terminal theme. Kept on the phone and, unless the
     * phone keeps its own, the account's: a look another device saved is
     * taken after each sync, and a change here is saved for the account.
     */
    private val _look = MutableStateFlow(storedLook())
    val look: StateFlow<LookPrefs> = _look.asStateFlow()
    private val _ownLook = MutableStateFlow(uiPrefs.getBoolean(KEY_OWN_LOOK, false))
    val ownLook: StateFlow<Boolean> = _ownLook.asStateFlow()

    private fun storedLook(): LookPrefs {
        val d = defaultLook()
        // A removed skin (Steampunk) is its replacement, as the core says.
        return migratedLook(LookPrefs(
            theme = uiPrefs.getString(KEY_LOOK_THEME, null) ?: d.theme,
            light = uiPrefs.getString(KEY_LOOK_LIGHT, null) ?: d.light,
            dark = uiPrefs.getString(KEY_LOOK_DARK, null) ?: d.dark,
            accent = uiPrefs.getString(KEY_LOOK_ACCENT, null),
            terminal = uiPrefs.getString(KEY_LOOK_TERMINAL, null),
        ))
    }

    private fun keepLook(l: LookPrefs) {
        uiPrefs.edit()
            .putString(KEY_LOOK_THEME, l.theme)
            .putString(KEY_LOOK_LIGHT, l.light)
            .putString(KEY_LOOK_DARK, l.dark)
            .putString(KEY_LOOK_ACCENT, l.accent)
            .putString(KEY_LOOK_TERMINAL, l.terminal)
            .apply()
        _look.value = l
    }

    /** A look picked here: kept, and saved for the account. */
    fun setLook(l: LookPrefs) {
        if (l == _look.value) return
        keepLook(l)
        if (!_ownLook.value) {
            viewModelScope.launch(Dispatchers.IO) {
                runCatching { core.saveAccountLook(l) }
                if (_servers.value.isNotEmpty()) withContext(Dispatchers.Main) { syncNow() }
            }
        }
    }

    fun setOwnLook(own: Boolean) {
        uiPrefs.edit().putBoolean(KEY_OWN_LOOK, own).apply()
        _ownLook.value = own
        if (!own) followAccountLook()
    }

    /**
     * Takes the account's look, unless the phone keeps its own; an account
     * without one yet takes the phone's (as on the desktop).
     */
    private fun followAccountLook() {
        if (_ownLook.value) return
        viewModelScope.launch {
            val synced = withContext(Dispatchers.IO) { runCatching { core.accountLook() }.getOrNull() }
            if (_ownLook.value) return@launch
            when {
                synced == null -> withContext(Dispatchers.IO) { runCatching { core.saveAccountLook(_look.value) } }
                synced != _look.value -> keepLook(synced)
            }
        }
    }

    /**
     * The extra-key rows this phone shows (Settings > Keyboard): the
     * `key_rows` setting as JSON, or null for the default keys. Kept here,
     * per device, and handed to each terminal ([Session.setKeyRows]).
     */
    private val _keyRows = MutableStateFlow(uiPrefs.getString(KEY_KEY_ROWS, null))
    val keyRows: StateFlow<String?> = _keyRows.asStateFlow()

    fun setKeyRows(json: String?) {
        uiPrefs.edit().apply { if (json == null) remove(KEY_KEY_ROWS) else putString(KEY_KEY_ROWS, json) }.apply()
        _keyRows.value = json
    }

    /** The terminal shows the host's CPU, memory and root disk (#115). */
    private val _hostStats = MutableStateFlow(uiPrefs.getBoolean(KEY_HOST_STATS, true))
    val hostStats: StateFlow<Boolean> = _hostStats.asStateFlow()

    fun setHostStats(on: Boolean) {
        uiPrefs.edit().putBoolean(KEY_HOST_STATS, on).apply()
        _hostStats.value = on
    }

    /**
     * Images shared to OpnTerm ("Share > OpnTerm"), waiting to be pasted.
     * `hostId` null: the host isn't chosen yet; else the terminal of that
     * host pastes them once it is connected.
     */
    data class Shared(val images: List<PastedImage>, val hostId: String? = null)

    private val _shared = MutableStateFlow<Shared?>(null)
    val shared: StateFlow<Shared?> = _shared.asStateFlow()

    /** Reads images shared to OpenTerm (off the main thread). */
    fun receiveShare(uris: List<Uri>) {
        if (uris.isEmpty()) return
        viewModelScope.launch {
            val images = withContext(Dispatchers.IO) { readImages(uris) }
            if (images.isEmpty()) {
                toast("Only images can be shared to OpnTerm (PNG, JPEG, GIF or WebP).")
            } else {
                _shared.value = Shared(images)
            }
        }
    }

    /** Images on the clipboard or picked: pasted into `open`. */
    fun pasteUris(open: OpenSession, uris: List<Uri>) {
        viewModelScope.launch {
            val images = withContext(Dispatchers.IO) { readImages(uris) }
            if (images.isEmpty()) {
                toast("That isn't an image OpnTerm can paste (PNG, JPEG, GIF or WebP).")
            } else {
                pasteImages(open, images)
            }
        }
    }

    private fun readImages(uris: List<Uri>): List<PastedImage> {
        val resolver = getApplication<Application>().contentResolver
        return uris.mapNotNull { uri ->
            runCatching {
                val mime = resolver.getType(uri) ?: ""
                val name = uri.lastPathSegment ?: ""
                val bytes = resolver.openInputStream(uri)?.use { input ->
                    val out = java.io.ByteArrayOutputStream()
                    val buf = ByteArray(64 * 1024)
                    while (true) {
                        val n = input.read(buf)
                        if (n < 0) break
                        out.write(buf, 0, n)
                        if (out.size() > MAX_IMAGE_BYTES) return@runCatching null
                    }
                    out.toByteArray()
                } ?: return@runCatching null
                PastedImage(mime, name, bytes)
            }.getOrNull()
        }
    }

    /** The shared images go to `host`: its open terminal, or a new one. */
    fun shareTo(host: HostInfo) {
        val s = _shared.value ?: return
        _shared.value = s.copy(hostId = host.id)
        val open = sessions.sessions.value.lastOrNull { it.host.id == host.id }
        if (open != null && open.status.value !is io.github.stevy2191.opnterm.session.SessionStatus.Closed) {
            go(Screen.Terminal(open.id))
        } else {
            connect(host)
        }
    }

    fun dropShared() {
        _shared.value = null
    }

    /** Called by a connected terminal: pastes the images shared to its host. */
    fun takeShared(open: OpenSession) {
        val s = _shared.value ?: return
        if (s.hostId != open.host.id) return
        _shared.value = null
        pasteImages(open, s.images)
    }

    /** Copies `images` to `open`'s host and types their paths. */
    fun pasteImages(open: OpenSession, images: List<PastedImage>) {
        if (!_pasteImages.value) {
            toast("Pasting images is off (Hosts, menu).")
            return
        }
        val session = open.session ?: return
        toast(if (images.size == 1) "Copying the image to the host…" else "Copying the images to the host…")
        viewModelScope.launch {
            val r = withContext(Dispatchers.IO) { runCatching { session.pasteImages(images, "") } }
            toast(r.getOrElse { it.message ?: it.toString() })
        }
    }

    fun toast(text: String) {
        Toast.makeText(getApplication(), text, Toast.LENGTH_LONG).show()
    }

    /** A Link a phone code opened from outside (opnterm://link), for Servers. */
    private val _pendingPair = MutableStateFlow<uniffi.opnterm_mobile.PairInfo?>(null)
    val pendingPair: StateFlow<uniffi.opnterm_mobile.PairInfo?> = _pendingPair.asStateFlow()

    /** An opnterm://link link: Servers opens Link a server with it. */
    fun openPairLink(text: String) {
        val pair = uniffi.opnterm_mobile.readPairCode(text) ?: return
        _pendingPair.value = pair
        if (core.isUnlocked()) go(Screen.Servers)
    }

    /** Home, Servers when a Link a phone link is waiting, or a notification's link. */
    private fun afterUnlock(): Screen {
        if (_pendingPair.value != null) return Screen.Servers
        // Approve or Deny on a notification, tapped while locked (#110).
        pendingVote?.let { v ->
            pendingVote = null
            castVote(v)
            return Screen.Approvals
        }
        val link = pendingLink?.also { pendingLink = null } ?: return Screen.Home
        return linkScreen(Uri.parse(link)) ?: Screen.Home
    }

    /** A notification's link opened while the vault was locked (#111). */
    private var pendingLink: String? = null

    /** A host to open in Hosts, from a notification's link (#111). */
    private val _openHost = MutableStateFlow<String?>(null)
    val openHost: StateFlow<String?> = _openHost.asStateFlow()

    fun takeOpenHost() {
        _openHost.value = null
    }

    /**
     * An opnterm:// link: opnterm://link (Link a phone), or a server
     * notification's (#111) opnterm://host/<id>, runs, account or notices.
     */
    fun openLink(text: String) {
        val uri = runCatching { Uri.parse(text) }.getOrNull() ?: return
        if (uri.scheme != "opnterm") return
        if (uri.host == "link") {
            openPairLink(text)
            return
        }
        if (!core.isUnlocked()) {
            pendingLink = text
            return
        }
        linkScreen(uri)?.let { go(it) }
    }

    private fun linkScreen(uri: Uri): Screen? = when (uri.host) {
        "host" -> uri.pathSegments.firstOrNull()?.let {
            _openHost.value = it
            Screen.Hosts
        }
        "runs" -> Screen.Runs(null)
        "account" -> Screen.Servers
        "notices" -> Screen.Notices
        "approvals" -> Screen.Approvals
        else -> null
    }

    /** Server notifications not looked at yet (#111). */
    private val _unreadNotices = MutableStateFlow(0)
    val unreadNotices: StateFlow<Int> = _unreadNotices.asStateFlow()

    fun reloadUnreadNotices() {
        viewModelScope.launch(Dispatchers.IO) { _unreadNotices.value = core.unreadNotices().toInt() }
    }

    fun takePair() {
        _pendingPair.value = null
    }

    /**
     * What Home shows: "all", "local" (this phone's own)
     * or a linked server's account id. Sessions keep running whatever is
     * shown.
     */
    private val _scope = MutableStateFlow(uiPrefs.getString(KEY_SCOPE, SCOPE_ALL) ?: SCOPE_ALL)
    val scope: StateFlow<String> = _scope.asStateFlow()

    fun setScope(scope: String) {
        uiPrefs.edit().putString(KEY_SCOPE, scope).apply()
        _scope.value = scope
    }

    /** Whether a host or snippet in `workspaceId` is shown under `scope`. */
    fun inScope(scope: String, workspaceId: String, synced: Boolean, servers: List<ServerInfo>): Boolean =
        when (scope) {
            SCOPE_ALL -> true
            SCOPE_LOCAL -> !synced
            // A server that was removed: everything.
            else -> servers.firstOrNull { it.id == scope }?.workspaces?.any { it.id == workspaceId } ?: true
        }

    /**
     * The workspace Hosts and Snippets show (#99), as last picked; "" for
     * all of them. Only used while the switcher still offers it (see
     * [shownWorkspace]).
     */
    private val _workspacePick = MutableStateFlow(uiPrefs.getString(KEY_WORKSPACE, "") ?: "")
    val workspacePick: StateFlow<String> = _workspacePick.asStateFlow()

    /**
     * Shows a workspace. The switcher lists every one, so picking one that
     * what Home shows leaves out makes Home show everything again.
     */
    fun setWorkspacePick(id: String?) {
        if (id != null && _scope.value != SCOPE_ALL &&
            workspaceGroups(_scope.value, _servers.value, _workspaces.value).none { g -> g.workspaces.any { it.id == id } }
        ) {
            setScope(SCOPE_ALL)
        }
        uiPrefs.edit().putString(KEY_WORKSPACE, id ?: "").apply()
        _workspacePick.value = id ?: ""
    }

    /** The switcher's workspaces, grouped, for what `scope` shows. */
    fun workspaceGroups(scope: String, servers: List<ServerInfo>, workspaces: List<WorkspaceInfo>): List<WorkspaceGroupInfo> =
        uniffi.opnterm_mobile.workspaceGroups(workspaces, servers, scope)

    /** The workspace Hosts and Snippets show, or null for all of them. */
    fun shownWorkspace(groups: List<WorkspaceGroupInfo>, pick: String): String? =
        uniffi.opnterm_mobile.shownWorkspace(groups, pick.ifEmpty { null })

    /** Where a new host or snippet goes by default: the shown workspace, else the shown server's. */
    fun defaultWorkspace(): String? {
        // Not one the person's role can't change.
        val may = _workspaces.value.filter { it.canEdit }.map { it.id }.toSet()
        return shownWorkspace(workspaceGroups(_scope.value, _servers.value, _workspaces.value), _workspacePick.value)?.takeIf { it in may }
            ?: _servers.value.firstOrNull { it.id == _scope.value }?.workspaces?.firstOrNull { it.id in may }?.id
    }

    /** Hosts pinned to Home, by id (on this phone only). */
    private val _pinned = MutableStateFlow(uiPrefs.getStringSet(KEY_PINNED, emptySet())!!.toSet())
    val pinned: StateFlow<Set<String>> = _pinned.asStateFlow()

    fun setPinned(hostId: String, on: Boolean) {
        val next = if (on) _pinned.value + hostId else _pinned.value - hostId
        uiPrefs.edit().putStringSet(KEY_PINNED, next).apply()
        _pinned.value = next
    }

    // ----- the host list (#103) -----

    val folders: StateFlow<List<FolderInfo>> = hostList.folders

    /** What the signed-in servers see of the hosts they monitor: host id to "up", "down" or "attention". */
    private val _hostStatus = MutableStateFlow<Map<String, String>>(emptyMap())
    val hostStatus: StateFlow<Map<String, String>> = _hostStatus.asStateFlow()

    fun reloadHostStatus() {
        viewModelScope.launch(Dispatchers.IO) {
            _hostStatus.value = runCatching { core.hostStatuses() }.getOrDefault(emptyList())
                .associate { it.hostId to it.status }
        }
    }

    /** What each host row shows (Customize list). */
    private val _rowParts = MutableStateFlow(uiPrefs.getStringSet(KEY_ROW_PARTS, null)?.toSet() ?: ROW_PARTS.map { it.first }.toSet())
    val rowParts: StateFlow<Set<String>> = _rowParts.asStateFlow()

    fun setRowPart(part: String, on: Boolean) {
        val next = if (on) _rowParts.value + part else _rowParts.value - part
        uiPrefs.edit().putStringSet(KEY_ROW_PARTS, next).apply()
        _rowParts.value = next
    }

    /** How the host list is sorted: "name", "address", "last" or "custom". */
    private val _hostSort = MutableStateFlow(uiPrefs.getString(KEY_HOST_SORT, "name") ?: "name")
    val hostSort: StateFlow<String> = _hostSort.asStateFlow()

    /** How the Snippets screen sorts (#109): "saved" (their saved order) or "name". */
    private val _snippetSort = MutableStateFlow(uiPrefs.getString(KEY_SNIPPET_SORT, "saved") ?: "saved")
    val snippetSort: StateFlow<String> = _snippetSort.asStateFlow()

    fun setSnippetSort(sort: String) {
        uiPrefs.edit().putString(KEY_SNIPPET_SORT, sort).apply()
        _snippetSort.value = sort
    }

    /** Whether Files lists hidden files (names starting with a dot); off until turned on. */
    private val _showHidden = MutableStateFlow(uiPrefs.getBoolean(KEY_SHOW_HIDDEN, false))
    val showHidden: StateFlow<Boolean> = _showHidden.asStateFlow()

    fun setShowHidden(on: Boolean) {
        uiPrefs.edit().putBoolean(KEY_SHOW_HIDDEN, on).apply()
        _showHidden.value = on
    }

    fun setHostSort(sort: String) {
        uiPrefs.edit().putString(KEY_HOST_SORT, sort).apply()
        _hostSort.value = sort
    }

    /** When each host was last connected from this phone (ms), for Sort by last connected. */
    private val _lastConnected = MutableStateFlow(
        (uiPrefs.getStringSet(KEY_LAST_CONNECTED, emptySet()) ?: emptySet()).mapNotNull {
            val i = it.lastIndexOf('=')
            if (i < 0) null else it.substring(0, i) to (it.substring(i + 1).toLongOrNull() ?: 0L)
        }.toMap(),
    )
    val lastConnected: StateFlow<Map<String, Long>> = _lastConnected.asStateFlow()

    private fun noteConnected(hostId: String) {
        if (hostId.startsWith("quick:")) return
        val next = _lastConnected.value + (hostId to System.currentTimeMillis())
        uiPrefs.edit().putStringSet(KEY_LAST_CONNECTED, next.map { "${it.key}=${it.value}" }.toSet()).apply()
        _lastConnected.value = next
    }

    /**
     * Opens the host's files: its open SSH terminal's, else a new terminal's
     * once it connects. From Tools (#109), Back goes to Tools.
     */
    fun openFiles(host: HostInfo, fromTools: Boolean = false) {
        guard(listOf(filesItem(host.id)), "Open files on ${host.name}") { openFilesNow(host, fromTools) }
    }

    /** Files of open terminal `open`, once approved when a rule holds it (#110). */
    fun openFilesOf(open: OpenSession, fromTools: Boolean) {
        guard(listOf(filesItem(open.host.id)), "Open files on ${open.host.name}") {
            // The terminal may have closed while it waited.
            if (open.status.value != io.github.stevy2191.opnterm.session.SessionStatus.Connected) return@guard null
            go(Screen.Files(open.id, fromTools))
            true
        }
    }

    fun filesItem(hostId: String) = ApprovalItem(hostId, ApprovalAction.Files, "Open files", "", null)

    /**
     * Starts the host's tunnel (#109), once approved when a rule holds it
     * (#110). `approved`: the user said yes to the forwards that need it.
     */
    fun startTunnel(host: HostInfo, approved: Boolean, done: () -> Unit = {}) {
        val item = ApprovalItem(host.id, ApprovalAction.Tunnel, "Start tunnels", "", null)
        guard(listOf(item), "Start tunnels on ${host.name}") {
            val r = withContext(Dispatchers.IO) { runCatching { core.startTunnel(host.id, approved) } }
            countTunnels()
            r.onFailure { toast(it.message ?: it.toString()) }
            done()
            r.isSuccess
        }
    }

    fun stopTunnel(hostId: String, done: () -> Unit = {}) {
        viewModelScope.launch {
            withContext(Dispatchers.IO) { core.stopTunnel(hostId) }
            countTunnels()
            done()
        }
    }

    /** Waiting to reconnect: try now; stopped: start again. */
    fun restartTunnel(hostId: String, done: () -> Unit = {}) {
        viewModelScope.launch {
            val r = withContext(Dispatchers.IO) { runCatching { core.restartTunnel(hostId) } }
            countTunnels()
            r.onFailure { toast(it.message ?: it.toString()) }
            done()
        }
    }

    /** Tells the background service how many tunnels run. */
    suspend fun countTunnels() {
        val n = withContext(Dispatchers.IO) { core.tunnelsActive().toInt() }
        sessions.setTunnels(n)
    }

    private fun openFilesNow(host: HostInfo, fromTools: Boolean): Boolean {
        val open = sessions.sessions.value.firstOrNull {
            it.host.id == host.id && it.status.value == io.github.stevy2191.opnterm.session.SessionStatus.Connected
        }
        if (open != null) {
            go(Screen.Files(open.id, fromTools))
            return true
        }
        return try {
            val s = sessions.open(host)
            noteConnected(host.id)
            go(Screen.Terminal(s.id))
            viewModelScope.launch {
                val st = s.status.first { it !is io.github.stevy2191.opnterm.session.SessionStatus.Connecting }
                if (st == io.github.stevy2191.opnterm.session.SessionStatus.Connected && _screen.value == Screen.Terminal(s.id)) {
                    go(Screen.Files(s.id, fromTools))
                }
            }
            true
        } catch (e: Exception) {
            _error.value = e.message ?: e.toString()
            false
        }
    }

    fun moveHosts(ids: List<String>, workspaceId: String, folderId: String?, done: () -> Unit = {}) = run {
        withContext(Dispatchers.Default) { core.moveHosts(ids, workspaceId, folderId) }
        reloadHostsNow()
        done()
        syncNow()
    }

    fun reorderHost(id: String, after: String?) = run {
        withContext(Dispatchers.Default) { core.reorderHost(id, after) }
        reloadHostsNow()
        syncNow()
    }

    fun newFolder(workspaceId: String, parentId: String?, name: String, done: (String) -> Unit) = run {
        val id = withContext(Dispatchers.Default) { core.newFolder(workspaceId, parentId, name) }
        reloadHostsNow()
        done(id)
        syncNow()
    }

    private suspend fun reloadHostsNow() {
        withContext(Dispatchers.Default) {
            hostList.reload()
        }
    }

    /** The Quick connect sheet: saves the host when asked, then connects. */
    fun quickConnect(input: uniffi.opnterm_mobile.QuickInput, done: () -> Unit) = run {
        val host = withContext(Dispatchers.Default) { core.quickConnect(input, if (input.save) defaultWorkspace() else null) }
        if (input.save) reloadHostsNow()
        done()
        connect(host)
        if (input.save) syncNow()
    }

    /** Tests the host as the editor holds it; `done` gets null when it signed in, else why not. */
    fun testHost(input: HostInput, done: (String?) -> Unit) {
        viewModelScope.launch {
            val r = withContext(Dispatchers.IO) { runCatching { core.testHost(input) } }
            done(r.exceptionOrNull()?.let { it.message ?: it.toString() })
        }
    }

    private val _credentials = MutableStateFlow<List<uniffi.opnterm_mobile.CredentialInfo>>(emptyList())
    val credentials: StateFlow<List<uniffi.opnterm_mobile.CredentialInfo>> = _credentials.asStateFlow()

    fun reloadCredentials() {
        viewModelScope.launch(Dispatchers.Default) { _credentials.value = core.credentials() }
    }

    fun saveCredential(input: uniffi.opnterm_mobile.CredentialInput, done: () -> Unit) = run {
        withContext(Dispatchers.Default) { core.saveCredential(input) }
        _credentials.value = withContext(Dispatchers.Default) { core.credentials() }
        reloadHostsNow()
        done()
        syncNow()
    }

    /** Copies a credential (secret included, inside the core); `done` gets the copy's id. */
    fun duplicateCredential(id: String, done: (String) -> Unit) = run {
        val copy = withContext(Dispatchers.Default) { core.duplicateCredential(id) }
        _credentials.value = withContext(Dispatchers.Default) { core.credentials() }
        done(copy)
        syncNow()
    }

    fun deleteCredential(id: String) = run {
        withContext(Dispatchers.Default) { core.deleteCredential(id) }
        _credentials.value = withContext(Dispatchers.Default) { core.credentials() }
        reloadHostsNow()
        syncNow()
    }

    /** Quick connect: `user@host:port` as a host that isn't saved, or null. */
    fun quickHost(text: String): HostInfo? = runCatching { core.quickHost(text) }.getOrNull()

    private val _error = MutableStateFlow<String?>(null)
    val error: StateFlow<String?> = _error.asStateFlow()

    private fun startScreen(): Screen = when {
        core.needsSetup() -> Screen.Setup
        core.isUnlocked() -> Screen.Home
        else -> Screen.Unlock
    }

    /** True while Host defaults has unsaved changes: `go` asks first (see `unsavedLeave`). */
    @Volatile var guardUnsaved = false

    /** The screen a `go` was held back from while Host defaults is dirty; its page asks to save. */
    val unsavedLeave = MutableStateFlow<Screen?>(null)

    /** Where Networks' Back returns: Home when it was opened from there, else Settings. */
    var networksBack: Screen = Screen.Settings
        private set

    /** Where a session's terminal or tmux list returns when it is left or closed. */
    private var sessionBack: Screen = Screen.Home

    /** Leaves a session's screen for the one it was opened from (#158). */
    fun leaveSession() = go(sessionBack)

    fun go(screen: Screen) {
        if (guardUnsaved && !(screen is Screen.SettingsPage && screen.key == "host-defaults")) {
            unsavedLeave.value = screen
            return
        }
        if (screen == Screen.Networks) {
            networksBack = if (_screen.value == Screen.Home) Screen.Home else Screen.Settings
        }
        sessionBack = sessionBackAfter(sessionBack, _screen.value, screen)
        _error.value = null
        _screen.value = screen
        if (screen == Screen.Hosts || screen == Screen.Home) reloadHosts()
        if (screen == Screen.Servers) reloadServers()
        if (screen == Screen.Credentials || screen is Screen.Credential) reloadCredentials()
        if (screen == Screen.Networks) reloadNetworks()
    }

    fun clearError() {
        _error.value = null
    }

    /** Runs `work` on a background thread; errors become the message shown. */
    private fun run(work: suspend () -> Unit) {
        viewModelScope.launch {
            _busy.value = true
            _error.value = null
            try {
                work()
            } catch (e: Exception) {
                _error.value = e.message ?: e.toString()
            } finally {
                _busy.value = false
            }
        }
    }

    fun createVault(password: String, confirm: String) {
        if (password != confirm) {
            _error.value = "The passwords don't match"
            return
        }
        run {
            val key = withContext(Dispatchers.Default) { core.createVault(password) }
            _screen.value = Screen.Recovery(key, password)
        }
    }

    /** `unlocked` runs only when the password was right. */
    fun unlock(password: String, unlocked: () -> Unit) = run {
        withContext(Dispatchers.Default) { core.unlock(password) }
        go(afterUnlock())
        unlocked()
        syncNow()
    }

    fun unlockWithRecovery(key: String) = run {
        withContext(Dispatchers.Default) { core.unlockWithRecovery(key) }
        go(afterUnlock())
        syncNow()
    }

    fun lock() {
        core.lock()
        handOver.ask(null, null)
        wentBack.ask(null, null)
        clearShared()
        hostList.clear()
        _servers.value = core.linkedServers()
        go(Screen.Unlock)
    }

    /** Locks after the app has been in the background too long. */
    fun autoLock() {
        if (core.isUnlocked()) {
            core.lock()
            handOver.ask(null, null)
            wentBack.ask(null, null)
            clearShared()
            hostList.clear()
            if (_screen.value !is Screen.Terminal) go(Screen.Unlock)
        }
    }

    fun reloadHosts() = run {
        withContext(Dispatchers.Default) {
            hostList.reload()
            _workspaces.value = core.workspaces()
            _servers.value = core.linkedServers()
        }
    }

    fun saveHost(input: HostInput, done: (String) -> Unit) = run {
        val id = withContext(Dispatchers.Default) { core.saveHost(input) }
        reloadHostsNow()
        done(id)
        syncNow()
    }

    fun deleteHost(id: String) = run {
        withContext(Dispatchers.Default) { core.deleteHost(id) }
        reloadHostsNow()
        syncNow()
    }

    // ----- linked servers -----

    fun reloadServers() {
        viewModelScope.launch(Dispatchers.Default) { _servers.value = core.linkedServers() }
    }

    /** Each signed-in server's status card, by server id (none for a server older than 0.4.9). */
    private val _serverCards = MutableStateFlow<Map<String, ServerStatusCard>>(emptyMap())
    val serverCards: StateFlow<Map<String, ServerStatusCard>> = _serverCards.asStateFlow()

    /** How the Dashboard draws its hosts: "blocks", "list" or "attention" (kept per phone). */
    private val _dashboardView = MutableStateFlow(uiPrefs.getString(KEY_DASHBOARD_VIEW, "blocks") ?: "blocks")
    val dashboardView: StateFlow<String> = _dashboardView.asStateFlow()

    fun setDashboardView(view: String) {
        uiPrefs.edit().putString(KEY_DASHBOARD_VIEW, view).apply()
        _dashboardView.value = view
        reloadDashboard()
    }

    private val _dashboard = MutableStateFlow<uniffi.opnterm_mobile.PhoneDashboard?>(null)
    val dashboard: StateFlow<uniffi.opnterm_mobile.PhoneDashboard?> = _dashboard.asStateFlow()

    /** Reads the Dashboard again from what the signed-in servers monitor. */
    fun reloadDashboard() {
        val view = _dashboardView.value
        viewModelScope.launch(Dispatchers.IO) {
            _dashboard.value = runCatching { core.dashboard(view) }.getOrNull()
        }
    }

    /** What Snippets opens filtered by, once (from Search). */
    private var snippetQuery: String? = null

    fun openSnippets(query: String) {
        snippetQuery = query
        go(Screen.Snippets)
    }

    fun takeSnippetQuery(): String = snippetQuery.also { snippetQuery = null } ?: ""

    fun reloadServerCards() {
        viewModelScope.launch(Dispatchers.IO) {
            _serverCards.value = _servers.value
                .filter { it.status == "signed_in" }
                .mapNotNull { s -> runCatching { core.serverStatus(s.id) }.getOrNull() }
                .associateBy { it.id }
        }
    }

    /** One sync of every linked server, in the background. */
    fun syncNow() {
        if (_syncing.value) return
        _syncing.value = true
        viewModelScope.launch {
            try {
                val changed = withContext(Dispatchers.IO) { core.syncServers() }
                // New server notifications (#111), except from servers that
                // push them through UnifiedPush; then an endpoint not sent yet.
                withContext(Dispatchers.IO) {
                    val app = getApplication<Application>()
                    core.takeNewNotices().forEach { io.github.stevy2191.opnterm.notify.Notifier.show(app, it.title, it.link) }
                    _unreadNotices.value = core.unreadNotices().toInt()
                    // Approvals (#110): to vote on (with Approve and Deny),
                    // and how this person's own requests ended.
                    core.takeNewApprovals().forEach { io.github.stevy2191.opnterm.notify.Notifier.showApproval(app, it) }
                    _approvalsWaiting.value = core.approvalsWaiting().toInt()
                    io.github.stevy2191.opnterm.notify.UnifiedPushSetup.flush(app, core)
                }
                withContext(Dispatchers.Default) {
                    _servers.value = core.linkedServers()
                    reloadHandOver()
                    reloadWentBack()
                    reloadShared()
                    if (core.isUnlocked()) followAccountLook()
                    if (changed && core.isUnlocked()) {
                        hostList.reload()
                        _workspaces.value = core.workspaces()
                        _snippets.value = core.snippets()
                    }
                }
            } catch (e: Exception) {
                _error.value = e.message ?: e.toString()
            } finally {
                _syncing.value = false
            }
        }
    }

    /**
     * Whether to hand a server account's workspaces to its server (#131).
     * Asked over the unlocked app, never over the unlock screen.
     */
    val handOver = HandOverPrompt { id, yes -> core.answerHandOver(id, yes) }

    private fun reloadHandOver() {
        val asked = if (!core.isUnlocked()) null else _servers.value.firstNotNullOfOrNull { s ->
            core.pendingHandOver(s.id)?.let { s.id to it }
        }
        handOver.ask(asked?.first, asked?.second)
    }

    /** Whether to take the data of a server that was put back to before an update. */
    val wentBack = WentBackPrompt { id, yes -> core.answerWentBack(id, yes) }

    private fun reloadWentBack() {
        val asked = if (!core.isUnlocked()) null else _servers.value.firstNotNullOfOrNull { s ->
            core.pendingWentBack(s.id)?.let { s.id to it }
        }
        wentBack.ask(asked?.first, asked?.second)
    }

    // ----- shared workspaces (#131) -----

    /** Invitations put off with Later, until the app starts again. */
    private val laterInvitations = mutableSetOf<String>()
    private val _invitation = MutableStateFlow<uniffi.opnterm_mobile.InvitationInfo?>(null)

    /** The invitation to ask about, or null. */
    val invitation: StateFlow<uniffi.opnterm_mobile.InvitationInfo?> = _invitation.asStateFlow()

    private val _told = MutableStateFlow<String?>(null)

    /** What the last syncs removed here, to say once. */
    val told: StateFlow<String?> = _told.asStateFlow()

    fun clearTold() {
        _told.value = null
    }

    private fun clearShared() {
        _invitation.value = null
        _told.value = null
    }

    private fun reloadShared() {
        if (!core.isUnlocked()) return clearShared()
        val gone = core.takeTold()
        if (gone.isNotEmpty()) _told.value = (listOfNotNull(_told.value) + gone).joinToString("\n\n")
        _invitation.value = core.invitations().firstOrNull { it.id !in laterInvitations }
    }

    fun laterInvitation(i: uniffi.opnterm_mobile.InvitationInfo) {
        laterInvitations += i.id
        viewModelScope.launch(Dispatchers.Default) { reloadShared() }
    }

    /** "Answer\u2026" on Servers, after Later. */
    fun askInvitationAgain(i: uniffi.opnterm_mobile.InvitationInfo) {
        laterInvitations -= i.id
        _invitation.value = i
    }

    fun answerInvitation(i: uniffi.opnterm_mobile.InvitationInfo, accept: Boolean) = run {
        // Asked again from Servers when it fails.
        laterInvitations += i.id
        _invitation.value = null
        withContext(Dispatchers.IO) {
            core.answerInvitation(i.serverId, i.id, accept)
            reloadShared()
        }
        syncNow()
    }

    fun loadMembers(workspaceId: String, done: (uniffi.opnterm_mobile.MembersInfo) -> Unit) = run {
        done(withContext(Dispatchers.IO) { core.members(workspaceId) })
    }

    /** `done(null)`: nothing to ask. */
    fun membersQuestion(
        workspaceId: String,
        act: uniffi.opnterm_mobile.MembersAct,
        member: String,
        done: (uniffi.opnterm_mobile.MembersQuestion?) -> Unit,
    ) = run {
        done(withContext(Dispatchers.Default) { core.membersQuestion(workspaceId, act, member) })
    }

    fun membersAct(
        workspaceId: String,
        act: uniffi.opnterm_mobile.MembersAct,
        member: String,
        done: (uniffi.opnterm_mobile.MembersDone) -> Unit,
    ) = run {
        done(withContext(Dispatchers.IO) { core.membersAct(workspaceId, act, member) })
        syncNow()
    }

    // One host shared with someone (#131).

    fun hostShares(hostId: String, done: (uniffi.opnterm_mobile.HostSharesInfo) -> Unit) = run {
        done(withContext(Dispatchers.IO) { core.hostShares(hostId) })
    }

    fun shareHost(hostId: String, name: String, done: (uniffi.opnterm_mobile.HostSharesInfo) -> Unit) = run {
        done(withContext(Dispatchers.IO) { core.shareHost(hostId, name) })
    }

    fun endHostShare(hostId: String, shareId: String, done: (uniffi.opnterm_mobile.HostSharesInfo) -> Unit) = run {
        done(withContext(Dispatchers.IO) { core.endHostShare(hostId, shareId) })
    }

    /** Removes a host someone else shared from "Shared with me". */
    fun leaveHost(hostId: String) = run {
        withContext(Dispatchers.IO) { core.leaveHost(hostId) }
        syncNow()
    }

    fun answerWentBack(yes: Boolean) = run {
        withContext(Dispatchers.Default) {
            wentBack.answer(yes)
            _servers.value = core.linkedServers()
            reloadWentBack()
        }
        if (yes) syncNow()
    }

    /** "Choose…" after a "Not now". */
    fun askWentBackAgain(id: String) = run {
        withContext(Dispatchers.Default) {
            core.askWentBackAgain(id)
            _servers.value = core.linkedServers()
            reloadWentBack()
        }
    }

    fun answerHandOver(yes: Boolean) = run {
        withContext(Dispatchers.Default) {
            handOver.answerHandOver(yes)
            _servers.value = core.linkedServers()
            // Another server may be waiting for its answer.
            reloadHandOver()
        }
        if (yes) syncNow()
    }

    /** "Switch over…" after a "Not now". */
    fun askHandOverAgain(id: String) = run {
        withContext(Dispatchers.Default) { core.askHandOverAgain(id) }
        syncNow()
    }

    fun linkCheck(url: String, plainHttpOk: Boolean, done: (LinkCheck) -> Unit) = run {
        done(withContext(Dispatchers.IO) { core.linkCheck(url, plainHttpOk) })
    }

    /** `done(true)`: linked; `done(false)`: a two-factor code is next. */
    fun linkSignIn(login: String, password: String, done: (Boolean) -> Unit) = run {
        val step = withContext(Dispatchers.IO) { core.linkSignIn(login, password, deviceName()) }
        linked(step, done)
    }

    /**
     * Signs in to the checked server with a passkey (Android 14+) in place
     * of the two-factor code; `password` still opens the account's vault.
     * `activity`: Credential Manager shows its sheet over it.
     */
    fun linkPasskey(activity: android.app.Activity, password: String, done: (Boolean) -> Unit) = run {
        val request = withContext(Dispatchers.IO) { core.linkPasskeyStart() }
        val manager = androidx.credentials.CredentialManager.create(activity)
        val answer = try {
            manager.getCredential(
                activity,
                androidx.credentials.GetCredentialRequest(
                    listOf(androidx.credentials.GetPublicKeyCredentialOption(request)),
                ),
            ).credential
        } catch (e: androidx.credentials.exceptions.GetCredentialCancellationException) {
            return@run
        } catch (e: androidx.credentials.exceptions.NoCredentialException) {
            throw IllegalStateException(
                "No passkey for this server on the phone. Add one in a passkey manager, or sign in with the code.",
            )
        }
        val json = (answer as? androidx.credentials.PublicKeyCredential)?.authenticationResponseJson
            ?: throw IllegalStateException("That isn't a passkey.")
        val step = withContext(Dispatchers.IO) { core.linkPasskey(json, password, deviceName()) }
        linked(step, done)
    }

    fun linkCode(code: String, done: (Boolean) -> Unit) = run {
        val step = withContext(Dispatchers.IO) { core.linkCode(code) }
        linked(step, done)
    }

    private fun linked(step: LinkStep, done: (Boolean) -> Unit) {
        val ok = step is LinkStep.Done
        if (step is LinkStep.Done) {
            // Its hosts are what the person linked it for: show them.
            setWorkspacePick(step.workspaceId)
            reloadHosts()
            syncNow()
        }
        done(ok)
    }

    fun linkCancel() = core.linkCancel()

    fun unlockServer(id: String, password: String, done: () -> Unit) = run {
        withContext(Dispatchers.Default) { core.unlockServer(id, password) }
        done()
        reloadHosts()
        syncNow()
    }

    fun signOutServer(id: String) = run {
        withContext(Dispatchers.IO) { core.signOutServer(id) }
        _servers.value = core.linkedServers()
    }

    fun removeServer(id: String) = run {
        withContext(Dispatchers.IO) { core.removeServer(id) }
        withContext(Dispatchers.Default) {
            _servers.value = core.linkedServers()
            hostList.reload()
            _workspaces.value = core.workspaces()
        }
    }

    private fun deviceName(): String =
        listOf(android.os.Build.MANUFACTURER, android.os.Build.MODEL)
            .filter { it.isNotBlank() }
            .distinct()
            .joinToString(" ")
            .replaceFirstChar { it.uppercase() }

    fun reloadSnippets() = run {
        _snippets.value = withContext(Dispatchers.Default) { core.snippets() }
    }

    fun saveSnippet(input: SnippetInput, done: () -> Unit) = run {
        withContext(Dispatchers.Default) { core.saveSnippet(input) }
        _snippets.value = withContext(Dispatchers.Default) { core.snippets() }
        done()
    }

    fun deleteSnippet(id: String) = run {
        withContext(Dispatchers.Default) { core.deleteSnippet(id) }
        _snippets.value = withContext(Dispatchers.Default) { core.snippets() }
    }

    /** Reads the networks and their status again (the screen does it each second). */
    fun reloadNetworks() {
        viewModelScope.launch {
            try {
                withContext(Dispatchers.Default) {
                    _networks.value = core.networks()
                    _workspaceNetwork.value = core.workspaceNetwork()
                    _networksLine.value = core.networksLine()
                }
            } catch (_: Exception) {
                // Locked meanwhile: the screen is left at once.
            }
        }
    }

    /** The status line only, for the host list. */
    fun reloadNetworksLine() {
        viewModelScope.launch {
            _networksLine.value = withContext(Dispatchers.Default) { core.networksLine() }
        }
    }

    private suspend fun networksNow() = withContext(Dispatchers.Default) {
        _networks.value = core.networks()
        _workspaceNetwork.value = core.workspaceNetwork()
    }

    /** Adds a network from a `.conf`'s text (a file or a QR code). */
    fun importNetwork(name: String, text: String, done: (AddedNetwork) -> Unit) = run {
        val added = withContext(Dispatchers.Default) { core.importNetwork(name, text) }
        networksNow()
        done(added)
    }

    fun createNetwork(name: String, form: NetworkFormInput, done: (AddedNetwork) -> Unit) = run {
        val added = withContext(Dispatchers.Default) { core.createNetwork(name, form) }
        networksNow()
        done(added)
    }

    fun setNetworkUse(id: String, useWhen: String) = run {
        withContext(Dispatchers.Default) { core.setNetworkUse(id, useWhen) }
        networksNow()
    }

    fun deleteNetwork(id: String) = run {
        withContext(Dispatchers.Default) { core.deleteNetwork(id) }
        networksNow()
    }

    fun stopNetwork(id: String) = run {
        withContext(Dispatchers.Default) { core.stopNetwork(id) }
        networksNow()
    }

    fun setWorkspaceNetwork(choice: NetworkChoice) = run {
        withContext(Dispatchers.Default) { core.setWorkspaceNetwork(choice) }
        networksNow()
    }

    fun saveDevice(id: String, address: String, done: () -> Unit) = run {
        withContext(Dispatchers.Default) { core.saveDevice(id, address) }
        networksNow()
        done()
    }

    /** Tests a network (and a connection to `hostId` through it). */
    fun testNetwork(id: String, hostId: String?, done: (List<TestStepInfo>) -> Unit) {
        viewModelScope.launch {
            val steps = try {
                withContext(Dispatchers.IO) { core.testNetwork(id, hostId) }
            } catch (e: Exception) {
                listOf(TestStepInfo("Test", false, e.message ?: e.toString()))
            }
            done(steps)
            reloadNetworks()
        }
    }

    /**
     * Types `snippet` into each connected session in `targets`, once
     * approved when a rule holds it (#110); a problem shows as the error.
     */
    fun sendSnippet(snippet: SnippetInfo, values: Map<String, String>, targets: List<io.github.stevy2191.opnterm.session.OpenSession>) {
        val items = targets.filter { it.session != null }.map { snippetItem(snippet, it.host.id) }
        guard(items, "Run snippet ${snippet.name}") {
            if (targets.none { it.session != null }) return@guard null
            val problem = typeSnippet(snippet, values, targets)
            problem?.let { _error.value = it }
            problem == null
        }
    }

    private fun snippetItem(snippet: SnippetInfo, hostId: String) =
        ApprovalItem(hostId, ApprovalAction.Snippet, "Run snippet ${snippet.name}", "", snippet.body)

    /**
     * Types `snippet` into each connected session in `targets`. Returns an
     * error message (a missing value), or null when it was sent.
     */
    private fun typeSnippet(snippet: SnippetInfo, values: Map<String, String>, targets: List<io.github.stevy2191.opnterm.session.OpenSession>): String? {
        val sent = mutableListOf<String>()
        var problem: String? = null
        for (t in targets) {
            val s = t.session ?: continue
            try {
                s.sendSnippet(snippet.body, values)
                sent.add(t.host.id)
            } catch (e: Exception) {
                problem = e.message ?: e.toString()
                break
            }
        }
        // Kept in the run history (#108).
        if (sent.isNotEmpty()) {
            viewModelScope.launch(Dispatchers.IO) {
                runCatching { core.snippetSent(snippet.id, sent) }
            }
        }
        return problem
    }

    /**
     * Run again on a snippet (#108): types `snippet` into a terminal of each
     * of `hostIds`, a connected one when open, else a new one once it
     * connects (the first new one is shown, for its questions). Kept in the
     * run history like any sent snippet.
     */
    fun sendSnippetAgain(snippet: SnippetInfo, values: Map<String, String>, hostIds: List<String>) {
        guard(hostIds.map { snippetItem(snippet, it) }, "Run snippet ${snippet.name}") {
            sendSnippetAgainNow(snippet, values, hostIds)
        }
    }

    /** Whether it was typed (false: a problem); null when no terminal connected. */
    private suspend fun sendSnippetAgainNow(snippet: SnippetInfo, values: Map<String, String>, hostIds: List<String>): Boolean? {
        val opened = mutableListOf<OpenSession>()
        val ready = mutableListOf<OpenSession>()
        for (id in hostIds) {
            val host = hosts.value.find { it.id == id } ?: continue
            val open = sessions.sessions.value.firstOrNull {
                it.host.id == id && it.status.value == io.github.stevy2191.opnterm.session.SessionStatus.Connected
            }
            if (open != null) {
                ready.add(open)
                continue
            }
            try {
                opened.add(sessions.open(host))
                noteConnected(host.id)
            } catch (e: Exception) {
                _error.value = e.message ?: e.toString()
            }
        }
        opened.firstOrNull()?.let { go(Screen.Terminal(it.id)) }
        for (s in opened) {
            val st = kotlinx.coroutines.withTimeoutOrNull(120_000) {
                s.status.first { it !is io.github.stevy2191.opnterm.session.SessionStatus.Connecting }
            }
            if (st == io.github.stevy2191.opnterm.session.SessionStatus.Connected) ready.add(s)
        }
        if (ready.isEmpty()) return null
        val problem = typeSnippet(snippet, values, ready)
        problem?.let { _error.value = it }
        return problem == null
    }

    /** Opens a terminal; with "Start in tmux" on, the running sessions first. */
    fun connect(host: HostInfo) {
        if (host.tmux) {
            go(Screen.Tmux(host.id, pick = true))
            return
        }
        guard(listOf(terminalItem(host)), "Open a terminal on ${host.name}") { connectNow(host) }
    }

    private fun terminalItem(host: HostInfo) =
        ApprovalItem(host.id, ApprovalAction.Terminal, "Open a terminal", "", null)

    /** Whether the terminal opened (or the attach offer showed). */
    private suspend fun connectNow(host: HostInfo): Boolean {
        // A terminal of it on the server that nobody is attached to:
        // offer that one first (#116).
        val detached = withContext(Dispatchers.IO) {
            runCatching { core.detachedOnServer(host.id) }.getOrNull()
        }
        return if (detached != null) {
            _reattach.value = Reattach(host, detached)
            true
        } else {
            openTerminal(host)
        }
    }

    /** An offer to attach to a session on the server instead of starting one. */
    data class Reattach(val host: HostInfo, val session: uniffi.opnterm_mobile.DetachedSession)

    private val _reattach = MutableStateFlow<Reattach?>(null)
    val reattach: StateFlow<Reattach?> = _reattach.asStateFlow()

    /** The answer to [reattach]: attach to it, or start a new one. */
    fun answerReattach(attach: Boolean) {
        val r = _reattach.value ?: return
        _reattach.value = null
        if (attach) runCatching { core.attachNext(r.host.id, r.session.id) }
        openTerminal(r.host)
    }

    /**
     * Connects `open`'s host again in a new terminal; `direct`: from the
     * phone, not the server ("Connect from this device" at the limit, #116).
     */
    fun reopen(open: io.github.stevy2191.opnterm.session.OpenSession, direct: Boolean = false) {
        sessions.close(open.id)
        if (direct) core.connectDirectlyNext(open.host.id)
        openTerminal(open.host)
    }

    /**
     * Sessions on the server being ended (#117): their rows go at once, and
     * the server is asked after [END_DELAY_MS], so Undo can keep them.
     * Ended ones stay listed here: the server ends a session a moment after
     * it answers.
     */
    private val _ending = MutableStateFlow<Set<String>>(emptySet())
    val ending: StateFlow<Set<String>> = _ending.asStateFlow()
    private val endJobs = mutableMapOf<String, kotlinx.coroutines.Job>()

    /** Bumped when something on the server changed here: lists fetch again. */
    private val _serverChanged = MutableStateFlow(0)
    val serverChanged: StateFlow<Int> = _serverChanged.asStateFlow()

    fun serverChanged() {
        _serverChanged.value += 1
    }

    /** Ends sessions `ids` of account `accountId` in a few seconds, unless undone. */
    fun endOnServerLater(accountId: String, ids: List<String>) {
        _ending.value = _ending.value + ids
        val job = viewModelScope.launch {
            kotlinx.coroutines.delay(END_DELAY_MS)
            ids.forEach { endJobs.remove(it) }
            val r = withContext(Dispatchers.IO) { runCatching { core.endOnServer(accountId, ids) } }
            r.onFailure {
                // Back in the list, with why.
                _ending.value = _ending.value - ids.toSet()
                toast(it.message ?: it.toString())
            }
            serverChanged()
        }
        ids.forEach { endJobs[it] = job }
    }

    /** Undo in the note: keeps sessions `ids` running. */
    fun undoEnd(ids: List<String>) {
        ids.mapNotNull { endJobs.remove(it) }.distinct().forEach { it.cancel() }
        _ending.value = _ending.value - ids.toSet()
    }

    /** Opens host `hostId` attached to its session `sessionId` on the server. */
    fun attachOnServer(hostId: String, sessionId: String) {
        val host = hosts.value.firstOrNull { it.id == hostId }
        if (host == null) {
            showError("That host isn\u2019t in an unlocked workspace here.")
            return
        }
        runCatching { core.attachNext(hostId, sessionId) }
        openTerminal(host)
    }

    private fun openTerminal(host: HostInfo): Boolean = try {
        val s = sessions.open(host)
        noteConnected(host.id)
        go(Screen.Terminal(s.id))
        true
    } catch (e: Exception) {
        _error.value = e.message ?: e.toString()
        false
    }

    /**
     * A quick action on a host's card: typed into its open terminal, else
     * into a new one once it connects.
     */
    fun runQuickAction(hostId: String, command: String) {
        val host = hosts.value.firstOrNull { it.id == hostId } ?: return
        val open = sessions.sessions.value.firstOrNull {
            it.host.id == hostId && it.status.value == io.github.stevy2191.opnterm.session.SessionStatus.Connected
        }
        if (open != null) {
            go(Screen.Terminal(open.id))
            open.session?.runQuickAction(command)
            return
        }
        guard(listOf(terminalItem(host)), "Open a terminal on ${host.name}") {
            val ok = openTerminal(host)
            if (ok) {
                val s = sessions.sessions.value.lastOrNull { it.host.id == hostId }
                if (s != null) {
                    viewModelScope.launch {
                        val st = s.status.first { it !is io.github.stevy2191.opnterm.session.SessionStatus.Connecting }
                        if (st == io.github.stevy2191.opnterm.session.SessionStatus.Connected) s.session?.runQuickAction(command)
                    }
                }
            }
            ok
        }
    }

    /** A terminal in tmux session `session`, or a new one apart from `existing`. */
    fun connectTmux(host: HostInfo, session: String?, existing: List<String>) {
        guard(listOf(terminalItem(host)), "Open a terminal on ${host.name}") { connectTmuxNow(host, session, existing) }
    }

    private fun connectTmuxNow(host: HostInfo, session: String?, existing: List<String>): Boolean = try {
        val s = sessions.openTmux(host, session, existing)
        go(Screen.Terminal(s.id))
        true
    } catch (e: Exception) {
        _error.value = e.message ?: e.toString()
        false
    }

    /** A terminal running a shell in `container` (the Docker tool, #106). */
    fun connectContainerShell(host: HostInfo, container: String, sudo: Boolean) {
        val item = ApprovalItem(host.id, ApprovalAction.Terminal, "Open a shell in $container", "", null)
        guard(listOf(item), "Open a shell in $container on ${host.name}") { connectContainerShellNow(host, container, sudo) }
    }

    private fun connectContainerShellNow(host: HostInfo, container: String, sudo: Boolean): Boolean = try {
        val s = sessions.openContainerShell(host, container, sudo)
        go(Screen.Terminal(s.id))
        true
    } catch (e: Exception) {
        _error.value = e.message ?: e.toString()
        false
    }

    // Approvals (#110).

    /** An action a rule holds, waiting for its approvals (one at a time). */
    data class HeldAction(val title: String, val ids: List<String>)

    private val _held = MutableStateFlow<HeldAction?>(null)
    val held: StateFlow<HeldAction?> = _held.asStateFlow()
    private var heldJob: kotlinx.coroutines.Job? = null

    /** Requests waiting for this person's vote, for Tools and Home. */
    private val _approvalsWaiting = MutableStateFlow(0)
    val approvalsWaiting: StateFlow<Int> = _approvalsWaiting.asStateFlow()

    fun reloadApprovalsWaiting() {
        viewModelScope.launch(Dispatchers.IO) { _approvalsWaiting.value = core.approvalsWaiting().toInt() }
    }

    /**
     * The approvals gate: runs `action` (on the main thread) now when no
     * rule holds `items`; else asks for approval, shows "Waiting for
     * approval: <title>" with Cancel, and runs it once when every request
     * is approved. Denied or expired says why and runs nothing. Without the
     * rules (read failed), the last known ones hold it.
     *
     * `action` returns whether it ran and worked: true or false, reported
     * to the server as done; null when it could not run at all (its screen
     * was closed), and the requests are cancelled instead.
     */
    fun guard(items: List<ApprovalItem>, title: String, action: suspend () -> Boolean?) {
        if (items.isEmpty()) {
            viewModelScope.launch { runUnheld(action) }
            return
        }
        viewModelScope.launch {
            val r = withContext(Dispatchers.IO) { runCatching { core.askApprovals(items) } }
            val ids = r.getOrElse {
                _error.value = it.message ?: it.toString()
                toast(it.message ?: it.toString())
                return@launch
            }
            if (ids.isEmpty()) {
                runUnheld(action)
                return@launch
            }
            // A new held action replaces one still waiting.
            _held.value?.let { old ->
                heldJob?.cancel()
                withContext(Dispatchers.IO) { runCatching { core.cancelApprovals(old.ids) } }
            }
            _held.value = HeldAction(title, ids)
            heldJob = viewModelScope.launch { waitForApproval(ids, title, action) }
        }
    }

    /** An action no rule holds: run now, its problems shown as the error. */
    private suspend fun runUnheld(action: suspend () -> Boolean?) {
        try {
            action()
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
        } catch (e: Exception) {
            _error.value = e.message ?: e.toString()
        }
    }

    private suspend fun waitForApproval(ids: List<String>, title: String, action: suspend () -> Boolean?) {
        while (true) {
            kotlinx.coroutines.delay(HELD_POLL_MS)
            if (!core.isUnlocked()) continue
            val v = withContext(Dispatchers.IO) {
                runCatching { core.refreshApprovals() }
                core.approvalVerdict(ids)
            }
            when (v) {
                is ApprovalVerdict.Run -> {
                    _held.value = null
                    var why = "the screen was closed"
                    val ok = try {
                        action()
                    } catch (e: kotlinx.coroutines.CancellationException) {
                        throw e
                    } catch (e: NotRun) {
                        why = e.why
                        null
                    } catch (e: Exception) {
                        _error.value = e.message ?: e.toString()
                        false
                    }
                    if (ok == null) {
                        // It never ran: withdrawn, not reported done.
                        withContext(Dispatchers.IO) { runCatching { core.cancelApprovals(ids) } }
                        toast("Not run: $title, $why")
                    } else {
                        if (ok) toast("Approved: $title")
                        withContext(Dispatchers.IO) { runCatching { core.approvalDone(ids, ok) } }
                    }
                    return
                }
                is ApprovalVerdict.Stop -> {
                    _held.value = null
                    toast("Not run: $title, ${v.why}")
                    return
                }
                else -> {}
            }
        }
    }

    /** Thrown by a held action that could not start: its requests are withdrawn with `why`. */
    class NotRun(val why: String) : Exception(why)

    /** Cancel on the waiting banner: the requests are withdrawn. */
    fun cancelHeld() {
        val h = _held.value ?: return
        heldJob?.cancel()
        heldJob = null
        _held.value = null
        viewModelScope.launch(Dispatchers.IO) { runCatching { core.cancelApprovals(h.ids) } }
    }

    /** Approve or Deny on a notification: cast once the vault is unlocked. */
    data class NotificationVote(val accountId: String, val requestId: String, val yes: Boolean)

    private var pendingVote: NotificationVote? = null

    /**
     * Approve or Deny tapped on a notification. Locked: it waits for the
     * unlock (no vote from a locked phone); then Approvals opens.
     */
    fun voteFromNotification(accountId: String, requestId: String, yes: Boolean) {
        val v = NotificationVote(accountId, requestId, yes)
        if (!core.isUnlocked()) {
            pendingVote = v
            return
        }
        castVote(v)
        go(Screen.Approvals)
    }

    private fun castVote(v: NotificationVote) {
        viewModelScope.launch {
            val r = withContext(Dispatchers.IO) {
                runCatching { core.voteApproval(v.accountId, v.requestId, v.yes, null) }
            }
            toast(r.fold({ if (v.yes) "Approved" else "Denied" }, { it.message ?: it.toString() }))
            reloadApprovalsWaiting()
            _approvalsChanged.value += 1
        }
    }

    /** Bumped when a vote went in: the Approvals screen reads its lists again. */
    private val _approvalsChanged = MutableStateFlow(0)
    val approvalsChanged: StateFlow<Int> = _approvalsChanged.asStateFlow()

    /** The daily check (or a forced one from the menu). */
    fun checkForUpdates(force: Boolean) {
        viewModelScope.launch { updater.check(force) }
    }

    fun installUpdate(update: uniffi.opnterm_mobile.AndroidUpdate) {
        viewModelScope.launch { updater.install(update) }
    }

    fun showError(message: String) {
        _error.value = message
    }

    companion object {
        /** How long End waits for Undo (#117). */
        const val END_DELAY_MS = 5_000L
        /** How often a held action asks how its approvals stand (#110). */
        const val HELD_POLL_MS = 5_000L
        private const val KEY_AUTO_LOCK = "auto_lock_minutes"
        private const val KEY_PASTE_IMAGES = "paste_images"
        private const val KEY_HOST_STATS = "host_stats"
        private const val KEY_KEY_ROWS = "key_rows"
        private const val KEY_LOOK_THEME = "look_theme"
        private const val KEY_LOOK_LIGHT = "look_light"
        private const val KEY_LOOK_DARK = "look_dark"
        private const val KEY_LOOK_ACCENT = "look_accent"
        private const val KEY_LOOK_TERMINAL = "look_terminal"
        private const val KEY_OWN_LOOK = "own_look"
        private const val KEY_PINNED = "pinned_hosts"
        private const val KEY_ROW_PARTS = "host_row_parts"
        private const val KEY_HOST_SORT = "host_sort"
        private const val KEY_SHOW_HIDDEN = "files_show_hidden"
        private const val KEY_SNIPPET_SORT = "snippet_sort"
        private const val KEY_LAST_CONNECTED = "host_last_connected"

        /** What a host row can show (Customize list), with its name. */
        val ROW_PARTS = listOf(
            "address" to "Address",
            "username" to "Username",
            "port" to "Port",
            "tags" to "Tags",
            "pills" to "Feature pills",
            "status" to "Status dot",
        )
        private const val KEY_SCOPE = "scope"
        private const val KEY_DASHBOARD_VIEW = "dashboard_view"
        private const val KEY_WORKSPACE = "workspace_pick"
        const val SCOPE_ALL = "all"
        const val SCOPE_LOCAL = "local"

        /** A server as the switcher names it: its host name. */
        fun serverLabel(s: ServerInfo): String = Uri.parse(s.url).host ?: s.url

        /** A workspace's section title: with its server's name once there are several. */
        fun workspaceLabel(name: String, workspaceId: String, servers: List<ServerInfo>): String {
            if (servers.size < 2) return name
            val s = servers.firstOrNull { sv -> sv.workspaces.any { it.id == workspaceId } } ?: return name
            return "$name · ${serverLabel(s)}"
        }
        private const val MAX_IMAGE_BYTES = 50 * 1024 * 1024
        private const val SYNC_EVERY_MS = 60_000L
        const val DEFAULT_AUTO_LOCK = 5

        /** The choices offered, in minutes; 0 = never. */
        val AUTO_LOCK_CHOICES = listOf(1, 5, 15, 60, 0)

        fun autoLockLabel(minutes: Int) = when (minutes) {
            0 -> "Never"
            1 -> "After 1 minute"
            60 -> "After 1 hour"
            else -> "After $minutes minutes"
        }
    }
}
