// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm

import android.Manifest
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
                    if (backgroundSince != 0L && away > AUTO_LOCK_MS) state.autoLock()
                }
            },
        )
        setContent {
            OpnTermTheme {
                val screen by state.screen.collectAsStateWithLifecycle()
                AppRoot(state, screen, this)
            }
        }
    }

    /** The "sessions open" notification needs this on Android 13+. */
    private fun askForNotifications() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 1)
        }
    }

    private companion object {
        /** Lock the vault after 5 minutes in the background. */
        const val AUTO_LOCK_MS = 5 * 60 * 1000L
    }
}
