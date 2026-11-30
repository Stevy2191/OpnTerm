// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm

import android.app.Application
import io.github.stevy2191.opnterm.session.SessionManager
import uniffi.opnterm_mobile.Core

/** Holds the Rust core and the open sessions for the life of the process. */
class OpnTermApp : Application() {
    lateinit var core: Core
        private set
    lateinit var sessions: SessionManager
        private set

    override fun onCreate() {
        super.onCreate()
        core = Core.open(filesDir.absolutePath)
        sessions = SessionManager(this, core)
    }
}
