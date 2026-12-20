// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm

import org.junit.Assert.assertEquals
import org.junit.Test

/** Leaving or closing a session returns to the screen it was opened from (#158). */
class SessionBackTest {
    /** Where leaving returns after visiting `screens` in order. */
    private fun after(vararg screens: Screen): Screen =
        screens.toList().zipWithNext().fold(Screen.Home as Screen) { back, (from, to) -> sessionBackAfter(back, from, to) }

    @Test
    fun returnsToTheScreenItWasOpenedFrom() {
        for (from in listOf(Screen.Home, Screen.Hosts, Screen.Sessions, Screen.Dashboard, Screen.Search, Screen.Docker("h"))) {
            assertEquals(from, after(from, Screen.Terminal(1)))
        }
    }

    @Test
    fun theTmuxListInBetweenIsNotTheOrigin() {
        assertEquals(Screen.Hosts, after(Screen.Hosts, Screen.Tmux("h", pick = true), Screen.Terminal(1)))
    }

    @Test
    fun switchingSessionsAndFilesKeepTheOrigin() {
        assertEquals(
            Screen.Hosts,
            after(Screen.Hosts, Screen.Terminal(1), Screen.Terminal(2), Screen.Files(2, fromTools = false), Screen.Terminal(2)),
        )
    }

    @Test
    fun theLatestOriginWins() {
        assertEquals(Screen.Sessions, after(Screen.Hosts, Screen.Terminal(1), Screen.Hosts, Screen.Sessions, Screen.Terminal(1)))
    }

    @Test
    fun neverReturnsToTheUnlockScreen() {
        assertEquals(Screen.Home, after(Screen.Hosts, Screen.Terminal(1), Screen.Unlock, Screen.Terminal(1)))
    }
}
