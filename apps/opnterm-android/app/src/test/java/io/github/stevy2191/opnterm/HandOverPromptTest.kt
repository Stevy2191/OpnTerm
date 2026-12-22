// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** The question before server workspaces are handed to their server (#131). */
class HandOverPromptTest {
    private val told = mutableListOf<Pair<String, Boolean>>()
    private val prompt = HandOverPrompt { id, yes -> told += id to yes }

    @Test
    fun asksWithTheServersKeyUntilAnswered() {
        assertNull(prompt.handOverPrompt.value)
        prompt.ask("a", "SHA256:abc")
        assertEquals(
            "Hand your server workspaces to this server? Its key: SHA256:abc",
            prompt.handOverPrompt.value,
        )
        prompt.answerHandOver(false)
        assertNull(prompt.handOverPrompt.value)
        assertEquals(listOf("a" to false), told)
    }

    @Test
    fun lockingTakesTheQuestionAway() {
        prompt.ask("a", "SHA256:abc")
        prompt.ask(null, null)
        assertNull(prompt.handOverPrompt.value)
        // A tap that comes too late answers nothing.
        prompt.answerHandOver(true)
        assertEquals(emptyList<Pair<String, Boolean>>(), told)
    }
}
