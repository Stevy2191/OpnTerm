// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm

import io.github.stevy2191.opnterm.ui.keysOnly
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** What stays under the terminal when the keyboard leaves little room (#154). */
class ShortScreenTest {
    @Test
    fun aSidewaysPhoneWithItsKeyboardUpKeepsTheKeysOnly() {
        // 411 dp high, less the bars and a keyboard of 220.
        assertTrue(keysOnly(heightDp = 165f, plusOpen = false))
    }

    @Test
    fun withRoomEveryBarShows() {
        // Sideways without the keyboard, and upright with it.
        assertFalse(keysOnly(heightDp = 385f, plusOpen = false))
        assertFalse(keysOnly(heightDp = 520f, plusOpen = false))
    }

    @Test
    fun thePlusPanelKeepsItsBar() {
        // Its button closes it again.
        assertFalse(keysOnly(heightDp = 165f, plusOpen = true))
    }
}
