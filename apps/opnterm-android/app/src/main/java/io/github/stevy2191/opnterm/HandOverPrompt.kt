// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/** `opnterm_proto::hub::HAND_OVER_QUESTION`; a test in opnterm-mobile keeps them the same. */
internal const val HAND_OVER_QUESTION = "Hand your server workspaces to this server? Its key: "

/** `opnterm_proto::hub::HAND_OVER_MEANS`, kept the same by that test too. */
internal const val HAND_OVER_MEANS = "The server can then read the hosts and logins in them, to connect for you, also with your devices off. Local workspaces are not included."

/**
 * The question before a server account's workspaces are handed to its
 * server (#131). `tell` takes the answer: the account and yes or no.
 */
class HandOverPrompt(private val tell: (String, Boolean) -> Unit) {
    private var server: String? = null
    private val _prompt = MutableStateFlow<String?>(null)

    /** The question to show, or null. */
    val handOverPrompt: StateFlow<String?> = _prompt.asStateFlow()

    /** Account `id` waits for an answer about the server key `pendingHandOver`; null: none does. */
    @Synchronized
    fun ask(id: String?, pendingHandOver: String?) {
        server = id
        _prompt.value = if (id == null || pendingHandOver == null) null else HAND_OVER_QUESTION + pendingHandOver
    }

    @Synchronized
    fun answerHandOver(yes: Boolean) {
        val id = server ?: return
        ask(null, null)
        tell(id, yes)
    }
}
