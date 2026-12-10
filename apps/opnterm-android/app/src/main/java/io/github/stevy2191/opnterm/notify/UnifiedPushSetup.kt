// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.notify

import android.app.Activity
import android.content.Context
import org.unifiedpush.android.connector.UnifiedPush
import uniffi.opnterm_mobile.Core

/**
 * Receive in OpnTerm (UnifiedPush, #111). The phone has one endpoint, from
 * the distributor (the ntfy app); it is registered with each server whose
 * switch is on ("wanted"). An endpoint that could not reach a server yet
 * (signed out, offline, locked) is sent again after the next sync.
 *
 * The blocking calls here go to the server: call them off the main thread.
 */
object UnifiedPushSetup {
    private const val PREFS = "unified_push"
    private const val KEY_ENDPOINT = "endpoint"
    private const val KEY_WANTED = "wanted"
    private const val KEY_PENDING = "pending"
    private const val KEY_ERROR = "error"

    private fun prefs(c: Context) = c.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    /** Accounts whose switch is on. */
    fun wanted(c: Context): Set<String> = prefs(c).getStringSet(KEY_WANTED, emptySet())!!.toSet()

    /** Why the endpoint did not reach a server last time, ready to show. */
    fun error(c: Context): String? = prefs(c).getString(KEY_ERROR, null)

    private fun setWanted(c: Context, ids: Set<String>) {
        prefs(c).edit().putStringSet(KEY_WANTED, ids).apply()
    }

    /**
     * Turns it on for `accountId`: registers with the ntfy app first if the
     * phone has no endpoint yet (the endpoint then arrives in
     * [OpnTermPushService]). `done(error)` runs on a background thread.
     */
    fun turnOn(activity: Activity, core: Core, accountId: String, done: (String?) -> Unit) {
        setWanted(activity, wanted(activity) + accountId)
        prefs(activity).edit().putBoolean(KEY_PENDING, true).apply()
        val endpoint = prefs(activity).getString(KEY_ENDPOINT, null)
        if (endpoint != null) {
            Thread { done(flush(activity, core)) }.start()
            return
        }
        UnifiedPush.tryUseCurrentOrDefaultDistributor(activity) { ok ->
            if (ok) {
                UnifiedPush.register(activity)
                done(null)
            } else {
                setWanted(activity, wanted(activity) - accountId)
                done("Install the ntfy app from F-Droid or Google Play, then try again.")
            }
        }
    }

    /** Turns it off for `accountId`; the last one off unregisters. Blocks. */
    fun turnOff(c: Context, core: Core, accountId: String): String? {
        val err = runCatching { core.setUnifiedPush(accountId, "") }.exceptionOrNull()
        val left = wanted(c) - accountId
        setWanted(c, left)
        if (left.isEmpty()) {
            runCatching { UnifiedPush.unregister(c) }
            prefs(c).edit().remove(KEY_ENDPOINT).remove(KEY_PENDING).remove(KEY_ERROR).apply()
        }
        return err?.let { it.message ?: it.toString() }
    }

    /** A new endpoint from the ntfy app: sent to every wanted server. Blocks. */
    fun newEndpoint(c: Context, core: Core, url: String) {
        prefs(c).edit().putString(KEY_ENDPOINT, url).putBoolean(KEY_PENDING, true).apply()
        flush(c, core)
    }

    /** The ntfy app dropped the registration: removed from every server. Blocks. */
    fun unregistered(c: Context, core: Core) {
        for (id in wanted(c)) runCatching { core.setUnifiedPush(id, "") }
        prefs(c).edit().clear().apply()
    }

    /** The registration failed in the ntfy app. */
    fun failed(c: Context) {
        prefs(c).edit().putString(KEY_ERROR, "The ntfy app could not register OpnTerm. Try again.").apply()
    }

    /**
     * Sends the endpoint to every wanted server if one has not had it yet
     * (after a sync, and when it changes). Blocks. Returns the first error.
     */
    fun flush(c: Context, core: Core): String? {
        val p = prefs(c)
        if (!p.getBoolean(KEY_PENDING, false)) return null
        val endpoint = p.getString(KEY_ENDPOINT, null) ?: return null
        var first: String? = null
        for (id in wanted(c)) {
            val e = runCatching { core.setUnifiedPush(id, endpoint) }.exceptionOrNull()
            if (e != null && first == null) first = e.message ?: e.toString()
        }
        p.edit().putBoolean(KEY_PENDING, first != null).putString(KEY_ERROR, first).apply()
        return first
    }
}
