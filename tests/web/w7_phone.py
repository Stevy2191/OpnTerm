# SPDX-License-Identifier: GPL-3.0-or-later
"""Phones and the installable app (phase W7): the manifest with nothing
stopping installation, no sideways scrolling, the extra-keys row (a one-shot
Ctrl, a held Ctrl, arrows, symbols) with the keyboard kept on the terminal,
one terminal at a time with every tab in the title bar (the current one
scrolled into view, Snippets as its glyph), the sidebar as a drawer, the snippets sheet, and the row gone again on a wide window."""
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import VISIBLE, Browser  # noqa: E402

PHONE_JS = r"""
// Taps a key of the visible terminal's extra-keys row.
window.__key = (label) => {
  const v = [...document.querySelectorAll('.tabview:not(.hidden)')][0];
  const b = [...v.querySelectorAll('.extra-keys .key')].find(k => k.innerText === label);
  if (!b) throw new Error('no key ' + label);
  b.dispatchEvent(new PointerEvent('pointerdown', {bubbles: true, cancelable: true}));
  b.click();
};
"""
ROW = VISIBLE + "[0].querySelector('.extra-keys')"
TABS = "[...document.querySelectorAll('.tabstrip .tab:not(.page-tab)')]"
DRAWER = "!document.querySelector('.sidebar').classList.contains('hidden')"


def splits(b):
    """The Split entries in a tab's right-click menu."""
    b.js("window.__context(document.querySelector('.tabstrip .tab:not(.page-tab)'))")
    items = b.wait("[...document.querySelectorAll('.menu .menu-item')].map(x => x.innerText)", "the tab menu")
    b.js("document.querySelector('.menu-backdrop').click()")
    return [i for i in items if i.startswith("Split")]

