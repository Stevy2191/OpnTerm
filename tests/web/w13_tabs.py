# SPDX-License-Identifier: GPL-3.0-or-later
"""Tabs and panes as in the apps (0.4.1, part 5): the Dashboard tab first
and always there, a host's Metrics in a tab of its own (one per host, with
a close button), the app's shortcuts (Ctrl+Shift+[ and ] between tabs, D
and E to split, 0 for the Dashboard, B for the sidebar, comma for Settings,
Ctrl+Alt+S for the snippets) not typed into the terminal, the terminal's
line height, and the snippets panel's look."""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import VISIBLE, Browser  # noqa: E402

METRICS = "[...document.querySelectorAll('.tabstrip .metrics-tab')]"
SESSIONS = "[...document.querySelectorAll('.tabstrip .tab:not(.page-tab):not(.metrics-tab)')]"
PAGE_SHOWN = "document.querySelector('.sessions').classList.contains('hidden')"

CTRL, SHIFT, ALT = 2, 8, 1


def keys(b, code, key, mods=CTRL | SHIFT, vk=0):
    for t in ("keyDown", "keyUp"):
        b.call("Input.dispatchKeyEvent", type=t, key=key, code=code, modifiers=mods,
               windowsVirtualKeyCode=vk, nativeVirtualKeyCode=vk)


