// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.session

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import io.github.stevy2191.opnterm.MainActivity
import io.github.stevy2191.opnterm.OpnTermApp
import io.github.stevy2191.opnterm.R

/**
 * Android stops the network of apps in the background. While sessions are
 * open this foreground service keeps the process (and its connections)
 * alive, with a notification that says so.
 */
class SessionService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_DISCONNECT_ALL) {
            (application as OpnTermApp).sessions.closeAll()
            stopSelf()
            return START_NOT_STICKY
        }
        val count = intent?.getIntExtra(EXTRA_COUNT, 1) ?: 1
        val tunnels = intent?.getIntExtra(EXTRA_TUNNELS, 0) ?: 0
        val notification = notification(count, tunnels)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            startForeground(NOTIFICATION_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE)
        } else {
            startForeground(NOTIFICATION_ID, notification)
        }
        return START_NOT_STICKY
    }

    private fun notification(count: Int, tunnels: Int): Notification {
        val nm = getSystemService(NotificationManager::class.java)
        if (nm.getNotificationChannel(CHANNEL) == null) {
            nm.createNotificationChannel(
                NotificationChannel(CHANNEL, getString(R.string.sessions_channel), NotificationManager.IMPORTANCE_LOW),
            )
        }
        val open = PendingIntent.getActivity(
            this, 0, Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE,
        )
        val disconnect = PendingIntent.getService(
            this, 1, Intent(this, SessionService::class.java).setAction(ACTION_DISCONNECT_ALL),
            PendingIntent.FLAG_IMMUTABLE,
        )
        val text = listOfNotNull(
            when (count) {
                0 -> null
                1 -> "1 session open"
                else -> "$count sessions open"
            },
            when (tunnels) {
                0 -> null
                1 -> "1 tunnel running"
                else -> "$tunnels tunnels running"
            },
        ).joinToString(", ")
        return Notification.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle("OpnTerm")
            .setContentText(text)
            .setContentIntent(open)
            .setOngoing(true)
            .addAction(Notification.Action.Builder(null, "Disconnect all", disconnect).build())
            .build()
    }

    companion object {
        private const val CHANNEL = "sessions"
        private const val NOTIFICATION_ID = 1
        private const val EXTRA_COUNT = "count"
        private const val EXTRA_TUNNELS = "tunnels"
        private const val ACTION_DISCONNECT_ALL = "disconnect_all"

        fun start(context: Context, count: Int, tunnels: Int = 0) {
            val intent = Intent(context, SessionService::class.java).putExtra(EXTRA_COUNT, count).putExtra(EXTRA_TUNNELS, tunnels)
            try {
                context.startForegroundService(intent)
            } catch (e: IllegalStateException) {
                // Started from the background (Android 12+ forbids it): the
                // next start from the foreground brings it up.
            }
        }

        fun stop(context: Context) {
            context.stopService(Intent(context, SessionService::class.java))
        }
    }
}
