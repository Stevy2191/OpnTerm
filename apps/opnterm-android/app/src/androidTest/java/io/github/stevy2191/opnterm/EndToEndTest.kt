// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm

import android.Manifest
import android.os.Build
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsSelected
import androidx.compose.ui.test.longClick
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.isSelectable
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performTextClearance
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.hasTestTag
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextReplacement
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.rule.GrantPermissionRule
import androidx.test.runner.lifecycle.ActivityLifecycleMonitorRegistry
import androidx.test.runner.lifecycle.Stage
import androidx.compose.ui.test.onNodeWithTag
import androidx.test.services.storage.TestStorage
import android.graphics.Bitmap
import io.github.stevy2191.opnterm.session.SessionStatus
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/**
 * The whole app on an emulator: create the vault, add the test SSH server
 * (the fixture container on the CI host, which the emulator reaches at
 * 10.0.2.2), connect, trust its key and run a command.
 */
@RunWith(AndroidJUnit4::class)
class EndToEndTest {
    // The first launch asks for notification permission (the "sessions
    // open" notification); its dialog would cover the app.
    @get:Rule(order = 0)
    val notifications: GrantPermissionRule =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            GrantPermissionRule.grant(Manifest.permission.POST_NOTIFICATIONS, Manifest.permission.CAMERA)
        } else {
            GrantPermissionRule.grant(Manifest.permission.CAMERA)
        }

    @get:Rule(order = 1)
    val rule = createAndroidComposeRule<MainActivity>()

    private val app get() = InstrumentationRegistry.getInstrumentation().targetContext.applicationContext as OpnTermApp

    /** A screenshot for the CI artifact, to see the UI without a device. */
    private fun shot(name: String) {
        rule.waitForIdle()
        Thread.sleep(400)
        val bmp = InstrumentationRegistry.getInstrumentation().uiAutomation.takeScreenshot() ?: return
        TestStorage().openOutputFile("screens/$name.png").use { bmp.compress(Bitmap.CompressFormat.PNG, 100, it) }
    }

    private fun field(label: String) = rule.onNode(hasSetTextAction() and hasText(label))

    private fun waitFor(timeoutMs: Long = 30_000, what: () -> Boolean) = rule.waitUntil(timeoutMs) { what() }

    /**
     * Taps the button `text` until the text field `label` shows. A tap can be
     * lost on a CI emulator (a system dialog such as "System UI isn't
     * responding" covering the app for a moment). It is tapped again only
     * while it is the only node with that text: once the dialog is opening
     * (its title may match too), the test just waits for the field.
     */
    private fun tapUntilField(text: String, label: String) {
        val shown = { rule.onAllNodes(hasSetTextAction() and hasText(label)).fetchSemanticsNodes().isNotEmpty() }
        repeat(5) {
            if (shown()) return
            if (rule.onAllNodes(hasText(text)).fetchSemanticsNodes().size == 1) {
                rule.onNodeWithText(text).performClick()
            }
            try {
                waitFor(5_000) { shown() }
                return
            } catch (_: androidx.compose.ui.test.ComposeTimeoutException) {
                // Not open yet: tap again.
            }
        }
        waitFor { shown() }
    }

    /** Taps the button `text` until `shown` is on screen (see [tapUntilField]). */
    private fun tapUntilText(text: String, shown: String) {
        val there = { rule.onAllNodes(hasText(shown)).fetchSemanticsNodes().isNotEmpty() }
        repeat(5) {
            if (there()) return
            if (rule.onAllNodes(hasText(text)).fetchSemanticsNodes().size == 1) {
                rule.onNodeWithText(text).performClick()
            }
            try {
                waitFor(5_000) { there() }
                return
            } catch (_: androidx.compose.ui.test.ComposeTimeoutException) {
                // Not open yet: tap again.
            }
        }
        waitFor { there() }
    }

    /** Opens the fixture host's editor from its menu, and its Terminal section. */
    private fun openTerminalSection() {
        rule.onNodeWithText("fixture").performTouchInput { longClick() }
        rule.onNodeWithText("Edit").performClick()
        waitForText("Search settings")
        // The section line says "N lines · ..."; the list behind has no such row.
        val terminal = hasText("Terminal") and hasText("lines", substring = true)
        waitFor { rule.onAllNodes(terminal).fetchSemanticsNodes().isNotEmpty() }
        // Under More settings, below the basics.
        rule.onNode(terminal).performScrollTo().performClick()
        waitForText("When the shell exits")
    }

    /**
     * Fills the text field labelled `label`, once it is on screen. A dialog
     * that was just opened may not show its fields yet on a slow emulator,
     * and typing through the keyboard connection can fail while it starts,
     * so the text is set directly (as autofill does).
     */
    private fun enter(label: String, text: String) {
        // Android may recreate the activity at any moment on a CI emulator
        // (a configuration change); the editor then reopens, and the field
        // is filled again once it is back.
        repeat(3) { attempt ->
            waitFor { rule.onAllNodes(hasSetTextAction() and hasText(label)).fetchSemanticsNodes().isNotEmpty() }
            try {
                field(label).performTextReplacement(text)
                return
            } catch (e: AssertionError) {
                if (attempt == 2) throw e
            }
        }
    }

    /**
     * Waits for `text` on screen. While another activity is in front (the QR
     * scanner just closing), the app has no Compose screen yet and the
     * lookup throws: that counts as not there yet.
     */
    /**
     * Opens the session menu. The tap can miss: the keyboard slides up when
     * the panel closes and moves the bar the button is on. It is tapped again
     * only while the menu is not there.
     */
    private fun openSessionMenu() {
        repeat(3) {
            rule.onNodeWithContentDescription("Session menu").performClick()
            try {
                waitForText("Files", 5_000)
                return
            } catch (_: androidx.compose.ui.test.ComposeTimeoutException) {
                rule.waitForIdle()
            }
        }
        waitForText("Files")
    }

    /**
     * The phone's own Back, not a button of the app. Given to the app
     * directly: a real one only hides the keyboard while that is up.
     */
    private fun systemBack() {
        rule.waitForIdle()
        rule.runOnUiThread { rule.activity.onBackPressedDispatcher.onBackPressed() }
        rule.waitForIdle()
    }

    private fun waitForText(text: String, timeoutMs: Long = 30_000, substring: Boolean = false) =
        waitFor(timeoutMs) {
            try {
                rule.onAllNodes(hasText(text, substring = substring)).fetchSemanticsNodes().isNotEmpty()
            } catch (e: IllegalStateException) {
                false
            }
        }

    @Test
    fun createVaultAddHostConnectAndRunACommand() {
        try {
            steps()
        } catch (e: Throwable) {
            // What was on screen, for the CI artifact.
            runCatching { shot("failure") }
            // The build's log prints only this message: say where it stopped.
            val line = e.stackTrace.firstOrNull { it.className == EndToEndTest::class.java.name && it.methodName == "steps" }?.lineNumber
            val texts = runCatching {
                rule.onAllNodes(androidx.compose.ui.test.SemanticsMatcher("any") { true }).fetchSemanticsNodes()
                    .flatMap { it.config.getOrElse(androidx.compose.ui.semantics.SemanticsProperties.Text) { emptyList() } }
                    .joinToString(" | ") { it.text.replace("\n", " ") }.take(1_500)
            }.getOrElse { "unknown" }
            throw AssertionError("steps() line $line: ${e.message?.lineSequence()?.first()} On screen: $texts", e)
        }
    }

    private fun steps() {
        // Vault
        enter("Master password", "correct horse battery")
        enter("Repeat it", "correct horse battery")
        rule.onNodeWithText("Create vault").performClick()
        waitForText("Your recovery key")
        rule.onNodeWithText("I've written it down").performClick()
        rule.onNodeWithText("Continue").performClick()

        // Host
        // An empty vault shows the first-host screen with its New host button.
        waitForText("Add your first host")
        shot("0-empty")
        // The editor opens on the basics (name, address and login), with the
        // other sections under More settings; Back returns there.
        tapUntilText("New host", "Search settings")
        enter("Name", "fixture")
        enter("Address", "10.0.2.2")
        enter("Port", "2222")
        enter("Username", "opnterm")
        enter("Password (optional)", "opnterm")
        // Services on (page 6's Scheduled jobs live there; the Tools picker
        // lists only hosts that offer it).
        rule.onNodeWithText("Look & features").performScrollTo().performClick()
        rule.onNodeWithTag("feature-services").performScrollTo().performClick()
        rule.onNodeWithContentDescription("Back to the sections").performClick()
        rule.onNodeWithText("Save").performClick()
        waitForText("opnterm@10.0.2.2:2222")
        shot("1-hosts")

        // Edit it: in Terminal, "Keep the tab (Enter reconnects)" is chosen,
        // saved, and still chosen when the editor is opened again.
        openTerminalSection()
        // The emulator's screen is small: the row is below the fold, and a
        // tap outside the window is lost, so it is scrolled into view first.
        rule.onNodeWithText("Keep the tab (Enter reconnects)").performScrollTo().performClick()
        rule.onNodeWithText("Keep the tab (Enter reconnects)").assertIsSelected()
        rule.onNodeWithText("Save").performClick()
        waitFor { rule.onAllNodes(hasText("Search settings")).fetchSemanticsNodes().isEmpty() }
        openTerminalSection()
        waitForText("Keep the tab (Enter reconnects)")
        rule.onNodeWithText("Keep the tab (Enter reconnects)").assertIsSelected()
        shot("1b-host-terminal")
        rule.onNodeWithContentDescription("Back to the sections").performClick()
        rule.onNodeWithContentDescription("Cancel").performClick()
        waitFor { rule.onAllNodes(hasText("Search settings")).fetchSemanticsNodes().isEmpty() }

        // Connect, trust the key
        rule.onNodeWithText("fixture").performClick()
        waitForText("Trust and connect", 60_000)
        rule.onNodeWithText("Trust and connect").performClick()
        waitFor(60_000) { app.sessions.sessions.value.firstOrNull()?.status?.value == SessionStatus.Connected }

        // Run a command and read it back from the emulator's screen.
        val session = app.sessions.sessions.value.first().session!!
        session.sendText("echo android-\$((6*7))\n")
        waitFor {
            session.screen().lines.any { line -> line.runs.joinToString("") { it.text }.contains("android-42") }
        }
        shot("2-terminal")
        // The session bar (Back, sessions, keyboard, +) is on screen and not
        // painted over by the terminal, which once drew outside its own bounds.
        rule.onNodeWithContentDescription("Keys, snippets and history").assertIsDisplayed()
        rule.onNodeWithContentDescription("Back").assertIsDisplayed()
        // The key row stays: its page label shows.
        rule.onNodeWithText("MAIN").assertIsDisplayed()

        // A snippet with a placeholder, made on the Snippets screen (the
        // + panel's Manage snippets) ...
        rule.onNodeWithContentDescription("Keys, snippets and history").performClick()
        // The panel slides in: wait for its tab before tapping it.
        waitFor { rule.onAllNodes(hasText("SNIPPETS")).fetchSemanticsNodes().isNotEmpty() }
        rule.onNodeWithText("SNIPPETS").performClick()
        rule.onNodeWithText("Manage snippets").performClick()
        rule.onNodeWithContentDescription("New snippet").performClick()
        waitFor { rule.onAllNodes(hasSetTextAction() and hasText("Name")).fetchSemanticsNodes().isNotEmpty() }
        enter("Name", "Say")
        enter("Commands", "echo snippet-{word}")
        rule.onNodeWithText("Save").performClick()
        waitForText("Say")
        // ... then back in the terminal (Sessions lists it), sent from the panel.
        rule.onNodeWithText("Sessions").performClick()
        rule.onNodeWithText("fixture").performClick()
        waitFor { rule.onAllNodes(hasText("MAIN")).fetchSemanticsNodes().isNotEmpty() }
        rule.onNodeWithContentDescription("Keys, snippets and history").performClick()
        // The panel slides in: wait for its tab before tapping it.
        waitFor { rule.onAllNodes(hasText("SNIPPETS")).fetchSemanticsNodes().isNotEmpty() }
        rule.onNodeWithText("SNIPPETS").performClick()
        waitForText("Say")
        shot("3-snippets-panel")
        rule.onNodeWithText("Say").performClick()
        enter("word", "ok")
        rule.onNodeWithText("Send").performClick()
        waitFor {
            session.screen().lines.any { line -> line.runs.joinToString("") { it.text }.contains("snippet-ok") }
        }
        // Closing the panel brings the key row back.
        rule.onNodeWithContentDescription("Keys, snippets and history").performClick()

        // Files, from the session menu, lists the home folder.
        session.sendText("mkdir -p ~/phone-files-test/inside-test ~/.phone-hidden-test\n")
        openSessionMenu()
        rule.onNodeWithText("Files").performClick()
        waitForText("phone-files-test")
        shot("3b-files")
        // Hidden files (every home has some) are listed only once asked for.
        assertTrue(rule.onAllNodes(hasText(".phone-hidden-test")).fetchSemanticsNodes().isEmpty())
        rule.onNodeWithContentDescription("More").performClick()
        rule.onNodeWithText("Show hidden files").performClick()
        waitForText(".phone-hidden-test")
        shot("3c-files-hidden")
        rule.onNodeWithContentDescription("More").performClick()
        rule.onNodeWithText("Show hidden files").performClick()
        waitFor { rule.onAllNodes(hasText(".phone-hidden-test")).fetchSemanticsNodes().isEmpty() }
        // The phone's Back returns to the folder before.
        rule.onNodeWithText("phone-files-test").performClick()
        waitForText("inside-test")
        systemBack()
        waitForText("phone-files-test")
        // From the folder Files opened in, it leaves for the terminal.
        systemBack()
        waitFor { rule.onAllNodes(hasText("MAIN")).fetchSemanticsNodes().isNotEmpty() }
        openSessionMenu()
        rule.onNodeWithText("Files").performClick()
        waitForText("phone-files-test")
        rule.onNodeWithContentDescription("Back").performClick()
        waitFor { rule.onAllNodes(hasText("phone-files-test")).fetchSemanticsNodes().isEmpty() }

        // Back returns to Sessions, where this terminal was opened from (#158).
        rule.onNodeWithContentDescription("Back").performClick()
        waitFor { rule.onAllNodes(hasText("Sessions") and isSelectable()).fetchSemanticsNodes().isNotEmpty() }
        rule.onNode(hasText("Sessions") and isSelectable()).assertIsSelected()
        // Home lists the open session.
        rule.onNodeWithText("Home").performClick()
        // Section titles are drawn in capitals.
        waitFor { rule.onAllNodes(hasText("Open sessions", ignoreCase = true)).fetchSemanticsNodes().isNotEmpty() }
        shot("4-home")

        // Search finds the host and the snippet.
        rule.onNodeWithContentDescription("Search").performClick()
        rule.onNode(hasTestTag("search")).performTextInput("fixt")
        waitFor { rule.onAllNodes(hasText("HOSTS", ignoreCase = true)).fetchSemanticsNodes().isNotEmpty() }
        rule.onNode(hasTestTag("search")).performTextClearance()
        rule.onNode(hasTestTag("search")).performTextInput("snippet-")
        waitForText("Say")
        shot("4b-search")
        rule.onNodeWithContentDescription("Back").performClick()
        waitFor { rule.onAllNodes(hasText("Open sessions", ignoreCase = true)).fetchSemanticsNodes().isNotEmpty() }

        // The Dashboard tab: the summary line (the phone has no server
        // here, so the host is "Not checked") and the host's card.
        rule.onNodeWithText("Dashboard").performClick()
        waitFor { rule.onAllNodes(hasText("hosts online", substring = true)).fetchSemanticsNodes().isNotEmpty() }
        rule.onNodeWithTag("dashboard-summary").assertIsDisplayed()
        waitForText("Not checked")
        shot("4c-dashboard")

        // The bottom bar: Sessions lists it too; Snippets is under Tools,
        // Servers under Settings.
        rule.onNodeWithText("Sessions").performClick()
        waitForText("Close")
        rule.onNodeWithText("Tools").performClick()
        rule.onNodeWithText("Snippets").performClick()
        waitForText("Say")
        rule.onNodeWithContentDescription("Back").performClick()
        rule.onNodeWithText("Settings").performClick()
        waitForText("Servers")
        shot("5-settings")

        // Settings is grouped: This phone and Synced (their labels are drawn
        // in capitals), then About. Rows below the fold are scrolled to
        // first, a tap outside the window is lost.
        waitFor { rule.onAllNodes(hasText("This phone", ignoreCase = true)).fetchSemanticsNodes().isNotEmpty() }
        waitFor { rule.onAllNodes(hasText("Synced", ignoreCase = true)).fetchSemanticsNodes().isNotEmpty() }
        // Host defaults: the workspace's defaults in the host editor's sections.
        rule.onNodeWithText("Host defaults").performScrollTo().performClick()
        waitForText("What every host in this workspace starts with", substring = true)
        waitForText("Terminal")
        shot("5-host-defaults")
        rule.onNodeWithContentDescription("Back").performClick()
        // General holds Notifications (moved from the top of the list).
        rule.onNodeWithText("General").performScrollTo().performClick()
        waitForText("Notifications")
        rule.onNodeWithContentDescription("Back").performClick()
        // About: the links, and the note that nothing about the hosts is sent.
        rule.onNodeWithText("About").performScrollTo().performClick()
        waitForText("Star on GitHub")
        waitForText("Report a problem")
        waitForText("Opens in your browser. Nothing about your hosts is sent.")
        shot("5-about")
        rule.onNodeWithContentDescription("Back").performClick()

        // Link a server > Scan QR code opens the camera, and coming back
        // leaves the dialog open (it once closed the app).
        rule.onNodeWithText("Servers").performScrollTo().performClick()
        rule.onNodeWithTag("link-server").performClick()
        waitForText("Scan QR code")
        val instr = InstrumentationRegistry.getInstrumentation()
        // Counts start attempts without blocking them.
        val starts = instr.addMonitor(com.journeyapps.barcodescanner.CaptureActivity::class.java.name, null, false)
        shot("5a-link")
        rule.onNodeWithText("Scan QR code").performClick()
        val scanner = {
            var found = false
            instr.runOnMainSync {
                found = ActivityLifecycleMonitorRegistry.getInstance()
                    .getActivitiesInStage(Stage.RESUMED)
                    .any { it is com.journeyapps.barcodescanner.CaptureActivity }
            }
            found
        }
        val end = System.currentTimeMillis() + 20_000
        while (!scanner()) {
            if (System.currentTimeMillis() >= end) {
                shot("5b-no-scanner")
                var top = ""
                instr.runOnMainSync {
                    top = Stage.values().joinToString { st ->
                        "$st=" + ActivityLifecycleMonitorRegistry.getInstance().getActivitiesInStage(st).joinToString { it.javaClass.simpleName }
                    }
                }
                throw AssertionError("the QR scanner never opened: start attempts=${starts.hits}; activities: $top")
            }
            Thread.sleep(200)
        }
        Thread.sleep(1_000)
        shot("5b-scanner")
        assertTrue("the QR scanner closed by itself", scanner())
        instr.uiAutomation.performGlobalAction(android.accessibilityservice.AccessibilityService.GLOBAL_ACTION_BACK)
        waitForText("Server address")
        rule.onNodeWithText("Cancel").performClick()
        rule.onNodeWithContentDescription("Back").performClick()

        // Credentials (Settings): the list, a new password credential, its
        // page, a copy of it, then a generated key and the install picker.
        rule.onNodeWithText("Credentials").performScrollTo().performClick()
        waitForText("Kept on this phone only, encrypted. Nothing here is synced.")
        shot("6a-credentials-empty")
        rule.onNodeWithContentDescription("New credential").performClick()
        enter("Name", "Deploy")
        enter("Username", "deploy")
        enter("Password (blank: asked each time)", "test-secret")
        rule.onNodeWithText("Save").performClick()
        // The list's row, not the closing form's name field.
        waitForText("Password \u00b7 Not used", substring = true)
        rule.onNodeWithText("Deploy").performClick()
        waitForText("Password sign-in")
        waitForText("Signs in with")
        waitForText("No notes. Edit the credential to add some.")
        shot("6b-credential-detail")
        rule.onNodeWithText("Duplicate").performClick()
        waitForText("Deploy copy")
        rule.onNodeWithContentDescription("Back").performClick()
        waitForText("Kept on this phone only, encrypted. Nothing here is synced.")
        // The filter chips narrow the list.
        rule.onNodeWithText("Keys").performClick()
        waitForText("No credentials here.")
        rule.onNodeWithText("All").performClick()
        rule.onNodeWithContentDescription("New credential").performClick()
        enter("Name", "Deploy key")
        rule.onNodeWithText("Key", useUnmergedTree = true).performClick()
        // Below the keyboard on a small screen: scroll the dialog to it first.
        rule.onNodeWithText("Generate new key").performScrollTo().performClick()
        waitForText("Generated on this device. Copy the public key or install it on hosts afterwards.", 60_000)
        shot("6c-credential-generate")
        rule.onNodeWithText("Save").performClick()
        waitForText("Deploy key")
        rule.onNodeWithText("Deploy key").performClick()
        waitForText("Public key")
        waitForText("The private key is never shown, exported plain, or sent to the server unencrypted.")
        rule.onNodeWithText("Install on a host\u2026").performClick()
        waitForText("fixture")
        shot("6d-credential-install")
        InstrumentationRegistry.getInstrumentation().uiAutomation
            .performGlobalAction(android.accessibilityservice.AccessibilityService.GLOBAL_ACTION_BACK)
        rule.onNodeWithContentDescription("Back").performClick()
        rule.onNodeWithContentDescription("Back").performClick()

        // Scheduled jobs (page 6): Tools > Services > the Scheduled jobs tab on
        // the fixture host (it may have no crontab: never an error wall), then
        // the New job sheet with its cron preview, cancelled without a write.
        rule.onNodeWithText("Tools").performClick()
        rule.onNodeWithText("Services").performClick()
        waitForText("Pick a host")
        rule.onNodeWithText("fixture").performClick()
        waitForText("Scheduled jobs")
        rule.onNodeWithText("Scheduled jobs").performClick()
        waitForText("+ New job", 60_000)
        waitForText("Reads crontabs, /etc/cron.d and systemd timers. Results come from the journal and syslog.")
        shot("7a-scheduled-jobs")
        rule.onNodeWithText("+ New job").performClick()
        waitForText("New scheduled job")
        enter("Name", "Nightly backup")
        enter("Command", "/usr/local/bin/backup.sh")
        rule.onNodeWithText("Weekly").performClick()
        waitForText("cron: 0 4 * * 0")
        rule.onNodeWithText("Alert me if it fails").performScrollTo()
        waitForText("Add job")
        shot("7b-new-job")
        rule.onNodeWithText("Cancel").performScrollTo().performClick()
        waitFor { rule.onAllNodes(hasText("New scheduled job")).fetchSemanticsNodes().isEmpty() }
        rule.onNodeWithContentDescription("Back").performClick()

        // The vault locks, the session keeps running.
        app.core.lock()
        assertTrue(session.isConnected())
        app.sessions.closeAll()
    }
}
