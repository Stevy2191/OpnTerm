# SPDX-License-Identifier: GPL-3.0-or-later
"""The host editor's sections, search and inheritance: "When the shell
exits" set to Keep the tab is saved and shown again when the editor is
reopened (and the button beside it takes it back); saving a host without
touching a setting writes no override of it; the search finds a setting
under its section."""
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import VISIBLE, Browser  # noqa: E402

HOST = "modern"
EXIT = "When the shell exits"


def edit(b, section="Terminal"):
    b.row_menu(HOST, "Edit…")
    b.dialog(HOST, "the host editor")
    b.js("window.__tab(%s)" % repr(section))
    b.wait("!!window.__top().querySelector('.he-row:not(.hidden)')", "the section's rows")


def closed(b, what):
    b.wait("!document.querySelector('.modal')", what)


def note(b, label):
    return b.js("window.__hrow(%r).querySelector('.he-note').innerText" % label)


with Browser(1400, 900) as b:
    b.open()
    b.sign_in()

    # Untouched: inherited, and saving writes no override.
    edit(b)
    assert b.js("window.__segval(%r)" % EXIT) == "Close the tab", b.js("window.__segval(%r)" % EXIT)
    assert note(b, EXIT).startswith("App default"), note(b, EXIT)
    b.save()
    closed(b, "the host saved untouched")
    edit(b)
    assert note(b, EXIT).startswith("App default"), "saving without a change wrote an override: " + note(b, EXIT)
    print("1 an untouched setting stays inherited after a save")

    # Keep the tab: saved, and shown again on reopening.
    b.js("window.__seg(%r, 'Keep the tab')" % EXIT)
    assert b.js("window.__segval(%r)" % EXIT) == "Keep the tab (Enter reconnects)"
    assert note(b, EXIT).startswith("Set on this host"), note(b, EXIT)
    b.save()
    closed(b, "the host saved with Keep the tab")
    edit(b)
    assert b.js("window.__segval(%r)" % EXIT) == "Keep the tab (Enter reconnects)", \
        b.js("window.__segval(%r)" % EXIT)
    assert note(b, EXIT).startswith("Set on this host"), note(b, EXIT)
    print("2 When the shell exits: Keep the tab is saved and shown again")

    # The button beside it takes it back.
    b.js("window.__hrow(%r).querySelector('.use-inherited').click()" % EXIT)
    assert b.js("window.__segval(%r)" % EXIT) == "Close the tab"
    b.save()
    closed(b, "the host saved with the setting inherited again")
    edit(b)
    assert note(b, EXIT).startswith("App default"), note(b, EXIT)
    b.cancel()
    closed(b, "the editor closed")
    print("3 the button beside it puts it back")

    # Search finds a setting under its section, whichever section is open.
    edit(b, "Connection")
    b.js("(() => { const i = window.__top().querySelector('.he-search'); i.value = 'reconnect';"
         " i.dispatchEvent(new Event('input', {bubbles: true})); })()")
    heads = b.js("[...window.__top().querySelectorAll('.he-head')].filter(h => h.offsetParent).map(h => h.innerText)")
    # The headings are set in capitals by the style, so innerText is too.
    assert [h.title() for h in heads] == ["Terminal"], heads
    names = b.js("[...window.__top().querySelectorAll('.he-row')].filter(r => r.offsetParent)"
                 ".map(r => r.querySelector('.he-name').innerText)")
    assert EXIT in names and "When the connection drops" in names, names
    b.js("(() => { const i = window.__top().querySelector('.he-search'); i.value = 'no such setting';"
         " i.dispatchEvent(new Event('input', {bubbles: true})); })()")
    assert "No settings match" in b.js("window.__top().querySelector('.he-none').innerText")
    b.cancel()
    closed(b, "the editor closed")
    print("4 search finds settings across sections, and says when none match")

    # The terminal follows it: with Keep the tab, a shell that exits leaves
    # the tab with a note, and Enter reconnects (the scrollback stays).
    edit(b)
    b.js("window.__seg(%r, 'Keep the tab')" % EXIT)
    b.save()
    closed(b, "the host saved with Keep the tab")
    b.js("window.__row(%s).querySelector('.term-btn').click()" % json.dumps(HOST))
    b.wait("document.querySelector('.dialog')?.innerText.includes('First connection') || "
           "%s[0]?.querySelector('.xterm-rows')?.innerText.includes('$')" % VISIBLE, "the host key question or the shell", 30)
    if b.js("!!document.querySelector('.dialog')"):
        b.click(".dialog button", "Trust and connect")
    b.wait("%s[0]?.querySelector('.xterm-rows')?.innerText.includes('$')" % VISIBLE, "the shell prompt", 30)
    b.type("echo before-$((6*7))")
    b.wait("%s[0]?.querySelector('.xterm-rows')?.innerText.includes('before-42')" % VISIBLE, "the first command")
    b.type("exit")
    b.wait("%s[0]?.querySelector('.xterm-rows')?.innerText.includes('Press Enter to reconnect')" % VISIBLE,
           "the kept tab's note", 20)
    assert b.js("document.querySelectorAll('.tab-close').length") >= 1, "the tab closed"
    b.type("")
    # The new shell takes a moment (more on a busy machine): type again
    # until it answers, so keys sent before its prompt are not the end of it.
    for attempt in range(6):
        time.sleep(3)
        b.type("echo after-$((6*8))")
        try:
            b.wait("%s[0]?.querySelector('.xterm-rows')?.innerText.includes('after-48')" % VISIBLE,
                   "the reconnected shell", 6)
            break
        except AssertionError:
            if attempt == 5:
                raise
    assert "before-42" in b.screen(), "the scrollback was lost on reconnect"
    assert "attached to" not in b.screen(), b.screen()
    print("5 Keep the tab: the exited shell stays, Enter reconnects, the scrollback is kept")

    # With Close the tab, a shell that exits cleanly takes its tab along,
    # also when the server runs it.
    b.open_drawer()
    edit(b)
    b.js("window.__seg(%r, 'Close the tab')" % EXIT)
    b.save()
    closed(b, "the host saved with Close the tab")
    screen = "%s[0]?.querySelector('.xterm-rows')?.innerText" % VISIBLE
    b.close_drawer()
    b.type("exit")
    b.wait("(%s.match(/Press Enter to reconnect/g) || []).length >= 1 && !%s.trim().endsWith('$')" % (screen, screen),
           "the shell exited again", 20)
    b.type("")
    b.wait("%s.trim().endsWith('$')" % screen, "the new shell's prompt", 30)
    b.type("exit 0")
    b.wait("document.querySelectorAll('.tab-close').length == 0", "the tab closed by itself", 20)
    print("6 Close the tab: a clean exit closes it")

    # The status bar asks for the host's figures every few seconds: once a
    # shell just exited, its session on the server is gone (404).
    b.assert_clean(7, expected=[lambda e: "404 (Not Found)" in e and "/server-sessions/running/" in e
                                and "/exec\"" in e])
