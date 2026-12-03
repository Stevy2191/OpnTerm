# SPDX-License-Identifier: GPL-3.0-or-later
"""Reading the vault (phase W2): a wrong password refused, the host list and
a host's details with no secret on the page, copying a password (and the
clipboard cleared on lock), search, nothing readable in the browser's cache,
locking and unlocking, signing out, and a reload asking to sign in again."""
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
ROWS = "[...document.querySelectorAll('.row')].map(r => r.innerText.split('\\n')[0])"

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

    b.js("[...document.querySelectorAll('.row.host')].find(r => r.querySelector('.name').innerText == 'modern').click()")
    dl = b.wait("document.querySelector('.details dl')?.innerText", "the details")
    assert "127.0.0.1" in dl and "2222" in dl and "Fixture" in dl, dl
    assert "Copy password" in b.js("[...document.querySelectorAll('.actions button')].map(x => x.innerText)")
    print("4 details:", dl.replace("\n", " | "))
    b.shot("w2-vault.png")

    b.click(".actions button", "Copy password")
    b.wait("document.querySelector('.note')?.innerText", "the copy note")
    assert b.js("navigator.clipboard.readText()", await_promise=True) == "opnterm"
    print("5 copied the password")

    b.js("""(() => { const s = document.querySelector('input[type=search]');
        s.value = 'telnet'; s.dispatchEvent(new Event('input', {bubbles: true})); })()""")
    b.wait("document.querySelectorAll('.row.host').length == 2", "the search result")
    print("6 search 'telnet':", b.js(ROWS))

    keys = b.js(CACHE % ("getAllKeys", "g.result"), await_promise=True)
    cached = b.js(CACHE % ("getAll", "JSON.stringify(g.result)"), await_promise=True) or ""
    assert keys, "nothing cached"
    leaked = [w for w in PLAIN if w in cached]
    assert not leaked, f"readable in the cache: {leaked}"
    print("7 cache keys:", keys, "| nothing readable in it")

    b.click("header button", "Lock")
    b.wait("document.querySelector('h1')?.innerText == 'Locked'", "the locked screen")
    assert "modern-key" not in b.js("document.body.innerText")
    assert b.js("navigator.clipboard.readText()", await_promise=True) == ""
    print("8 locked: host names gone, clipboard cleared")
    b.js("document.querySelector('input[type=password]').value = 'nope'; document.querySelector('form button[type=submit]').click()")
    print("9 a wrong unlock:", b.wait("document.querySelector('.banner.err')?.innerText", "the unlock error"))
    b.js("document.querySelector('input[type=password]').value = %s; document.querySelector('form button[type=submit]').click()"
         % json.dumps(PASSWORD))
    b.wait("document.querySelectorAll('.row.host').length >= 6", "the hosts after unlocking")
    print("10 unlocked")

    b.click("header button", "Sign out")
    b.wait("document.querySelector('h1')?.innerText == 'Sign in'", "signed out")
    time.sleep(0.3)
    left = b.js(CACHE % ("getAllKeys", "g.result"), await_promise=True) or []
    assert not left, f"left in the cache after signing out: {left}"
    print("11 signed out; the cache is empty")

    b.sign_in()
    b.call("Page.reload")
    b.wait("document.querySelector('h1')?.innerText == 'Sign in'", "the sign-in after a reload")
    print("12 a reload asks to sign in again")
    b.assert_clean("13", expected=["401 (Unauthorized)"])
