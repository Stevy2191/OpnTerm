# SPDX-License-Identifier: GPL-3.0-or-later
"""Command history (#105) on the web page: a command typed in an SSH
terminal shows in the History list beside the terminals and runs again
from there; nothing typed with echo off (or at a password prompt) is kept,
nor a line starting with a space; Add to snippets opens the snippet editor
filled in; the list is still there after a reload (kept sealed in the
browser); Clear empties the host's list; turning "Keep command history" off
clears it and stops recording."""
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import VISIBLE, Browser  # noqa: E402

ACTIVE = VISIBLE + "[0]"
HIST = ("[...document.querySelectorAll('aside.snippets .hist-row .hist-cmd')]"
        ".map(e => e.innerText)")


def wait_screen(b, text, what, timeout=25):
    b.wait(ACTIVE + "?.querySelector('.xterm-rows')?.innerText.includes(%s)" % json.dumps(text),
           what, timeout)


def connect(b, first):
    b.js("window.__row('modern').querySelector('.term-btn').click()")
    if first:
        b.wait("document.querySelector('.dialog')?.innerText", "the host key question")
        b.click(".dialog button", "Trust and connect")
    wait_screen(b, "$", "the shell prompt")


def show_history(b):
    if not b.js("!!document.querySelector('aside.snippets')"):
        b.js("document.querySelector('.snippets-toggle').click()")
    b.wait("!!document.querySelector('#panel-history')", "the panel's History tab")
    b.js("document.querySelector('#panel-history').click()")
    b.wait("!!document.querySelector('aside.snippets .history').parentElement.querySelector('.commands-search')", "the History list")


def kept(b):
    return b.js(HIST)


def wait_kept(b, cmd, what):
    b.wait(HIST + ".includes(%s)" % json.dumps(cmd), what)


def row(b, cmd, how=""):
    """Clicks the History row of `cmd` (how: '', 'ctrl', 'dbl')."""
    b.js("""(() => {
      const r = [...document.querySelectorAll('aside.snippets .hist-row')]
          .find(r => r.querySelector('.hist-cmd').innerText === %s);
      if (!r) throw new Error('no row');
      const how = %s;
      r.dispatchEvent(new MouseEvent(how === 'dbl' ? 'dblclick' : 'click',
          {bubbles: true, ctrlKey: how === 'ctrl'}));
    })()""" % (json.dumps(cmd), json.dumps(how)))


def button(b, text):
    b.js("[...document.querySelectorAll('aside.snippets .hist-actions button')]"
         ".find(x => x.innerText.trim().startsWith(%s)).click()" % json.dumps(text))


with Browser(1400, 900) as b:
    b.open()
    b.sign_in()
    print("1 signed in")
    connect(b, True)
    show_history(b)
    assert kept(b) == [], kept(b)

    b.type("echo hist-$((40+2))")
    wait_screen(b, "hist-42", "the command's output")
    wait_kept(b, "echo hist-$((40+2))", "the command in History")
    print("2 a typed command is kept")

    count = lambda: b.js(ACTIVE + ".querySelector('.xterm-rows').innerText.split('\\n')"
                         ".filter(l => l.trim() == 'hist-42').length")
    assert count() == 1, count()
    row(b, "echo hist-$((40+2))", "dbl")
    b.wait("(" + ACTIVE + ".querySelector('.xterm-rows').innerText.split('\\n')"
           ".filter(l => l.trim() == 'hist-42').length) == 2", "the command run again")
    # Run with the row chosen: a third time.
    row(b, "echo hist-$((40+2))")
    button(b, "Run")
    b.wait("(" + ACTIVE + ".querySelector('.xterm-rows').innerText.split('\\n')"
           ".filter(l => l.trim() == 'hist-42').length) == 3", "Run")
    assert kept(b).count("echo hist-$((40+2))") == 1, kept(b)
    print("3 run again from History (double-click and Run); still one row")

    # Echo off without a telling prompt, then other output: not kept.
    b.type("read -s x; echo got-it")
    time.sleep(0.6)
    b.type("hidden-thing")
    wait_screen(b, "got-it", "read to finish")
    # A password prompt (echo off).
    b.type('read -s -p "Password: " y; echo done-pw')
    time.sleep(0.6)
    b.type("secret-pw")
    wait_screen(b, "done-pw", "the password read")
    # A leading space.
    b.type(" echo spaced-out")
    wait_screen(b, "spaced-out", "the spaced command")
    b.type("echo after-all")
    wait_kept(b, "echo after-all", "the next command")
    k = kept(b)
    assert not any("hidden-thing" in c or "secret-pw" in c or "spaced-out" in c for c in k), k
    assert k[0] == "echo after-all", k
    print("4 nothing typed with echo off, at a password prompt or after a space is kept:", k[:3])

    # Search.
    b.js("(() => { const i = document.querySelector('aside.snippets .commands-search');"
         "i.value = 'hist-'; i.dispatchEvent(new Event('input', {bubbles: true})); })()")
    b.wait(HIST + ".length == 1", "the search")
    b.js("(() => { const i = document.querySelector('aside.snippets .commands-search');"
         "i.value = ''; i.dispatchEvent(new Event('input', {bubbles: true})); })()")

    # Two rows to a snippet, in the order they were run.
    row(b, "echo after-all")
    row(b, "echo hist-$((40+2))", "ctrl")
    button(b, "Add to snippets")
    b.dialog("New snippet", "the snippet editor")
    name = b.js("window.__label('Name').querySelector('input').value")
    body = b.js("window.__label('Commands').querySelector('input,textarea').value")
    assert name == "echo hist-$((40+2))", name
    assert body == "echo hist-$((40+2))\necho after-all", body
    chips = b.js("[...window.__top().querySelectorAll('.chip')].map(c => c.innerText)")
    assert any(c.startswith("modern") for c in chips), chips
    b.cancel()
    b.wait("!document.querySelector('.modal')", "the editor to close")
    print("5 Add to snippets: the editor filled in, for this host")

    # Kept after a reload (sealed in the browser), after its write.
    time.sleep(3)
    b.open()
    b.sign_in()
    connect(b, False)
    show_history(b)
    wait_kept(b, "echo after-all", "the history after a reload")
    print("6 still there after a reload")

    button(b, "Clear")
    b.wait(HIST + ".length == 0", "Clear")
    b.type("echo again-one")
    wait_kept(b, "echo again-one", "a new command")

    b.open_settings("Terminal")
    assert b.js("document.querySelector('#keep-history').checked")
    b.js("document.querySelector('#keep-history').click()")
    b.close_settings()
    b.js("document.querySelector('.tabstrip .tab:not(.page-tab) .tab-name').click()")
    b.wait(HIST + ".length == 0", "the history cleared")
    b.type("echo not-kept")
    wait_screen(b, "not-kept", "the command")
    time.sleep(1)
    assert kept(b) == [], kept(b)
    print("7 Clear, and Keep command history off clears it and stops recording")

    b.assert_clean(8)