with Browser(1500, 900) as b:
    b.open()
    b.sign_in()
    assert b.js("document.querySelector('.page-tab').classList.contains('current')")
    assert b.js("document.querySelector('.page-tab').innerText.trim()") == "Dashboard"

    # Metrics: a tab per host, opened once; closing the shown one shows the Dashboard.
    b.row_menu("modern", "Open metrics")
    b.wait(METRICS + ".length == 1 && " + METRICS + "[0].classList.contains('current')", "the Metrics tab")
    assert not b.js("document.querySelector('.page-tab').classList.contains('current')")
    assert b.js(METRICS + "[0].innerText").startswith("modern")
    b.row_menu("modern-key", "Open metrics")
    b.wait(METRICS + ".length == 2", "a second Metrics tab")
    b.row_menu("modern", "Open metrics")
    b.wait(METRICS + "[0].classList.contains('current')", "the first one again")
    assert b.js(METRICS + ".length") == 2, "opened twice"
    b.js(METRICS + "[0].querySelector('.tab-close').click()")
    b.wait(METRICS + ".length == 1", "the Metrics tab closed")
    b.js(METRICS + "[0].querySelector('.tab-name').click()")
    b.wait(METRICS + "[0].classList.contains('current')", "modern-key's Metrics")
    b.js(METRICS + "[0].querySelector('.tab-close').click()")
    b.wait(METRICS + ".length == 0 && document.querySelector('.page-tab').classList.contains('current')"
           " && !!document.querySelector('.dashboard-page')", "the Dashboard after closing the shown tab")
    b.row_menu("modern", "Open metrics")
    b.wait(METRICS + ".length == 1", "Metrics again")
    b.shot("w13-1-metrics-tab.png")
    print("1 Metrics in a tab per host, opened once; closing the shown one shows the Dashboard")

    # A terminal, then the shortcuts.
    b.js("window.__row('modern').querySelector('.term-btn').click()")
    b.wait("document.querySelector('.dialog')?.innerText.includes('First connection')", "the host key")
    b.click(".dialog button", "Trust and connect")
    b.wait("window.__screen(0).includes('$')", "the prompt", 30)
    keys(b, "BracketLeft", "{")
    b.wait(METRICS + "[0].classList.contains('current') && " + PAGE_SHOWN, "Ctrl+Shift+[ to the Metrics tab")
    keys(b, "BracketLeft", "{")
    b.wait("document.querySelector('.page-tab').classList.contains('current')", "Ctrl+Shift+[ to the Dashboard")
    keys(b, "BracketLeft", "{")
    b.wait(SESSIONS + "[0]?.classList.contains('current') && !" + PAGE_SHOWN, "round to the terminal")
    keys(b, "BracketRight", "}")
    b.wait("document.querySelector('.page-tab').classList.contains('current')", "Ctrl+Shift+] round to the Dashboard")
    keys(b, "BracketRight", "}")
    keys(b, "BracketRight", "}")
    b.wait(SESSIONS + "[0]?.classList.contains('current')", "Ctrl+Shift+] back to the terminal")
    print("2 Ctrl+Shift+[ and ] go round the tabs")

    keys(b, "KeyD", "D", vk=68)
    b.wait(VISIBLE + ".length == 2 && window.__screen(1).includes('$')", "Ctrl+Shift+D: a pane on the right", 60)
    keys(b, "KeyE", "E", vk=69)
    b.wait(VISIBLE + ".length == 3 && window.__screen(2).includes('$')", "Ctrl+Shift+E: a pane below", 60)
    r = b.js(VISIBLE + ".map(e => { const r = e.getBoundingClientRect(); return [r.x, r.y]; })")
    assert r[0][0] < r[1][0] and r[1][0] == r[2][0] and r[1][1] < r[2][1], r
    # Not typed into the shell: Ctrl+D would have ended it.
    assert "logout" not in b.screen(0) and "logout" not in b.screen(1), b.screen(0)
    # Typed again if the keys went nowhere while the new pane took focus.
    for attempt in range(3):
        b.type("echo still-here")
        try:
            b.wait("[0, 1, 2].some(i => window.__screen(i).includes('still-here'))", "the shell still there", 8)
            break
        except AssertionError:
            if attempt == 2:
                raise
    print("3 Ctrl+Shift+D and E split, and the shells did not get Ctrl+D")

    # The app's line height (whole pixels) and padding.
    row = b.js("(() => { const r = document.querySelector('.tabview:not(.hidden) .xterm-rows > div');"
               " return r.getBoundingClientRect().height; })()")
    assert row == round(13 * 1.65), row
    pad = b.js("getComputedStyle(document.querySelector('.tabview:not(.hidden) .term')).padding")
    assert pad == "14px 18px", pad
    # xterm.js fits the rows inside the padding, not over it.
    fit = b.js("(() => { const t = document.querySelector('.tabview:not(.hidden) .term').getBoundingClientRect();"
               " const x = document.querySelector('.tabview:not(.hidden) .xterm-screen').getBoundingClientRect();"
               " return [t.bottom - x.bottom, t.right - x.right]; })()")
    assert fit[0] >= 14 and fit[1] >= 0, fit
    print("4 terminal rows %.1f px (line height 1.65), padding %s" % (row, pad))

    keys(b, "Digit0", ")", vk=48)
    b.wait(PAGE_SHOWN + " && !!document.querySelector('.dashboard-page')", "Ctrl+Shift+0: the Dashboard")
    # The host drawer starts closed (a terminal opened since closed it too).
    assert b.js("document.querySelector('.sidebar').classList.contains('hidden')"), "the drawer open"
    keys(b, "KeyB", "B", vk=66)
    b.wait("!document.querySelector('.sidebar').classList.contains('hidden')", "Ctrl+Shift+B: the drawer open")
    keys(b, "KeyB", "B", vk=66)
    b.wait("document.querySelector('.sidebar').classList.contains('hidden')", "the drawer closed again")
    keys(b, "Comma", "<", vk=188)
    b.wait("!!document.querySelector('.settings-page')", "Ctrl+Shift+comma: Settings")
    b.close_settings()
    print("5 Ctrl+Shift+0, B and comma")

    # The snippets panel, as the app's.
    keys(b, "KeyS", "s", mods=CTRL | ALT, vk=83)
    b.wait("!!document.querySelector('aside.snippets')", "Ctrl+Alt+S: the snippets")
    w = b.js("document.querySelector('aside.snippets').getBoundingClientRect().width")
    assert w == 280, w
    tabs = b.js("[...document.querySelectorAll('aside.snippets .panel-tabs .segment')].map(s => s.innerText)")
    assert tabs == ["Snippets", "Scripts", "History"], tabs
    segs = b.js("[...document.querySelectorAll('aside.snippets .send-to .segment')].map(s => s.innerText)")
    assert segs == ["This pane", "Shared (0)", "All"], segs
    assert b.js("document.querySelector('aside.snippets .section-head').innerText.trim().toLowerCase()") == "commands"
    b.shot("w13-2-snippets.png")
    keys(b, "KeyS", "s", mods=CTRL | ALT, vk=83)
    b.wait("!document.querySelector('aside.snippets')", "Ctrl+Alt+S again: closed")
    print("6 the Commands panel: 280 px, This pane / Shared / All; Ctrl+Alt+S")
    b.assert_clean("7")
print("w13_tabs passed")
