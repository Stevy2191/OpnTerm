// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.session

import android.content.Context
import android.os.Handler
import android.os.Looper
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import uniffi.opnterm_mobile.Core
import uniffi.opnterm_mobile.HostInfo
import uniffi.opnterm_mobile.Prompt
import uniffi.opnterm_mobile.ServerCloseAction
import uniffi.opnterm_mobile.Session
import uniffi.opnterm_mobile.SessionListener
import uniffi.opnterm_mobile.serverCloseAction
import java.util.concurrent.atomic.AtomicLong

sealed interface SessionStatus {
    data object Connecting : SessionStatus
    data object Connected : SessionStatus
    data class Closed(val reason: String) : SessionStatus
}

/**
 * One terminal session. Rust calls the listener methods on its own threads;
 * everything is moved to the main thread here.
 */
class OpenSession(val id: Long, val host: HostInfo, private val onEnded: (OpenSession) -> Unit) :
    SessionListener {
    private val main = Handler(Looper.getMainLooper())

    @Volatile
    var session: Session? = null
        internal set

    private val _status = MutableStateFlow<SessionStatus>(SessionStatus.Connecting)
    val status: StateFlow<SessionStatus> = _status.asStateFlow()

    /** Questions waiting for the user, oldest first. */
    private val _prompts = MutableStateFlow<List<Prompt>>(emptyList())
    val prompts: StateFlow<List<Prompt>> = _prompts.asStateFlow()

    /** Bumped when the screen changed; the terminal view redraws. */
    private val _screenRevision = MutableStateFlow(0L)
    val screenRevision: StateFlow<Long> = _screenRevision.asStateFlow()

    override fun onScreenChanged() {
        main.post { _screenRevision.update { it + 1 } }
    }

    override fun onPrompt(prompt: Prompt) {
        main.post { _prompts.update { it + prompt } }
    }

    override fun onConnected() {
        main.post { _status.value = SessionStatus.Connected }
    }

    override fun onClosed(reason: String) {
        main.post {
            _status.value = SessionStatus.Closed(reason)
            _prompts.value = emptyList()
            onEnded(this)
        }
    }

    /** Removes a prompt once it has been answered. */
    fun answered(prompt: Prompt) {
        _prompts.update { list -> list.filterNot { it === prompt } }
    }

    val isOpen: Boolean get() = _status.value !is SessionStatus.Closed
}

/**
 * A closed tab's session on the server waiting for the user (#116): the
 * question when the setting is Ask each time, or the note that a session
 * running tmux kept running.
 */
sealed interface ServerCloseNote {
    val session: Session
    val host: String

    data class Ask(override val session: Session, override val host: String) : ServerCloseNote
    data class KeptTmux(override val session: Session, override val host: String) : ServerCloseNote
}

/** The open sessions, and the foreground service that keeps them alive. */
class SessionManager(private val context: Context, private val core: Core) {
    private val prefs = context.getSharedPreferences("ui", Context.MODE_PRIVATE)

    /** Settings > Terminal > "When I close a server tab" (a key: end, keep, ask). */
    val closeServerTab: String get() = prefs.getString(KEY_CLOSE_SERVER_TAB, "end") ?: "end"

    fun setCloseServerTab(key: String) {
        prefs.edit().putString(KEY_CLOSE_SERVER_TAB, key).apply()
        _closeSetting.value = key
    }

    private val _closeSetting = MutableStateFlow(closeServerTab)
    val closeSetting: StateFlow<String> = _closeSetting.asStateFlow()

    private val _closeNote = MutableStateFlow<ServerCloseNote?>(null)
    val closeNote: StateFlow<ServerCloseNote?> = _closeNote.asStateFlow()

    private val nextId = AtomicLong(1)
    private val _sessions = MutableStateFlow<List<OpenSession>>(emptyList())
    val sessions: StateFlow<List<OpenSession>> = _sessions.asStateFlow()

    fun open(host: HostInfo, cols: Int = 80, rows: Int = 24): OpenSession {
        val open = OpenSession(nextId.getAndIncrement(), host) { updateService() }
        // The listener may hear from Rust before connect() returns; prompts
        // are queued until the session is set.
        open.session = core.connect(host.id, cols.toUShort(), rows.toUShort(), open)
        _sessions.update { it + open }
        updateService()
        return open
    }

