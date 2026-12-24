// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm

import android.graphics.Rect
import android.view.accessibility.AccessibilityWindowInfo
import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextReplacement
import androidx.compose.ui.unit.dp
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import io.github.stevy2191.opnterm.ui.FormDialog
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/** The keyboard must not cover a form's buttons or its last fields. */
@RunWith(AndroidJUnit4::class)
class FormDialogTest {
    @get:Rule
    val rule = createAndroidComposeRule<ComponentActivity>()

    private val automation = InstrumentationRegistry.getInstrumentation().uiAutomation

    @Before
    fun letTheTestSeeTheKeyboardsWindow() {
        automation.serviceInfo = automation.serviceInfo.apply {
            flags = flags or android.accessibilityservice.AccessibilityServiceInfo.FLAG_RETRIEVE_INTERACTIVE_WINDOWS
        }
    }

    /** Where the keyboard starts on the screen; null while it is not up. */
    private fun keyboardTop(): Int? =
        automation.windows.firstOrNull { it.type == AccessibilityWindowInfo.TYPE_INPUT_METHOD }
            ?.let { w -> Rect().also(w::getBoundsInScreen).takeIf { it.height() > 0 }?.top }

    private fun bottomOnScreen(text: String): Float {
        val node = rule.onNodeWithText(text).fetchSemanticsNode()
        return node.positionOnScreen.y + node.size.height
    }

    private fun waitForTheKeyboard(): Int {
        rule.waitUntil(60_000) { keyboardTop() != null }
        rule.waitForIdle()
        return keyboardTop()!!
    }

    /** `Save` moves up as the keyboard comes in, so it gets a moment. */
    private fun assertAboveTheKeyboard(text: String) {
        val top = waitForTheKeyboard()
        try {
            rule.waitUntil(10_000) { bottomOnScreen(text) <= top }
        } catch (_: androidx.compose.ui.test.ComposeTimeoutException) {
            // Reported below, with where it is.
        }
        assertTrue("$text ends at ${bottomOnScreen(text)}, the keyboard starts at $top", bottomOnScreen(text) <= top)
    }

    private fun showForm(fields: Int) {
        rule.setContent {
            val values = remember { mutableStateMapOf<Int, String>() }
            var title by remember { mutableStateOf("Form") }
            FormDialog(
                onDismissRequest = {},
                title = { Text(title) },
                text = {
                    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                        for (i in 1..fields) {
                            OutlinedTextField(
                                values[i] ?: "",
                                { values[i] = it; title = "Form $it" },
                                label = { Text("Field $i") },
                                singleLine = true,
                            )
                        }
                    }
                },
                confirmButton = { TextButton(onClick = {}) { Text("Save") } },
                dismissButton = { TextButton(onClick = {}) { Text("Cancel") } },
            )
        }
    }

    @Test
    fun theKeyboardLeavesALongFormsButtonsInView() {
        showForm(fields = 8)
        rule.onNode(hasSetTextAction() and hasText("Field 1")).performClick()
        assertAboveTheKeyboard("Save")
        // Typing changes the dialog's title, which sets its window up again.
        rule.onNode(hasSetTextAction() and hasText("Field 1")).performTextReplacement("abc")
        rule.onNodeWithText("Form abc").assertIsDisplayed()
        assertAboveTheKeyboard("Save")
    }

    @Test
    fun aLongFormScrollsToItsLastFieldAboveTheKeyboard() {
        showForm(fields = 8)
        rule.onNode(hasSetTextAction() and hasText("Field 1")).performClick()
        waitForTheKeyboard()
        rule.onNodeWithText("Field 8").performScrollTo().assertIsDisplayed()
        assertAboveTheKeyboard("Field 8")
        assertAboveTheKeyboard("Save")
    }
}
