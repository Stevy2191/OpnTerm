// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.notify

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import io.github.stevy2191.opnterm.MainActivity
import io.github.stevy2191.opnterm.R

/** Server notifications (#111) as Android notifications. */
object Notifier {
    private const val CHANNEL = "notices"

    /** Shows `title`; tapping it opens `link` (an opnterm:// link) in the app. */
    fun show(context: Context, title: String, link: String?) {
        if (!allowed(context)) return
        val nm = manager(context)
        val target = link ?: "opnterm://notices"
        val open = Intent(Intent.ACTION_VIEW, Uri.parse(target), context, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
        val id = (System.nanoTime() and 0x3fffffff).toInt() + 100
        val tap = PendingIntent.getActivity(context, id, open, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        val n = Notification.Builder(context, CHANNEL)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle("OpnTerm")
            .setContentText(title)
            .setStyle(Notification.BigTextStyle().bigText(title))
            .setContentIntent(tap)
            .setAutoCancel(true)
            .build()
        nm.notify(id, n)
    }

    /** The "Server notifications" channel (#111), made the first time. */
    private fun manager(context: Context): NotificationManager {
        val nm = context.getSystemService(NotificationManager::class.java)
        if (nm.getNotificationChannel(CHANNEL) == null) {
            nm.createNotificationChannel(
                NotificationChannel(CHANNEL, context.getString(R.string.notices_channel), NotificationManager.IMPORTANCE_DEFAULT),
            )
        }
        return nm
    }

    private fun allowed(context: Context): Boolean =
        Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU ||
            context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED

    /** Approve or Deny on an approval notification (#110): MainActivity votes. */
    const val ACTION_VOTE = "io.github.stevy2191.opnterm.APPROVAL_VOTE"
    const val EXTRA_REQUEST = "request"
    const val EXTRA_YES = "yes"
    const val EXTRA_NOTIFICATION = "notification"

    const val EXTRA_NONCE = "nonce"

    /**
     * The Approve and Deny buttons shown, by request id: a random nonce for
     * each, kept in memory only. MainActivity is exported, so a vote intent
     * counts only with the nonce of a button this process showed (#110).
     */
    private class Shown(val account: String, val approve: String, val deny: String)

    private val shown = java.util.concurrent.ConcurrentHashMap<String, Shown>()
    private val random = java.security.SecureRandom()

    private fun nonce(): String {
        val b = ByteArray(16)
        random.nextBytes(b)
        return b.joinToString("") { "%02x".format(it) }
    }

    /** A vote a notification button may cast: the account comes from the record, not the intent. */
    class Vote(val account: String, val request: String, val yes: Boolean)

    /**
     * The vote of a vote intent, when its nonce is the one recorded for that
     * request and answer (compared in constant time); used once. Null for a
     * forged intent, or one from before the process restarted.
     */
    fun takeVote(request: String?, yes: Boolean, nonce: String?): Vote? {
        if (request == null || nonce == null) return null
        val s = shown[request] ?: return null
        val want = if (yes) s.approve else s.deny
        val ok = java.security.MessageDigest.isEqual(want.toByteArray(), nonce.toByteArray())
        if (!ok) return null
        // Either button works once; the other goes with it.
        if (!shown.remove(request, s)) return null
        return Vote(s.account, request, yes)
    }

    /** One notification per request, so a vote can take it away. */
    private fun approvalId(requestId: String) = (requestId.hashCode() and 0x3fffffff) + 100

    /**
     * An approval notification (#110): "<email> asks: <title>" with Approve
     * and Deny (they open the app, which asks to unlock first when locked),
     * or how one of this person's own requests ended. Tapping opens
     * Approvals.
     */
    fun showApproval(context: Context, notice: uniffi.opnterm_mobile.ApprovalNotice) {
        if (!allowed(context)) return
        val nm = manager(context)
        val id = approvalId(notice.requestId)
        val open = Intent(Intent.ACTION_VIEW, Uri.parse("opnterm://approvals"), context, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
        val tap = PendingIntent.getActivity(context, id, open, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        val b = Notification.Builder(context, CHANNEL)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle("OpnTerm")
            .setContentText(notice.text)
            .setStyle(Notification.BigTextStyle().bigText(notice.text))
            .setContentIntent(tap)
            .setAutoCancel(true)
        if (notice.toVote) {
            val record = Shown(notice.accountId, nonce(), nonce())
            shown[notice.requestId] = record
            for ((yes, label) in listOf(true to "Approve", false to "Deny")) {
                val vote = Intent(ACTION_VOTE, null, context, MainActivity::class.java)
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
                    .putExtra(EXTRA_REQUEST, notice.requestId)
                    .putExtra(EXTRA_YES, yes)
                    .putExtra(EXTRA_NONCE, if (yes) record.approve else record.deny)
                    .putExtra(EXTRA_NOTIFICATION, id)
                // Distinct request codes, so Approve and Deny keep their own extras.
                val pi = PendingIntent.getActivity(
                    context,
                    id * 2 + if (yes) 1 else 0,
                    vote,
                    PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
                )
                b.addAction(Notification.Action.Builder(android.graphics.drawable.Icon.createWithResource(context, R.drawable.ic_notification), label, pi).build())
            }
        }
        nm.notify(id, b.build())
    }

    fun cancel(context: Context, id: Int) {
        context.getSystemService(NotificationManager::class.java).cancel(id)
    }
}
