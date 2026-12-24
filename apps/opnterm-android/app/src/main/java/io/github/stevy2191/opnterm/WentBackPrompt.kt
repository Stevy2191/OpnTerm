// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/** `opnterm_sync::went_back::TITLE`, `YES` and `NO`; a test in opnterm-mobile keeps them the same. */
internal const val WENT_BACK_TITLE = "The server was put back"
internal const val WENT_BACK_YES = "Use the server’s data"
internal const val WENT_BACK_NO = "Not now"

/**
 * The question when a server was put back to how it was before an update.
 * `tell` takes the answer: the account and yes or no.
 */
class WentBackPrompt(private val tell: (String, Boolean) -> Unit) {
    private var server: String? = null
    private val _text = MutableStateFlow<String?>(null)

    /** The question to show, or null. */
    val text: StateFlow<String?> = _text.asStateFlow()

    /** Account `id` waits for an answer to `question`; null: none does. */
    @Synchronized
    fun ask(id: String?, question: String?) {
        server = id
        _text.value = if (id == null) null else question
    }

    @Synchronized
    fun answer(yes: Boolean) {
        val id = server ?: return
        ask(null, null)
        tell(id, yes)
    }
}
