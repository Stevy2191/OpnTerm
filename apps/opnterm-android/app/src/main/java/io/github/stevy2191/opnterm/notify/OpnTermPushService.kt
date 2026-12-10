// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.notify

import io.github.stevy2191.opnterm.OpnTermApp
import org.unifiedpush.android.connector.FailedReason
import org.unifiedpush.android.connector.PushService
import org.unifiedpush.android.connector.data.PushEndpoint
import org.unifiedpush.android.connector.data.PushMessage

/**
 * What the ntfy app (the UnifiedPush distributor) hands OpnTerm (#111).
 * The server posts plain JSON ({title, kind?, link?, host_id?}), not
 * WebPush-encrypted: the content is read whether or not the connector
 * decrypted it.
 */
class OpnTermPushService : PushService() {
    private val core get() = (application as OpnTermApp).core

    override fun onNewEndpoint(endpoint: PushEndpoint, instance: String) {
        val url = endpoint.url
        Thread { UnifiedPushSetup.newEndpoint(applicationContext, core, url) }.start()
    }

    override fun onMessage(message: PushMessage, instance: String) {
        val n = core.pushedNotice(message.content)
        Notifier.show(applicationContext, n.title, n.link)
    }

    override fun onRegistrationFailed(reason: FailedReason, instance: String) {
        UnifiedPushSetup.failed(applicationContext)
    }

    override fun onUnregistered(instance: String) {
        Thread { UnifiedPushSetup.unregistered(applicationContext, core) }.start()
    }
}
