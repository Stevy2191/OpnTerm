// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm

import android.graphics.Bitmap
import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.width
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.Notifications
import androidx.compose.material.icons.filled.Search
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.services.storage.TestStorage
import io.github.stevy2191.opnterm.ui.AppTitle
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/** Home's title shows the app's name whole or not at all, also while the bell is still to come. */
@OptIn(ExperimentalMaterial3Api::class)
@RunWith(AndroidJUnit4::class)
class AppTitleTest {
    @get:Rule
    val rule = createAndroidComposeRule<ComponentActivity>()

    private var bell by mutableStateOf(false)

    /** A bar like Home's, `width` wide: a server's name of `scope`, search, the bell once it is there, lock. */
    private fun showBar(width: Dp, scope: Dp) = rule.setContent {
        TopAppBar(
            title = { AppTitle(iconsToCome = if (bell) 0 else 1) },
            actions = {
                Spacer(Modifier.width(scope))
                IconButton(onClick = {}) { Icon(Icons.Filled.Search, null) }
                if (bell) IconButton(onClick = {}) { Icon(Icons.Filled.Notifications, null) }
                IconButton(onClick = {}) { Icon(Icons.Filled.Lock, null) }
            },
            modifier = Modifier.width(width).testTag("bar"),
        )
    }

    private fun assertNoName() {
        val names = rule.onAllNodesWithText("OpnTerm").fetchSemanticsNodes()
        assertTrue("the name shows", names.all { it.size.width == 0 })
    }

    private fun shot(name: String) {
        val bmp = rule.onNodeWithTag("bar").captureToImage().asAndroidBitmap()
        TestStorage().openOutputFile("screens/$name.png").use { bmp.compress(Bitmap.CompressFormat.PNG, 100, it) }
    }

    @Test
    fun aNameWithoutRoomNeverShows() {
        // The room left for the name is about half its width, as on a phone
        // with a server's long name beside it.
        showBar(width = 360.dp, scope = 165.dp)
        assertNoName()
        shot("title-narrow-before-bell")
        bell = true
        assertNoName()
    }

    @Test
    fun aNameThatFitsOnlyUntilTheBellComesNeverShows() {
        showBar(width = 360.dp, scope = 100.dp)
        assertNoName()
        bell = true
        assertNoName()
    }

    @Test
    fun aNameWithRoomShowsBeforeAndAfterTheBell() {
        showBar(width = 360.dp, scope = 20.dp)
        rule.onNodeWithText("OpnTerm").assertIsDisplayed()
        bell = true
        rule.onNodeWithText("OpnTerm").assertIsDisplayed()
        shot("title-wide-after-bell")
    }
}
