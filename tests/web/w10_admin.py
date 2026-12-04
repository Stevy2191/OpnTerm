# SPDX-License-Identifier: GPL-3.0-or-later
"""The admin area on the server's web page (phases 1c and 1d): only an admin sees
it; it reminds an admin without two-factor; an invite link made there
(token after `#`) creates an account on the page; the admin disables that
account and resets nothing it does not have; registration and the default
sign-in animation are saved; turning browser terminals off takes Connect
and Files away but keeps the hosts; a backup key (checked
against the master password in the tab), the logs, tunnels and the
server's version all show."""
import json
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import PASSWORD, URL, Browser  # noqa: E402

H1 = "document.querySelector('h1')?.innerText"
USER = "invited@example.com"
USER_PASSWORD = "invited person's master password"


def fill(b, selector, value, index=0):
    b.js("""(() => { const e = document.querySelectorAll(%s)[%d];
        e.value = %s; e.dispatchEvent(new Event('input', {bubbles: true})); })()"""
         % (json.dumps(selector), index, json.dumps(value)))


def settled(b):
    b.js("new Promise(r => setTimeout(r, 100))", await_promise=True)
    b.wait("document.querySelector('.admin')?.dataset.busy == 'false'", "the admin area to settle", 60)


def tab(b, name):
    b.click(".admin-tabs button", name)
    b.wait(f"document.querySelector('.admin-tabs .seg.current')?.innerText == {json.dumps(name)}", name)
    settled(b)


def checked(b, sel):
    return b.js(f"document.querySelector({json.dumps(sel)}).checked")


def toggle(b, sel):
    b.js(f"document.querySelector({json.dumps(sel)}).click()")
    settled(b)


