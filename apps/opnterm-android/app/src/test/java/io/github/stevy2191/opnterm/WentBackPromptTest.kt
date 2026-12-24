// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** The question when a server was put back to before an update. */
class WentBackPromptTest {
    private val told = mutableListOf<Pair<String, Boolean>>()
    private val prompt = WentBackPrompt { id, yes -> told += id to yes }

    @Test
    fun asksUntilAnswered() {
        assertNull(prompt.text.value)
        prompt.ask("a", "Use it?")
        assertEquals("Use it?", prompt.text.value)
        prompt.answer(true)
        assertNull(prompt.text.value)
        assertEquals(listOf("a" to true), told)
    }

    @Test
    fun lockingTakesTheQuestionAway() {
        prompt.ask("a", "Use it?")
        prompt.ask(null, null)
        assertNull(prompt.text.value)
        // A tap that comes too late answers nothing.
        prompt.answer(true)
        assertEquals(emptyList<Pair<String, Boolean>>(), told)
    }
}
