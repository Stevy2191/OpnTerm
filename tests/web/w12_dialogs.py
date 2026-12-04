# SPDX-License-Identifier: GPL-3.0-or-later
"""Dialogs as in the apps (0.4.1, part 3): the host editor's title,
subtitle, tabs, segmented controls and footer; the inherited credential's
card and Edit folder opening folder settings over the editor, Esc closing
only the top one; Rename… with Enter; the app's confirm dialog instead of
the browser's (Cancel keeps the folder, Delete deletes it); the saved
credentials' table with the editor over it; and workspace settings."""
import json
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import Browser  # noqa: E402

MODALS = "document.querySelectorAll('.modal').length"


def rect(b, sel):
    return b.js("(() => { const r = document.querySelector(%s).getBoundingClientRect();"
                " return [Math.round(r.width), Math.round(r.height)]; })()" % json.dumps(sel))


def texts(b, sel):
    return b.js("[...window.__top().querySelectorAll(%s)].map(x => x.innerText.trim())" % json.dumps(sel))


def escape(b):
    b.call("Input.dispatchKeyEvent", type="keyDown", key="Escape", code="Escape", windowsVirtualKeyCode=27)
    b.call("Input.dispatchKeyEvent", type="keyUp", key="Escape", code="Escape", windowsVirtualKeyCode=27)


def enter(b):
    b.call("Input.dispatchKeyEvent", type="keyDown", key="Enter", code="Enter", windowsVirtualKeyCode=13, text="\r")
    b.call("Input.dispatchKeyEvent", type="keyUp", key="Enter", code="Enter", windowsVirtualKeyCode=13)


