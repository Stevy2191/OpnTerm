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
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.opnterm_mobile.HostInfo
import uniffi.opnterm_mobile.HostInput
import uniffi.opnterm_mobile.AddedNetwork
import uniffi.opnterm_mobile.NetworkChoice
import uniffi.opnterm_mobile.NetworkFormInput
import uniffi.opnterm_mobile.NetworkInfo
import uniffi.opnterm_mobile.TestStepInfo
import uniffi.opnterm_mobile.SnippetInfo
import uniffi.opnterm_mobile.SnippetInput

sealed interface Screen {
    data object Setup : Screen
    /** `recoveryKey`: shown once, right after the vault was created. */
    data class Recovery(val recoveryKey: String, val password: String) : Screen
    data object Unlock : Screen
    data object Hosts : Screen
    data object Snippets : Screen
    data object Networks : Screen
    data class Terminal(val sessionId: Long) : Screen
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

    private val _hosts = MutableStateFlow<List<HostInfo>>(emptyList())
    val hosts: StateFlow<List<HostInfo>> = _hosts.asStateFlow()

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

    private val _busy = MutableStateFlow(false)
    val busy: StateFlow<Boolean> = _busy.asStateFlow()

    private val _error = MutableStateFlow<String?>(null)
    val error: StateFlow<String?> = _error.asStateFlow()

    private fun startScreen(): Screen = when {
        core.needsSetup() -> Screen.Setup
        core.isUnlocked() -> Screen.Hosts
        else -> Screen.Unlock
    }

    fun go(screen: Screen) {
        _error.value = null
        _screen.value = screen
        if (screen == Screen.Hosts) reloadHosts()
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
        go(Screen.Hosts)
        unlocked()
    }

    fun unlockWithRecovery(key: String) = run {
        withContext(Dispatchers.Default) { core.unlockWithRecovery(key) }
        go(Screen.Hosts)
    }

    fun lock() {
        core.lock()
        _hosts.value = emptyList()
        go(Screen.Unlock)
    }

    /** Locks after the app has been in the background too long. */
    fun autoLock() {
        if (core.isUnlocked()) {
            core.lock()
            _hosts.value = emptyList()
            if (_screen.value !is Screen.Terminal) go(Screen.Unlock)
        }
    }

    fun reloadHosts() = run {
        _hosts.value = withContext(Dispatchers.Default) { core.hosts() }
    }

    fun saveHost(input: HostInput, done: () -> Unit) = run {
        withContext(Dispatchers.Default) { core.saveHost(input) }
        _hosts.value = withContext(Dispatchers.Default) { core.hosts() }
        done()
    }

    fun deleteHost(id: String) = run {
        withContext(Dispatchers.Default) { core.deleteHost(id) }
        _hosts.value = withContext(Dispatchers.Default) { core.hosts() }
    }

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
     * Types `snippet` into each connected session in `targets`. Returns an
     * error message (a missing value), or null when it was sent.
     */
    fun sendSnippet(snippet: SnippetInfo, values: Map<String, String>, targets: List<io.github.stevy2191.opnterm.session.OpenSession>): String? {
        for (t in targets) {
            val s = t.session ?: continue
            try {
                s.sendSnippet(snippet.body, values)
            } catch (e: Exception) {
                return e.message ?: e.toString()
            }
        }
        return null
    }

    fun connect(host: HostInfo) {
        try {
            val s = sessions.open(host)
            go(Screen.Terminal(s.id))
        } catch (e: Exception) {
            _error.value = e.message ?: e.toString()
        }
    }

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
        private const val KEY_AUTO_LOCK = "auto_lock_minutes"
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
