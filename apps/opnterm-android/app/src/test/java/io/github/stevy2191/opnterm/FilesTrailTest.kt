// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm

import io.github.stevy2191.opnterm.ui.trailAfter
import org.junit.Assert.assertEquals
import org.junit.Test

/** Back in Files returns the way you came and leaves from the first folder (#155). */
class FilesTrailTest {
    /** The trail after opening Files in the first folder and going through the rest. */
    private fun after(vararg folders: String): List<String> =
        folders.toList().zipWithNext().fold(emptyList()) { trail, (from, to) -> trailAfter(trail, from, to) }

    @Test
    fun theFirstFolderHasNowhereToGoBackTo() {
        assertEquals(emptyList<String>(), after("/home/me"))
    }

    @Test
    fun backReturnsTheWayYouCame() {
        assertEquals(listOf("/home/me", "/home/me/a"), after("/home/me", "/home/me/a", "/home/me/a/b"))
        // The up arrow is a step like any other.
        assertEquals(listOf("/home/me"), after("/home/me", "/home"))
    }

    @Test
    fun comingBackToTheFirstFolderStartsOver() {
        assertEquals(emptyList<String>(), after("/home/me", "/home", "/home/me"))
    }

    @Test
    fun theSameFolderAgainIsNoStep() {
        assertEquals(emptyList<String>(), after("/", "/"))
    }
}