with Browser(1200, 900) as b:
    b.call("Browser.grantPermissions", origin=URL,
           permissions=["clipboardReadWrite", "clipboardSanitizedWrite"])
    b.open()
    b.sign_in()
    b.settings("Server admin\u2026")
    b.wait(f"{H1} == 'Server admin'", "the admin area")
    assert "no two-factor" in b.js("document.querySelector('.banner.warn').innerText")
    b.wait("document.querySelectorAll('tr.user').length == 1", "the users")
    me = b.js("document.querySelector('tr.user').innerText")
    assert "admin@example.com" in me and "(you)" in me and "Admin" in me, me
    assert b.js("document.querySelector('tr.user .actions-cell').innerText.trim()") == "", \
        "actions on the admin's own account"
    b.shot("w10-1-users.png")
    print("1 the admin area: the two-factor reminder, the admin's own row without actions")

    tab(b, "Invites")
    b.js("document.querySelector('#create-invite').click()")
    web = b.wait("document.querySelector('#invite-web')?.value", "the invite link")
    app = b.js("document.querySelector('#invite-app').value")
    assert web.startswith(URL + "/#invite="), web
    assert app.startswith(URL + "/invite/"), app
    token = web.split("#invite=")[1]
    assert app.endswith(token)
    b.shot("w10-2-invite.png")
    print("2 invite links: page", web, "and app", app)

    # The invited person, on the page (signed out first).
    b.settings("Sign out")
    b.wait("!!document.querySelector('input[type=email]')", "the sign-in screen")
    b.call("Page.navigate", url=web)
    b.wait(f"({H1} || '').startsWith('Create')", "the invite's create screen")
    fill(b, "input[type=email]", USER)
    fill(b, "input[type=password]", USER_PASSWORD, 0)
    fill(b, "input[type=password]", USER_PASSWORD, 1)
    b.js("document.querySelector('form button[type=submit]').click()")
    b.wait(f"{H1} == 'Save your recovery key'", "the recovery key", 60)
    b.js("document.querySelector('label.check input').click()")
    b.click("button", "Continue")
    b.wait("!!document.querySelector('.side-foot .settings')", "the invited account's vault", 30)
    b.wait("!document.querySelector('.signin-anim')", "the animation to end")
    b.js("document.querySelector('.dialog button.secondary')?.click()")
    b.js("document.querySelector('.side-foot .settings').click()")
    items = b.wait("[...document.querySelectorAll('.menu .menu-item')].map(x => x.innerText)", "the Settings menu")
    assert "Lock" in items and "Server admin\u2026" not in items, items
    b.js("document.querySelector('.menu-backdrop').click()")
    print("3 the invite made an account; its Settings menu has no Server admin")

    b.settings("Sign out")
    b.wait("!!document.querySelector('input[type=email]')", "the sign-in screen")
    b.open()
    b.sign_in()
    b.settings("Server admin\u2026")
    b.wait("document.querySelectorAll('tr.user').length == 2", "both users")
    row = f"document.querySelector('tr.user[data-email=\"{USER}\"]')"
    assert b.js(f"{row}.querySelector('.totp').innerText") == "Off"
    assert b.js(f"[...{row}.querySelectorAll('button')].map(x => x.innerText).join()") == "Disable", \
        "Reset two-factor offered without two-factor"
    b.js("window.confirm = () => true")
    b.js(f"{row}.querySelector('button').click()")
    b.wait(f"{row}?.querySelector('.state').innerText == 'Disabled'", "the account disabled")
    b.shot("w10-3-disabled.png")
    print("4 the invited account disabled")

    tab(b, "Sign-in")
    assert not checked(b, "#registration-open")
    toggle(b, "#registration-open")
    assert checked(b, "#registration-open")
    b.js("""(() => { const s = document.querySelector('#default-animation');
        s.value = 'torn_open'; s.dispatchEvent(new Event('change', {bubbles: true})); })()""")
    settled(b)
    print("5 registration opened, default animation Torn open")

    tab(b, "Features")
    assert checked(b, "#browser-terminals"), "browser terminals off"
    assert b.js("document.querySelector('#sessions-stored').disabled"), "kept credentials without sessions"
    b.shot("w10-4-features.png")
    print("6 features: browser terminals on")

    tab(b, "Backups")
    b.wait("document.querySelector('#backup-key')?.innerText.includes('No backup key')", "the backup status")
    assert b.js("document.querySelector('#backup-now').disabled")
    fill(b, "#backup-password", "not the master password")
    b.js("document.querySelector('#backup-new-key').click()")
    err = b.wait("document.querySelector('.banner.err')?.innerText", "the wrong password", 60)
    print("7 a wrong master password:", err)
    fill(b, "#backup-password", PASSWORD)
    b.js("document.querySelector('#backup-new-key').click()")
    key = b.wait("document.querySelector('#backup-key-text')?.innerText", "the new backup key", 60)
    assert len(key) > 20, key
    b.wait("document.querySelector('#backup-key').innerText.startsWith('Backup key')", "the key's id")
    b.shot("w10-5-backup-key.png")
    print("8 a backup key made, shown once")

    tab(b, "Logs")
    b.wait("!!document.querySelector('table.relay-log') && !!document.querySelector('table.sessions-log')",
           "the logs")
    tab(b, "Tunnels")
    b.wait("document.querySelector('.admin-part p')?.innerText.includes('Publishing is off')", "tunnels")
    tab(b, "Server")
    v = b.wait("document.querySelector('#server-version')?.innerText", "the version")
    assert v.startswith("OpnTerm server "), v
    assert not checked(b, "#update-check")
    assert not b.js("!!document.querySelector('#update-status')")
    b.shot("w10-6-server.png")
    print("9 logs, tunnels and", v, "(update check off)")

    # Saved on the server: a fresh page shows them.
    b.call("Page.reload")
    b.wait("document.querySelector('#server-status')?.innerText.includes('Connected')", "the page again")
    b.sign_in()
    b.settings("Server admin\u2026")
    tab(b, "Sign-in")
    b.wait("document.querySelector('#default-animation')?.value == 'torn_open'", "the default kept")
    assert checked(b, "#registration-open")
    b.click(".admin-head button", "Done")
    b.wait("document.querySelectorAll('.host-row').length >= 6", "the hosts again")
    print("10 kept after reloading; back to the hosts")

    # Browser terminals off: hosts still show and open, Connect and Files go.
    CONNECT = "!!window.__row('modern')?.querySelector('.term-btn')"
    PICK = "window.__row('modern').click()"

    def menu_items():
        b.js("window.__context(window.__row('modern'))")
        items = b.wait("[...document.querySelectorAll('.menu .menu-item')].map(x => x.innerText)", "the host menu")
        b.js("document.querySelector('.menu-backdrop').click()")
        return items

    b.js(PICK)
    b.wait(CONNECT, "Connect with terminals on")
    assert "Open terminal" in menu_items()
    b.settings("Server admin\u2026")
    tab(b, "Features")
    toggle(b, "#browser-terminals")
    assert not checked(b, "#browser-terminals")
    b.click(".admin-head button", "Done")
    b.wait("document.querySelectorAll('.host-row').length >= 6", "the hosts")
    b.js(PICK)
    b.wait("!!document.querySelector('.terminals-off')", "the note that terminals are off")
    assert not b.js(CONNECT), "Connect while terminals are off"
    items = menu_items()
    assert "Edit\u2026" in items and "Open terminal" not in items and "Open files" not in items, items
    b.shot("w10-7-terminals-off.png")
    # Another browser (a fresh page) sees it too.
    b.call("Page.reload")
    b.wait("document.querySelector('#server-status')?.innerText.includes('Connected')", "the page again")
    b.sign_in()
    b.js(PICK)
    b.wait("!!document.querySelector('.terminals-off')", "the note after signing in again")
    b.settings("Server admin\u2026")
    tab(b, "Features")
    toggle(b, "#browser-terminals")
    b.click(".admin-head button", "Done")
    b.wait("document.querySelectorAll('.host-row').length >= 6", "the hosts")
    b.js(PICK)
    b.wait(CONNECT, "Connect again")
    print("11 browser terminals off: no Connect or Files, hosts still shown; on again")
    b.assert_clean("admin")
print("w10_admin passed")