with Browser(390, 844, mobile=True, scale=3) as b:
    b.call("Page.addScriptToEvaluateOnNewDocument", source=PHONE_JS)
    b.open()
    time.sleep(0.5)
    manifest = b.call("Page.getAppManifest")
    assert not manifest.get("errors"), manifest.get("errors")
    blockers = [e["errorId"] for e in b.call("Page.getInstallabilityErrors")["installabilityErrors"]]
    assert not blockers, blockers
    theme = b.js("document.querySelector('meta[name=theme-color]').content")
    print("1 the app can be installed; theme colour", theme)

    b.sign_in()
    assert b.js("document.documentElement.scrollWidth") <= 390
    assert not b.js(DRAWER), "the sidebar is open on a phone"
    print("2 signed in; nothing wider than the phone; the sidebar closed")

    def connect(name):
        # The title bar's sidebar button opens the drawer; opening a host
        # closes it again (a long press is a right-click on a phone).
        b.js("document.querySelector('.show-side').click()")
        b.wait(DRAWER + " && !!document.querySelector('.side-backdrop')", "the drawer")
        b.row_menu(name, "Open terminal")
        b.wait("!(" + DRAWER + ")", "the drawer closed")

    def focus_type(text):
        b.js(VISIBLE + "[0].querySelector('textarea').focus()")
        b.call("Input.insertText", text=text)

    lit = lambda cls: b.js(ROW + "?.querySelector('.key.%s')?.innerText || ''" % cls)

    connect("modern")
    b.wait("document.querySelector('.dialog')?.innerText.includes('First connection')", "the host key")
    b.click(".dialog button", "Trust and connect")
    b.wait("window.__screen(0).includes('$')", "the prompt", 30)
    labels = b.js("[..." + ROW + ".querySelectorAll('.key')].map(k => k.innerText)")
    assert labels[:4] == ["Esc", "Ctrl", "Alt", "Tab"] and "PgDn" in labels, labels
    assert splits(b) == [], "splits offered on a phone"
    print("3 extra keys:", " ".join(labels))

    b.type("sleep 30; echo slept-through")
    time.sleep(0.5)
    b.js("window.__key('Ctrl')")
    assert lit("on") == "Ctrl"
    focus_type("c")
    b.wait("window.__screen(0).includes('^C')", "Ctrl-C", 10)
    assert lit("on") == "", "Ctrl stayed on after one key"
    assert b.js("document.activeElement?.classList.contains('xterm-helper-textarea')"), "the keyboard left the terminal"
    print("4 a one-shot Ctrl: Ctrl-C interrupted sleep, then Ctrl went off")

    b.type("echo first-$((2+3))")
    b.wait("window.__screen(0).includes('first-5')", "the first command")
    b.js("window.__key('↑')")
    time.sleep(0.4)
    b.js("window.__key('Ctrl')")
    focus_type("a")
    b.type(": ; ")
    b.wait("window.__screen(0).includes('$ : ; echo first') && window.__screen(0).split('first-5').length >= 3",
           "the recalled command", 10)
    print("5 the up arrow recalled the last command; Ctrl-a went to its start")

    b.js("window.__key('Ctrl')")
    b.js("window.__key('Ctrl')")
    assert lit("held") == "Ctrl"
    b.js("window.__key('Ctrl')")
    assert lit("on") == "" and lit("held") == ""
    print("6 Ctrl held by a second tap, off with a third")

    b.type("echo ab", enter=False)
    for k in ["|", "~", "/", "-", ":"]:
        b.js("window.__key(%s)" % json.dumps(k))
    b.type("")
    b.wait("window.__screen(0).includes('ab|~/-:')", "the symbols", 10)
    print("7 symbol keys typed")

    connect("modern-key")
    b.wait(TABS + ".length == 2 && window.__screen(0).includes('$')", "the second session", 30)
    assert b.js(VISIBLE + ".length") == 1
    assert b.js("document.documentElement.scrollWidth") <= 390
    # The current tab scrolled into view; Snippets only its glyph.
    b.wait("(() => { const n = document.querySelector('.tabstrip').getBoundingClientRect();"
           " const t = document.querySelector('.tabstrip .tab.current').getBoundingClientRect();"
           " return t.left >= n.left - 1 && t.right <= n.right + 1; })()", "the current tab in view")
    assert b.js("getComputedStyle(document.querySelector('.snippets-toggle .snippets-label')).display") == "none"
    assert b.js("document.querySelector('.snippets-toggle').getAttribute('aria-label')") == "Snippets"
    print("8 two sessions: the title bar lists both, the current one in view, one terminal shows")
    b.shot("w7-phone.png")

    b.js("document.querySelector('.snippets-toggle').click()")
    b.wait("!!document.querySelector('aside.snippets')", "the snippets sheet")
    r = b.js("document.querySelector('aside.snippets').getBoundingClientRect().toJSON()")
    assert r["left"] <= 8 and r["width"] >= 370 and r["bottom"] > 800, r
    b.js("document.querySelector('.snippets-toggle').click()")
    print("9 snippets open as a sheet across the screen")

    b.call("Emulation.setDeviceMetricsOverride", width=1200, height=844, deviceScaleFactor=1, mobile=False)
    b.wait("document.querySelectorAll('.extra-keys').length == 0", "the row gone")
    assert splits(b) == ["Split right", "Split down"], splits(b)
    print("10 a wide window: no extra keys, splits back")

    b.call("Emulation.setDeviceMetricsOverride", width=390, height=844, deviceScaleFactor=3, mobile=True)
    b.js("document.querySelector('.page-tab').click()")
    b.wait("!!document.querySelector('.show-side')", "the sidebar button back on a phone")
    b.js("document.querySelector('.show-side').click()")
    b.wait(DRAWER, "the drawer")
    time.sleep(0.4)
    assert b.js("document.documentElement.scrollWidth") <= 390
    b.shot("w7-hosts.png")
    b.js("document.querySelector('.side-backdrop').click()")
    b.wait("!(" + DRAWER + ")", "the drawer closed by a tap beside it")
    print("11 the host list fits the phone; a tap beside the drawer closes it")
    b.assert_clean("12")