    /**
     * A terminal in tmux session `session` (attached), or in a new session
     * named apart from `existing`, the ones already running.
     */
    fun openTmux(host: HostInfo, session: String?, existing: List<String>, cols: Int = 80, rows: Int = 24): OpenSession {
        val open = OpenSession(nextId.getAndIncrement(), host) { updateService() }
        open.session = core.connectTmux(host.id, session, existing, cols.toUShort(), rows.toUShort(), open)
        _sessions.update { it + open }
        updateService()
        return open
    }

    /** A terminal running a shell in `container` (the Docker tool, #106). */
    fun openContainerShell(host: HostInfo, container: String, sudo: Boolean, cols: Int = 80, rows: Int = 24): OpenSession {
        val open = OpenSession(nextId.getAndIncrement(), host) { updateService() }
        open.session = core.connectContainerShell(host.id, container, sudo, cols.toUShort(), rows.toUShort(), open)
        _sessions.update { it + open }
        updateService()
        return open
    }

    /**
     * A connection that lists the host's tmux sessions (no terminal, not
     * counted as an open session). Disconnect it when done.
     */
    fun tmuxList(host: HostInfo): OpenSession {
        val open = OpenSession(0, host) {}
        open.session = core.openTmux(host.id, open)
        return open
    }

    fun get(id: Long): OpenSession? = _sessions.value.find { it.id == id }

    /**
     * Disconnects (if still open) and forgets the session. The Rust object
     * is not destroyed here: a terminal view on screen may still hold it for
     * a last layout or draw (calls on a disconnected session do nothing).
     * UniFFI frees it once nothing refers to it.
     */
    fun close(id: Long) {
        val s = get(id) ?: return
        s.session?.disconnect()
        s.session = null
        _sessions.update { list -> list.filterNot { it.id == id } }
        updateService()
    }

    /**
     * The user closes session `id`. One that runs on the server ends there,
     * keeps running or asks, as set (#116); `end` chooses for this one
     * (the menu's Close and end session / Close, keep running).
     */
    fun closeByUser(id: Long, end: Boolean? = null) {
        val s = get(id) ?: return
        val rs = s.session
        if (rs == null || !rs.onServer()) {
            close(id)
            return
        }
        val action = when (end) {
            true -> ServerCloseAction.END
            false -> ServerCloseAction.KEEP
            null -> serverCloseAction(closeServerTab, rs.runsTmuxOnServer())
        }
        close(id)
        when (action) {
            ServerCloseAction.END -> rs.endOnServer()
            ServerCloseAction.KEEP -> {}
            ServerCloseAction.KEEP_TMUX -> _closeNote.value = ServerCloseNote.KeptTmux(rs, s.host.name)
            ServerCloseAction.ASK -> _closeNote.value = ServerCloseNote.Ask(rs, s.host.name)
        }
    }

    /** The answer to [closeNote]: end the session on the server or not; `remember` makes it the setting. */
    fun answerCloseNote(end: Boolean, remember: Boolean = false) {
        val note = _closeNote.value ?: return
        _closeNote.value = null
        if (end) note.session.endOnServer()
        if (remember) setCloseServerTab(if (end) "end" else "keep")
    }

    /**
     * Disconnect all (quitting): sessions on the server end as set, except
     * those running tmux; Ask each time keeps them, as nobody can be asked.
     */
    fun closeAll() {
        // Tunnels (#109) too: the notification's Disconnect all.
        core.stopAllTunnels()
        tunnels = 0
        _sessions.value.forEach { s ->
            val rs = s.session
            val end = rs != null && rs.onServer() &&
                serverCloseAction(closeServerTab, rs.runsTmuxOnServer()) == ServerCloseAction.END
            close(s.id)
            if (end) rs?.endOnServer()
        }
    }

    val openCount: Int get() = _sessions.value.count { it.isOpen }

    /** Tunnels running on this phone (#109): they keep the app running too. */
    private var tunnels = 0

    fun setTunnels(count: Int) {
        tunnels = count
        updateService()
    }

    private companion object {
        const val KEY_CLOSE_SERVER_TAB = "close_server_tab"
    }

    private fun updateService() {
        val count = openCount
        if (count + tunnels > 0) SessionService.start(context, count, tunnels) else SessionService.stop(context)
    }
}
