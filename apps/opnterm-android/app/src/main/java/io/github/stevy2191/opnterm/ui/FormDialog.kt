// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import android.view.WindowManager
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.window.DialogWindowProvider

/**
 * A dialog with something to type in: use it in place of [AlertDialog]
 * whenever there is a text field. A plain dialog only slides up far enough to
 * show the field being typed in, which leaves its buttons under the keyboard.
 * This one shrinks to the room above the keyboard, and `text` scrolls (so it
 * must not scroll by itself).
 */
@Composable
internal fun FormDialog(
    onDismissRequest: () -> Unit,
    title: @Composable () -> Unit,
    text: @Composable () -> Unit,
    confirmButton: @Composable () -> Unit,
    dismissButton: (@Composable () -> Unit)? = null,
) {
    AlertDialog(
        onDismissRequest = onDismissRequest,
        title = title,
        text = {
            val window = (LocalView.current.parent as? DialogWindowProvider)?.window
            @Suppress("DEPRECATION") // Still what sizes a dialog's window, on every Android version.
            SideEffect { window?.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE) }
            Box(Modifier.verticalScroll(rememberScrollState())) { text() }
        },
        confirmButton = confirmButton,
        dismissButton = dismissButton,
    )
}
