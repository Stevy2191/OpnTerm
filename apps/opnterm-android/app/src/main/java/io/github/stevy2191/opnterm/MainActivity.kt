// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm

import android.Manifest
import android.content.Intent
import android.net.Uri
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.os.SystemClock
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import androidx.compose.runtime.getValue
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.ProcessLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.stevy2191.opnterm.ui.AppRoot
import io.github.stevy2191.opnterm.ui.OpnTermTheme

class MainActivity : FragmentActivity() {
    private val state: AppState by viewModels()
    private var backgroundSince = 0L

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        askForNotifications()
        ProcessLifecycleOwner.get().lifecycle.addObserver(
            object : DefaultLifecycleObserver {
                override fun onStop(owner: LifecycleOwner) {
                    backgroundSince = SystemClock.elapsedRealtime()
                }

                override fun onStart(owner: LifecycleOwner) {
                    val away = SystemClock.elapsedRealtime() - backgroundSince
                    val minutes = state.autoLockMinutes.value
                    // 0: the user turned auto-lock off.
                    if (backgroundSince != 0L && minutes > 0 && away > minutes * 60_000L) state.autoLock()
                }
            },
        )
        if (savedInstanceState == null) receive(intent)
        setContent {
            val look by state.look.collectAsStateWithLifecycle()
            val servers by state.servers.collectAsStateWithLifecycle()
            val dark = androidx.compose.foundation.isSystemInDarkTheme()
            // Imported skins arrive with a sync: the servers list changes.
            val colors = androidx.compose.runtime.remember(look, dark, servers) {
                state.core.uiColors(look, dark)
            }
            OpnTermTheme(colors) {
                val screen by state.screen.collectAsStateWithLifecycle()
                AppRoot(state, screen, this)
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        receive(intent)
    }

    /** Images shared to OpnTerm: pasted into a host's terminal (#94). */
    private fun receive(intent: Intent?) {
        // opnterm://link?server=…: the server's Link a phone code; other
        // opnterm:// links come from server notifications (#111).
        if (intent?.action == Intent.ACTION_VIEW) {
            intent.dataString?.let { state.openLink(it) }
            return
        }
        val uris: List<Uri> = when (intent?.action) {
            Intent.ACTION_SEND -> listOfNotNull(
                if (Build.VERSION.SDK_INT >= 33) {
                    intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
                } else {
                    @Suppress("DEPRECATION") intent.getParcelableExtra(Intent.EXTRA_STREAM)
                },
            )
            Intent.ACTION_SEND_MULTIPLE ->
                if (Build.VERSION.SDK_INT >= 33) {
                    intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java)
                } else {
                    @Suppress("DEPRECATION") intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM)
                } ?: emptyList()
            else -> emptyList()
        }
        state.receiveShare(uris)
    }

    /** The "sessions open" notification needs this on Android 13+. */
    private fun askForNotifications() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 1)
        }
    }

}
