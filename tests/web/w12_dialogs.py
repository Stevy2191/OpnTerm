# SPDX-License-Identifier: GPL-3.0-or-later
"""Dialogs as in the apps (0.4.1, part 3): the host editor's title,
subtitle, tabs, segmented controls and footer; the inherited credential's
card and Edit folder opening folder settings over the editor, Esc closing
only the top one; Rename… with Enter; the app's confirm dialog instead of
the browser's (Cancel keeps the folder, Delete deletes it); the saved
credentials' table with the editor over it; and Settings (0.4.1, part 4):
the menu with the server's sections for an admin, rows with the control
on the right, the skin buttons, the interface and terminal sizes and the
lock time kept in this browser, Esc closing it, and on a phone."""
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
    return b.js("[...(window.__top() || document).querySelectorAll(%s)].map(x => x.innerText.trim())" % json.dumps(sel))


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
    assert texts(b, ".modal-tab") == ["Basics", "Look & features", "Terminal", "Connection", "Forwarding",
                                      "Monitoring", "Security"], texts(b, ".modal-tab")
    assert texts(b, ".modal-foot button") == ["Delete…", "Cancel", "Save"], texts(b, ".modal-foot button")
    assert rect(b, ".modal.host-editor")[0] == 900, rect(b, ".modal.host-editor")
    protos = b.js("[...window.__field('Protocol').querySelectorAll('.segment')].map(s => [s.innerText, s.disabled])")
    assert [p for p, off in protos if not off] == ["SSH", "Telnet", "PowerShell"], protos
    assert [p for p, off in protos if off] == ["RDP", "VNC", "Serial"], protos
    assert b.js("window.__segval('Protocol')") == "SSH"
    assert b.js("window.__segval('Sign in as')") == "Saved credential"
    assert b.js("document.activeElement?.closest('label')?.firstChild.textContent.trim()") == "Name", \
        "the keyboard is not in the first field"
    height = rect(b, ".modal.host-editor")[1]
    assert b.js("!!window.__label('Connect through')?.offsetParent"), "the jump host is not among the basics"
    b.js("window.__tab('Security')")
    b.wait("!window.__label('Connect through')?.offsetParent", "the Security section")
    assert rect(b, ".modal.host-editor")[1] == height, "switching sections moved the dialog"
    b.js("window.__tab('Basics')")
    b.shot("w12-1-host-editor.png")
    escape(b)
    b.wait("!document.querySelector('.modal')", "Esc to close the editor")
    print("1 the host editor: title, subtitle, section nav, segments, footer; Esc closes it")

    # A folder whose hosts sign in with Fixture, and a host in it.
    b.js("document.querySelector('.ws-head .plus').click()")
    b.dialog("New folder", "the folder editor")
    assert texts(b, ".modal-foot button") == ["Cancel", "Create folder"], texts(b, ".modal-foot button")
    b.js("window.__set('Name', 'Racks')")
    b.js("window.__seg('Sign in as', 'Saved credential')")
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

    # Credentials: the page (list and detail), and the editor over it.
    b.credentials()
    assert b.js("document.querySelector('.rail-btn[aria-label=\"Credentials\"]')?.classList.contains('current')") is not False
    filters = b.js("[...document.querySelectorAll('.cred-page .seg')].map(x => x.innerText.trim())")
    assert filters == ["All", "Passwords", "Keys", "Agent"], filters
    assert b.js("document.querySelector('.cred-search').placeholder") == "Search credentials"
    assert b.js("document.querySelector('.cred-foot').innerText") == "Synced to all your devices, encrypted. Your server can read them to connect for you."
    names = b.js("[...document.querySelectorAll('.cred-item .cred-name')].map(x => x.innerText)")
    assert "Fixture" in names, names
    b.js("[...document.querySelectorAll('.cred-item')].find(r => r.querySelector('.cred-name').innerText == 'Fixture').click()")
    b.wait("document.querySelector('#cred-title')?.innerText == 'Fixture'", "the detail")
    labels = b.js("[...document.querySelectorAll('.cred-rows dt')].map(x => x.innerText)")
    assert labels[:2] == ["Username", "Signs in with"], labels
    # The Passwords chip keeps it; Keys leaves it out.
    b.js("[...document.querySelectorAll('.cred-page .seg')].find(x => x.innerText.trim() == 'Keys').click()")
    b.wait("![...document.querySelectorAll('.cred-item .cred-name')].some(x => x.innerText == 'Fixture')",
           "the Keys filter")
    b.js("[...document.querySelectorAll('.cred-page .seg')].find(x => x.innerText.trim() == 'All').click()")
    b.wait("[...document.querySelectorAll('.cred-item .cred-name')].some(x => x.innerText == 'Fixture')",
           "All again")
    b.js("[...document.querySelectorAll('.cred-item')].find(r => r.querySelector('.cred-name').innerText == 'Fixture').click()")
    b.shot("w12-4-credentials.png")
    b.js("[...document.querySelectorAll('.cred-actions button')].find(x => x.innerText.trim() == 'Edit').click()")
    b.dialog("Edit credential", "the credential editor over the page")
    assert b.js(MODALS) == 1
    assert b.js("window.__top().querySelector('.modal-subtitle')?.innerText.startsWith('Used by:')")
    assert b.js("window.__segval('Signs in with')") == "Password"
    b.shot("w12-5-credential.png")
    escape(b)
    b.wait("!document.querySelector('.modal')", "the editor closed")
    print("5 the credentials page: filter, a row's detail; Edit opens its editor")

    # Settings: the gear menu's Settings… opens the page (page 5).
    b.open_settings("General")
    assert rect(b, ".settings-nav")[0] == 240, rect(b, ".settings-nav")
    groups = b.js("[...document.querySelectorAll('.settings-nav .settings-group')].map(x => x.textContent.trim())")
    assert groups == ["This device", "Synced", "Server \u00b7 admin"], groups
    nav = b.js("[...document.querySelectorAll('.settings-nav .settings-item')].map(x => x.textContent.trim())")
    assert nav == ["General", "Appearance", "Terminal", "Dashboard", "Workspaces", "Host defaults",
                   "Backups", "Security", "Users & invites", "Push notifications", "Activity & limits",
                   "Server & updates", "About"], nav
    assert b.js("!!document.querySelector('.settings-nav .settings-nav-warn')"), "the missing two-factor note"
    tag = b.js("document.querySelector('.settings-tag')?.innerText.trim()")
    assert tag == "This device only", tag
    labels = b.js("[...document.querySelectorAll('.settings-body .setting-label')].map(x => x.innerText)")
    assert labels[:3] == ["Plain wording", "Back up and restore", "Sign-in animation"], labels
    groups = b.js("[...document.querySelectorAll('.settings-body .settings-sub')].map(x => x.innerText)")
    assert [g.lower() for g in groups][:4] == ["wording", "your data", "signing in", "notifications"], groups
    # The control on the right of its label.
    lr = b.js("(() => { const r = document.querySelector('.setting-row');"
              " return [r.querySelector('.setting-text').getBoundingClientRect().right,"
              " r.querySelector('.setting-control').getBoundingClientRect().left]; })()")
    assert lr[0] <= lr[1], lr
    assert not b.js("!!document.querySelector('.modal-foot')"), "Settings is a page, not a dialog"
    b.open_settings("Security")
    assert b.js("document.querySelector('.settings-tag')?.innerText.trim()") == "Synced to all devices"
    assert "This device only" in b.js("document.querySelector('#lock-after').closest('.setting-row').innerText")
    b.js("(() => { const s = document.querySelector('#lock-after'); s.value = '30';"
         " s.dispatchEvent(new Event('change', {bubbles: true})); })()")
    assert b.js("localStorage.getItem('opnterm.lock-minutes')") == "30"
    b.shot("w12-6-settings.png")
    print("6 Settings: the grouped menu with the server's pages, tags, rows with the control on the right; the lock time kept")

    # Link a phone: the QR code for the Android app's Link a server.
    b.open_settings("Workspaces")
    b.wait("!!document.querySelector('#link-phone')", "Link a phone")
    b.js("document.querySelector('#link-phone').click()")
    b.wait("document.querySelector('#link-phone-qr')?.src.startsWith('data:image/svg+xml')", "the QR code")
    b.js("document.querySelector('#link-phone').click()")
    b.wait("!document.querySelector('#link-phone-qr')", "the code hidden")
    print("6b Link a phone shows and hides its QR code")

    # Appearance: skin buttons and the sizes.
    b.open_settings("Appearance")
    skins = b.js("[...document.querySelectorAll('.skin-choice')].map(x => x.innerText)")
    assert "Default Dark" in skins and "Cursed" in skins, skins
    b.js("document.querySelector('.skin-choice[data-skin=\"default-dark\"]').click()")
    b.wait("getComputedStyle(document.body).backgroundColor == 'rgb(28, 32, 38)'", "Default Dark")
    size = "parseFloat(getComputedStyle(document.body).fontSize)"
    assert b.js(size) == 13, b.js(size)
    b.js("(() => { const s = document.querySelector('#ui-size'); s.value = '16';"
         " s.dispatchEvent(new Event('change', {bubbles: true})); })()")
    b.wait(size + " == 16", "the interface size")
    # At the smallest and largest sizes the sidebar's rows keep the name,
    # type and buttons apart, and its footer shows Credentials whole (#81).
    fits = """(() => {
      const over = (a, b) => { const x = a.getBoundingClientRect(), y = b.getBoundingClientRect();
        return x.width && y.width && x.left < y.right && y.left < x.right && x.top < y.bottom && y.top < x.bottom; };
      const bad = [];
      for (const r of document.querySelectorAll('.host-row')) {
        const parts = [...r.querySelectorAll('.name, .proto, .addr, .card-btns')];
        parts.forEach((a, i) => parts.slice(i + 1).forEach(b => { if (over(a, b)) bad.push(a.className + '/' + b.className); }));
      }
      // On a phone the drawer's foot has Credentials; a wide window's rail has an icon.
      const g = document.querySelector('.side-foot .ghost');
      if (g && g.scrollWidth > g.clientWidth) bad.push('Credentials cut');
      return bad; })()"""
    for ui in ("10", "20"):
        b.js("(() => { const s = document.querySelector('#ui-size'); s.value = '%s';"
             " s.dispatchEvent(new Event('change', {bubbles: true})); })()" % ui)
        b.wait(size + " == " + ui, "the interface size " + ui)
        b.open_drawer()
        b.js("document.querySelector('.host-row').classList.add('selected')")
        assert b.js(fits) == [], (ui, b.js(fits))
        b.js("document.querySelector('.host-row').classList.remove('selected')")
    b.js("(() => { const s = document.querySelector('#ui-size'); s.value = '16';"
         " s.dispatchEvent(new Event('change', {bubbles: true})); })()")
    b.wait(size + " == 16", "the interface size")
    b.js("(() => { const s = document.querySelector('#terminal-size'); s.value = '18';"
         " s.dispatchEvent(new Event('change', {bubbles: true})); })()")
    assert b.js("localStorage.getItem('opnterm.terminal-size')") == "18"
    b.shot("w12-7-appearance.png")
    b.js("(() => { const s = document.querySelector('#ui-size'); s.value = '';"
         " s.dispatchEvent(new Event('change', {bubbles: true})); })()")
    b.wait(size + " == 13", "the default size again")
    print("7 Appearance: a skin button, the interface size (and back), the terminal size")

    # Host defaults and Workspaces (the conflicts); a server page.
    b.open_settings("Host defaults")
    assert texts(b, ".ws-defaults .modal-tab") == ["Basics", "Terminal", "Connection", "Forwarding", "Monitoring", "Security"]
    assert b.js("window.__segval('Sign in as')"), "no credential choice"
    assert b.js("document.querySelector('.settings-intro')?.innerText.startsWith('What every host in this workspace starts with.')")
    b.open_settings("Workspaces")
    assert b.js("document.querySelector('.conflicts-group')?.innerText.includes('No conflicts.')")
    b.admin("Server and updates")
    b.wait("document.querySelector('#server-version')?.innerText.startsWith('OpnTerm server')", "the version")
    print("8 Host defaults; Workspaces' conflicts; Server & updates")
    b.assert_clean("9")

with Browser(390, 844, mobile=True, scale=2) as b:
    b.open()
    b.sign_in()
    b.row_menu("modern", "Edit…")
    b.dialog("modern", "the host editor on a phone")
    w = rect(b, ".modal.host-editor")[0]
    assert w <= 390 - 16, w
    assert b.js("document.documentElement.scrollWidth") <= 390
    b.shot("w12-8-phone.png")
    b.cancel()
    b.wait("!document.querySelector('.modal')", "closed")
    b.open_settings("Workspaces")
    # The page fills the width (it is not a dialog with a margin).
    assert rect(b, ".settings-page")[0] <= 390, rect(b, ".settings-page")
    assert b.js("document.documentElement.scrollWidth") <= 390
    b.shot("w12-9-phone-settings.png")
    b.close_settings()
    print("10 a phone: the editor and Settings fit the screen")
    b.assert_clean("11")
