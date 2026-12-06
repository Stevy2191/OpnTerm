# SPDX-License-Identifier: GPL-3.0-or-later
"""The command palette (0.4.5): Ctrl+K outside a terminal (and
Ctrl+Shift+K anywhere) opens one box over tabs, hosts, snippets, pages and
actions; typing narrows it (best match first), Up/Down move, Enter opens,
Esc closes. Inside a terminal, plain Ctrl+K stays the terminal's."""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import VISIBLE, Browser  # noqa: E402

ACTIVE = VISIBLE + "[0]"


def ctrl_k(b, shift=False):
    mods = 2 | (8 if shift else 0)
    for t in ("rawKeyDown", "keyUp"):
        b.call("Input.dispatchKeyEvent", type=t, modifiers=mods, key="K" if shift else "k",
               code="KeyK", windowsVirtualKeyCode=75)


def query(b, text):
    b.js("""(() => { const i = document.querySelector('.palette-input');
        i.value = %r; i.dispatchEvent(new Event('input', {bubbles: true})); })()""" % text)


def key(b, name):
    b.js("document.querySelector('.palette-input').dispatchEvent("
         "new KeyboardEvent('keydown', {key: %r, bubbles: true, cancelable: true}))" % name)


def items(b):
    return b.js("[...document.querySelectorAll('.palette-item .palette-title')].map(t => t.innerText)")


with Browser(1300, 800) as b:
    b.open()
    b.sign_in()
    print("1 signed in")

    ctrl_k(b)
    b.wait("document.activeElement?.classList.contains('palette-input')", "the palette, focused")
    kinds = b.js("[...new Set([...document.querySelectorAll('.palette-kind')].map(k => k.innerText.trim()))]")
    assert {"HOST", "GO TO", "ACTION"} <= {k.upper() for k in kinds}, kinds
    query(b, "dash")
    b.wait("document.querySelector('.palette-item.current .palette-title')?.innerText == 'Dashboard'",
           "Dashboard first")
    b.shot("w25-1-palette.png")
    key(b, "Escape")
    b.wait("!document.querySelector('.palette')", "Esc to close it")
    print("2 Ctrl+K opens it; pages and actions are there; Esc closes")

    ctrl_k(b)
    b.wait("!!document.querySelector('.palette-input')", "the palette")
    query(b, "settings appear")
    b.wait("JSON.stringify([...document.querySelectorAll('.palette-item .palette-title')].map(t => t.innerText))"
           " == JSON.stringify(['Settings: Appearance'])", "every word to count")
    key(b, "Enter")
    b.wait("!document.querySelector('.palette') && !!document.querySelector('.modal')", "Settings opened")
    b.cancel() if b.js("[...document.querySelectorAll('.modal-foot button')]"
                       ".some(x => x.innerText.trim() == 'Cancel')") else None
    b.js("document.dispatchEvent(new KeyboardEvent('keydown', {key: 'Escape', bubbles: true}))")
    b.wait("!document.querySelector('.modal')", "Settings closed")
    print("3 every word must match; Enter opens Settings")

    ctrl_k(b)
    b.wait("!!document.querySelector('.palette-input')", "the palette")
    query(b, "modern")
    b.wait("document.querySelector('.palette-item.current .palette-kind')?.innerText.toUpperCase() == 'HOST'",
           "the host first")
    key(b, "Enter")
    b.wait("document.querySelector('.dialog')?.innerText.includes('First connection') || "
           "(" + ACTIVE + "?.querySelector('.xterm-rows')?.innerText || '').includes('$')",
           "the host key or the prompt", 30)
    if b.js("!!document.querySelector('.dialog')"):
        b.click(".dialog button", "Trust and connect")
    b.wait(ACTIVE + "?.querySelector('.xterm-rows')?.innerText.includes('$')", "the prompt", 30)
    print("4 a host connects from the palette")

    # In the terminal, plain Ctrl+K is the terminal's; Ctrl+Shift+K opens it.
    b.js(ACTIVE + ".querySelector('textarea').focus()")
    ctrl_k(b)
    b.js("new Promise(r => setTimeout(r, 300))", await_promise=True)
    assert not b.js("!!document.querySelector('.palette')"), "Ctrl+K taken from the terminal"
    ctrl_k(b, shift=True)
    b.wait("!!document.querySelector('.palette-input')", "Ctrl+Shift+K in a terminal")
    query(b, "modern")
    b.wait("document.querySelector('.palette-item.current .palette-kind')?.innerText.toUpperCase() == 'TAB'",
           "the open tab before the host")
    key(b, "Escape")
    b.wait("!document.querySelector('.palette')", "closed")
    print("5 in a terminal Ctrl+K stays the terminal's; Ctrl+Shift+K opens it, the tab first")

    b.assert_clean("6")
print("w25_palette passed")
