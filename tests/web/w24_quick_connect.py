# SPDX-License-Identifier: GPL-3.0-or-later
"""Quick connect (0.4.5): `user@host:port` typed in the host search
offers "Connect to ...", Enter opens a terminal on a host that is not
saved (the sign-in dialog has the user filled in), and the tab's menu has
Save as host..., which keeps it in the workspace under the same tab. A
plain word stays a search."""
import json
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import VISIBLE, Browser  # noqa: E402

ACTIVE = VISIBLE + "[0]"
TARGET = "opnterm@127.0.0.1:2222"


def search(b, text):
    b.js("""(() => { const i = document.querySelector('#host-search'); i.focus();
        i.value = %s; i.dispatchEvent(new Event('input', {bubbles: true})); })()""" % json.dumps(text))


def tab(name):
    return ("[...document.querySelectorAll('.tabstrip .tab')]"
            ".find(t => (t.querySelector('.tab-title')?.innerText || '').trim() == %s)" % json.dumps(name))


with Browser(1300, 800) as b:
    b.open()
    b.sign_in()
    print("1 signed in")

    search(b, "modern")
    b.wait("!!window.__row('modern')", "the search's match")
    assert not b.js("!!document.querySelector('.quick-connect')"), "a plain word offered quick connect"
    search(b, TARGET)
    offer = b.wait("document.querySelector('.quick-connect')?.innerText", "the quick connect offer")
    assert offer.endswith("Connect to " + TARGET), offer
    print("2 a plain word searches; an address offers:", offer.strip())

    b.js("document.querySelector('#host-search').dispatchEvent("
         "new KeyboardEvent('keydown', {key: 'Enter', bubbles: true}))")
    b.wait("document.querySelector('.dialog')?.innerText.includes('Sign in to')", "the sign-in dialog")
    user = b.js("document.querySelectorAll('.dialog input')[0].value")
    assert user == "opnterm", user
    b.js("""(() => { const i = document.querySelectorAll('.dialog input');
        i[1].value = 'opnterm'; document.querySelector('.dialog form').requestSubmit(); })()""")
    b.wait("document.querySelector('.dialog')?.innerText.includes('First connection') || "
           "(" + ACTIVE + "?.querySelector('.xterm-rows')?.innerText || '').includes('$')",
           "the host key or the prompt", 30)
    if b.js("!!document.querySelector('.dialog')"):
        b.click(".dialog button", "Trust and connect")
    b.wait(ACTIVE + "?.querySelector('.xterm-rows')?.innerText.includes('$')", "the prompt", 30)
    b.type("whoami")
    b.wait(ACTIVE + "?.querySelector('.xterm-rows')?.innerText.includes('opnterm\\n')", "whoami")
    assert b.js("document.querySelector('#host-search').value") == ""
    assert not b.js("[...document.querySelectorAll('.host-row .name')].some(n => n.innerText == %s)"
                    % json.dumps(TARGET)), "saved before it was asked"
    b.shot("w24-1-quick.png")
    print("3 Enter connects without saving a host; the user was filled in")

    b.js("window.__context(%s)" % tab(TARGET))
    items = b.wait("[...document.querySelectorAll('.menu .menu-item')].map(x => x.innerText)", "the tab menu")
    assert "Save as host…" in items, items
    b.js("window.__item('Save as host…')")
    b.wait("!!window.__top()?.querySelector('input')", "the host editor")
    assert b.js("window.__label('Name').querySelector('input').value") == TARGET
    b.save()
    b.wait("!document.querySelector('.modal')", "saved")
    b.wait("!!window.__row(%s)" % json.dumps(TARGET), "the saved host in the sidebar")
    b.js("window.__context(%s)" % tab(TARGET))
    items = b.wait("[...document.querySelectorAll('.menu .menu-item')].map(x => x.innerText)", "the tab menu")
    assert "Save as host…" not in items, items
    b.js("document.querySelector('.menu-backdrop').click()")
    b.type("echo still-$((2+3))")
    b.wait(ACTIVE + "?.querySelector('.xterm-rows')?.innerText.includes('still-5')", "the same tab")
    print("4 Save as host keeps it, and the tab goes on")

    b.sync_now()
    b.assert_clean("5")
print("w24_quick_connect passed")