with Browser(1400, 900) as b:
    b.open()
    b.sign_in()

    # The host editor, as the app's.
    b.row_menu("modern", "Edit…")
    b.dialog("modern", "the host editor")
    sub = b.js("window.__top().querySelector('.modal-subtitle').innerText")
    assert sub == "SSH · Lab", sub
    assert texts(b, ".modal-tab") == ["General", "Terminal", "Forwarding", "Advanced"], texts(b, ".modal-tab")
    assert texts(b, ".modal-foot button") == ["Delete…", "Cancel", "Save"], texts(b, ".modal-foot button")
    assert rect(b, ".modal.host-editor")[0] == 640, rect(b, ".modal.host-editor")
    protos = b.js("[...window.__field('Protocol').querySelectorAll('.segment')].map(s => [s.innerText, s.disabled])")
    assert [p for p, off in protos if not off] == ["SSH", "Telnet"], protos
    assert [p for p, off in protos if off] == ["RDP", "VNC", "Serial"], protos
    assert b.js("window.__segval('Protocol')") == "SSH"
    assert b.js("window.__segval('Credential')") == "Saved credential"
    assert b.js("document.activeElement?.closest('label')?.firstChild.textContent.trim()") == "Name", \
        "the keyboard is not in the first field"
    height = rect(b, ".modal.host-editor")[1]
    b.js("window.__tab('Advanced')")
    b.wait("!!window.__label('Connect through')?.offsetParent", "the Advanced tab")
    assert rect(b, ".modal.host-editor")[1] == height, "switching tabs moved the dialog"
    b.js("window.__tab('General')")
    b.shot("w12-1-host-editor.png")
    escape(b)
    b.wait("!document.querySelector('.modal')", "Esc to close the editor")
    print("1 the host editor: title, subtitle, tabs, segments, footer; Esc closes it")

    # A folder whose hosts sign in with Fixture, and a host in it.
    b.js("document.querySelector('.ws-head .plus').click()")
    b.dialog("New folder", "the folder editor")
    assert texts(b, ".modal-foot button") == ["Cancel", "Create folder"], texts(b, ".modal-foot button")
    b.js("window.__set('Name', 'Racks')")
    b.js("window.__seg('Credential', 'Saved credential')")
    b.wait("!!window.__label('Saved credential')", "the credential choice")
    b.js("window.__pick('Saved credential', 'Fixture')")
    b.save()
    b.wait("!document.querySelector('.modal')", "the folder saved")
    b.row_menu("Racks", "New host")
    b.dialog("New host", "the host editor in the folder")
    sub = b.js("window.__top().querySelector('.modal-subtitle').innerText")
    assert sub == "in Lab › Racks", sub
    card = b.wait("window.__top().querySelector('.inherit-card')?.innerText", "the inherited credential")
    assert card.startswith("Fixture") and "Racks" in card, card
    b.click(".inherit-card button", "Edit folder")
    b.wait(MODALS + " == 2", "folder settings over the editor")
    assert b.dialog_title() == "Racks", b.dialog_title()
    b.shot("w12-2-stacked.png")
    escape(b)
    b.wait(MODALS + " == 1", "Esc to close only folder settings")
    assert b.dialog_title() == "New host", b.dialog_title()
    b.cancel()
    b.wait("!document.querySelector('.modal')", "the editor closed")
    print("2 the inherited credential's card; Edit folder opens over the editor, Esc closes the top one")

    # Rename…, saved with Enter.
    b.row_menu("Racks", "Rename…")
    b.dialog("Rename folder", "the rename dialog")
    b.wait("document.activeElement?.value == 'Racks'", "the name in the field")
    b.js("(() => { const i = document.activeElement; i.value = 'Shelves';"
         " i.dispatchEvent(new Event('input', {bubbles: true})); })()")
    enter(b)
    b.wait("!document.querySelector('.modal')", "Enter to rename")
    b.wait("[...document.querySelectorAll('.folder-name')].some(n => n.innerText == 'Shelves')", "the folder renamed")
    print("3 Rename… with Enter")

    # The app's confirm dialog: Cancel keeps the folder, Delete deletes it.
    b.js("window.__autoconfirm = false")
    b.row_menu("Shelves", "Delete…")
    b.wait("!!document.querySelector('.modal.confirm')", "the confirm dialog")
    assert b.js("document.querySelector('.modal.confirm .modal-title').innerText") == "Delete folder?"
    assert "Shelves" in b.js("document.querySelector('.modal.confirm .confirm-body').innerText")
    buttons = b.js("[...document.querySelectorAll('.modal.confirm button')].map(x => [x.innerText, x.className])")
    assert [t for t, _ in buttons] == ["Cancel", "Delete"] and "danger-solid" in buttons[1][1], buttons
    assert rect(b, ".modal.confirm")[0] == 400, rect(b, ".modal.confirm")
    b.shot("w12-3-confirm.png")
    b.click(".modal.confirm button", "Cancel")
    b.wait("!document.querySelector('.modal.confirm')", "Cancel")
    assert b.js("[...document.querySelectorAll('.folder-name')].some(n => n.innerText == 'Shelves')"), "deleted anyway"
    b.row_menu("Shelves", "Delete…")
    b.wait("!!document.querySelector('.modal.confirm')", "the confirm dialog again")
    b.click(".modal.confirm button", "Delete")
    b.wait("![...document.querySelectorAll('.folder-name')].some(n => n.innerText == 'Shelves')", "the folder deleted")
    b.js("window.__autoconfirm = true")
    print("4 the app's confirm dialog: Cancel keeps, Delete deletes")

    # Saved credentials: the table, and the editor over it.
    b.js("document.querySelector('.side-foot .ghost').click()")
    b.dialog("Saved credentials")
    assert rect(b, ".modal.credentials")[0] == 760, rect(b, ".modal.credentials")
    heads = b.js("[...document.querySelectorAll('.cred-table th')].map(x => x.textContent)")
    assert heads == ["Name", "Username", "Signs in with", "Used by"], heads
    rows = b.js("[...document.querySelectorAll('.cred-row td:first-child')].map(x => x.innerText)")
    assert "Fixture" in rows, rows
    b.shot("w12-4-credentials.png")
    b.js("[...document.querySelectorAll('.cred-row')].find(r => r.cells[0].innerText == 'Fixture').click()")
    b.dialog("Edit credential", "the credential editor over the list")
    assert b.js(MODALS) == 2
    assert b.js("window.__top().querySelector('.modal-subtitle')?.innerText.startsWith('Used by:')")
    assert b.js("window.__segval('Signs in with')") == "Password"
    b.shot("w12-5-credential.png")
    escape(b)
    b.dialog("Saved credentials", "back to the list")
    b.click(".modal-foot button", "Done")
    b.wait("!document.querySelector('.modal')", "Done")
    print("5 the credentials' table; a row opens its editor over it")

    # Workspace settings.
    b.settings("Workspace settings…")
    b.dialog("Lab", "workspace settings")
    assert texts(b, ".modal-tab") == ["General", "Terminal", "Advanced", "Sync"], texts(b, ".modal-tab")
    assert b.js("window.__top().querySelector('.modal-subtitle').innerText") == "Workspace settings"
    assert b.js("window.__segval('Credential')"), "no credential choice"
    b.js("window.__tab('Sync')")
    b.wait("!!document.querySelector('.workspace-settings .sync-state')?.offsetParent", "the Sync tab")
    b.shot("w12-6-workspace.png")
    b.cancel()
    b.wait("!document.querySelector('.modal')", "closed")
    print("6 workspace settings: General, Terminal, Advanced, Sync")
    b.assert_clean("7")

with Browser(390, 844, mobile=True, scale=2) as b:
    b.open()
    b.sign_in()
    b.row_menu("modern", "Edit…")
    b.dialog("modern", "the host editor on a phone")
    w = rect(b, ".modal.host-editor")[0]
    assert w <= 390 - 16, w
    assert b.js("document.documentElement.scrollWidth") <= 390
    b.shot("w12-7-phone.png")
    b.cancel()
    b.wait("!document.querySelector('.modal')", "closed")
    print("8 a phone: the editor fits the screen")
    b.assert_clean("9")
