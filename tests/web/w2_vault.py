# SPDX-License-Identifier: GPL-3.0-or-later
"""Reading the vault (phase W2): a wrong password refused, the host list in
the sidebar and a host's menu and editor with no secret on the page, copying
a password (and the clipboard cleared on lock), search, nothing readable in
the browser's cache, locking and unlocking, signing out, a reload keeping the
session but locked (#77), and after signing out a reload asking to sign in."""
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import PASSWORD, URL, Browser  # noqa: E402

CACHE = """new Promise(r => { const q = indexedDB.open('opnterm-web');
    q.onsuccess = () => { const g = q.result.transaction('cache').objectStore('cache').%s();
    g.onsuccess = () => r(%s); }; q.onerror = () => r(null); })"""
PLAIN = ["opnterm", "Fixture", "modern-key", "telnet-direct", "127.0.0.1", "PRIVATE KEY"]
ROWS = "[...document.querySelectorAll('.host-row .name')].map(r => r.innerText)"

with Browser(1100, 700) as b:
    b.call("Browser.grantPermissions", origin=URL,
           permissions=["clipboardReadWrite", "clipboardSanitizedWrite"])
    b.open()
    print("1 sign-in page:", b.js("document.querySelector('#server-status').innerText"))

    b.sign_in("not the master password", wait=False)
    err = b.wait("document.querySelector('.banner.err')?.innerText", "the error")
    assert b.js("document.querySelector('input[type=password]').value") == ""
    print("2 a wrong password:", err)

    b.sign_in()
    names = b.js(ROWS)
    assert {"modern", "modern-key", "kbd-only", "telnet-direct", "telnet-via", "tmux-box"} <= set(names), names
    print("3 hosts:", names)

    b.js("window.__row('modern').click()")
    b.js("window.__context(window.__row('modern'))")
    items = b.wait("[...document.querySelectorAll('.menu .menu-item')].map(x => x.innerText)", "the menu")
    assert {"Open terminal", "Open files", "Edit\u2026", "Copy address", "Copy password"} <= set(items), items
    b.js("window.__item('Edit\u2026')")
    b.wait("!!window.__label('Address')", "the host editor")
    fields = b.js("[window.__label('Address').querySelector('input').value, window.__label('Port').querySelector('input').value, window.__top().innerText]")
    assert fields[0] == "127.0.0.1" and fields[1] == "2222" and "Fixture" in fields[2], fields
    print("4 menu:", items, "| editor:", fields[:2])
    b.shot("w2-vault.png")
    b.cancel()
    b.wait("!document.querySelector('.modal')", "the editor closed")

    b.row_menu("modern", "Copy password")
    b.wait("document.querySelector('.statusbar .status-item.ok')?.innerText", "the copy note")
    assert b.js("navigator.clipboard.readText()", await_promise=True) == "opnterm"
    print("5 copied the password")

    b.js("""(() => { const s = document.querySelector('#host-search');
        s.value = 'telnet'; s.dispatchEvent(new Event('input', {bubbles: true})); })()""")
    b.wait("document.querySelectorAll('.host-row').length == 2", "the search result")
    print("6 search 'telnet':", b.js(ROWS))

    keys = b.js(CACHE % ("getAllKeys", "g.result"), await_promise=True)
    cached = b.js(CACHE % ("getAll", "JSON.stringify(g.result)"), await_promise=True) or ""
    assert keys, "nothing cached"
    leaked = [w for w in PLAIN if w in cached]
    assert not leaked, f"readable in the cache: {leaked}"
    print("7 cache keys:", keys, "| nothing readable in it")

    b.settings("Lock")
    b.wait("document.querySelector('h1')?.innerText == 'Locked'", "the locked screen")
    assert "modern-key" not in b.js("document.body.innerText")
    assert b.js("navigator.clipboard.readText()", await_promise=True) == ""
    print("8 locked: host names gone, clipboard cleared")
    b.js("document.querySelector('input[type=password]').value = 'nope'; document.querySelector('form button[type=submit]').click()")
    print("9 a wrong unlock:", b.wait("document.querySelector('.banner.err')?.innerText", "the unlock error"))
    b.js("document.querySelector('input[type=password]').value = %s; document.querySelector('form button[type=submit]').click()"
         % json.dumps(PASSWORD))
    b.wait("document.querySelectorAll('.host-row').length >= 6", "the hosts after unlocking")
    print("10 unlocked")

    b.settings("Sign out")
    b.wait("document.querySelector('h1')?.innerText == 'Sign in'", "signed out")
    time.sleep(0.3)
    left = b.js(CACHE % ("getAllKeys", "g.result"), await_promise=True) or []
    # The server's public key stays pinned (as the apps keep it), so that
    # another key at the next sign-in is noticed.
    left = [k for k in left if not k.startswith("sessions-key:")]
    assert not left, f"left in the cache after signing out: {left}"
    print("11 signed out; the cache is empty")

    b.sign_in()
    # A reload keeps the session (#77): locked, the master password opens
    # it again, with no email and no two-factor code.
    b.call("Page.reload")
    b.wait("document.querySelector('h1')?.innerText == 'Locked'", "the lock screen after a reload", 30)
    assert "modern-key" not in b.js("document.body.innerText")
    assert not b.js("!!document.querySelector('input[autocomplete=username]')")
    b.js("document.querySelector('input[type=password]').value = %s; document.querySelector('form button[type=submit]').click()"
         % json.dumps(PASSWORD))
    b.wait("document.querySelectorAll('.host-row').length >= 6", "the hosts after unlocking")
    print("12 a reload keeps the session: locked, then unlocked with the master password")

    # Signed out, a reload asks to sign in (the cookie went with the session).
    b.settings("Sign out")
    b.wait("document.querySelector('h1')?.innerText == 'Sign in'", "signed out")
    b.call("Page.reload")
    b.wait("document.querySelector('h1')?.innerText == 'Sign in'"
           " && !document.querySelector('form button[type=submit]').disabled", "the sign-in after a reload")
    time.sleep(1)
    assert b.js("document.querySelector('h1')?.innerText") == "Sign in"
    print("13 signed out, a reload asks to sign in again")
    b.assert_clean("14", expected=["401 (Unauthorized)"])
