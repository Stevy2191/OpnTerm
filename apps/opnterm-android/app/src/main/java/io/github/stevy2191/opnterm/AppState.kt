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

sealed interface Screen {
    data object Setup : Screen
    /** `recoveryKey`: shown once, right after the vault was created. */
    data class Recovery(val recoveryKey: String, val password: String) : Screen
    data object Unlock : Screen
    data object Hosts : Screen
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
}
