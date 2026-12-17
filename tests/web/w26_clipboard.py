# SPDX-License-Identifier: GPL-3.0-or-later
"""Copy and paste between the terminal and the computer (#92), on a secure
origin (run.sh points this test at localhost): Ctrl+Shift+C and the
right-click menu's Copy put the selection on the clipboard; Ctrl+V, Ctrl+Shift+V,
Shift+Insert and the menu's Paste send the clipboard to the host, once
each; a program's copy (OSC 52) reaches the clipboard and a query is
ignored; Ctrl+C still goes to the host."""
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import URL, VISIBLE, Browser  # noqa: E402

FINGERPRINT = os.environ.get("OPNTERM_FP", "")
ACTIVE = VISIBLE + "[0]"
CTRL, SHIFT = 2, 8

with Browser(1300, 800) as b:
    # The clipboard as a person's browser has it after they allowed the site.
    b.call("Browser.grantPermissions", origin=URL,
           permissions=["clipboardReadWrite", "clipboardSanitizedWrite"])
    b.open()
    b.sign_in()
    b.js("window.__row('modern').querySelector('.term-btn').click()")
    b.wait("document.querySelector('.dialog')?.innerText", "the host key question")
    b.click(".dialog button", "Trust and connect")

    def wait_screen(text, what, timeout=25):
        b.wait(ACTIVE + "?.querySelector('.xterm-rows')?.innerText.includes(%s)" % json.dumps(text), what, timeout)

    def clip():
        return b.js("navigator.clipboard.readText()", await_promise=True)

    def wait_clip(text, what, timeout=10):
        end = time.time() + timeout
        while time.time() < end:
            if text in clip():
                return
            time.sleep(0.2)
        raise AssertionError("timed out waiting for %s; the clipboard has %r" % (what, clip()[:80]))

    def set_clip(text):
        b.js("navigator.clipboard.writeText(%s)" % json.dumps(text), await_promise=True)

    def chord(key, code, vk, modifiers):
        b.js(ACTIVE + ".querySelector('textarea').focus()")
        for t in ("rawKeyDown", "keyUp"):
            b.call("Input.dispatchKeyEvent", type=t, key=key, code=code, modifiers=modifiers,
                   windowsVirtualKeyCode=vk, nativeVirtualKeyCode=vk)

    def menu(item):
        b.js("window.__context(%s.querySelector('.xterm-screen'))" % ACTIVE)
        b.wait("!!document.querySelector('.term-menu')", "the terminal's menu")
        b.js("window.__item(%s)" % json.dumps(item))
        b.wait("!document.querySelector('.term-menu')", "the menu closed")

    wait_screen("$", "the shell prompt")
    b.type("clear; echo clip-$((6*7))")
    wait_screen("clip-42", "command output")

    # Copy: Select all from the menu, then Ctrl+Shift+C.
    menu("Select all")
    set_clip("nothing yet")
    chord("C", "KeyC", 67, CTRL | SHIFT)
    wait_clip("clip-42", "the selection copied")
    print("1 Ctrl+Shift+C copied the selection:", repr(clip().strip()[:40]))

    # The menu's Copy, with the keys shown beside it.
    b.js("window.__context(%s.querySelector('.xterm-screen'))" % ACTIVE)
    b.wait("!!document.querySelector('.term-menu')", "the terminal's menu")
    items = b.js("[...document.querySelectorAll('.term-menu .menu-item')].map(i => i.innerText.replace(/\\s+/g, ' '))")
    assert items == ["Copy Ctrl+Shift+C", "Paste Ctrl+V", "Select all"], items
    set_clip("nothing yet")
    b.js("window.__item('Copy')")
    wait_clip("clip-42", "the menu's Copy")
    print("2 the menu's Copy copied too; its items:", items)

    # Paste with Ctrl+Shift+V: reaches the host once.
    b.type("clear", term=0)
    time.sleep(0.5)
    set_clip("echo pasted-$((2*21))")
    chord("V", "KeyV", 86, CTRL | SHIFT)
    wait_screen("echo pasted-$((2*21))", "the pasted text")
    time.sleep(0.6)
    b.type("")
    wait_screen("pasted-42", "the pasted command ran")
    assert b.screen().count("echo pasted-") == 1, b.screen()
    print("3 Ctrl+Shift+V pasted once")

    # Ctrl+V pastes too (not a literal ^V to the program).
    b.type("clear")
    time.sleep(0.5)
    set_clip("echo cv-$((4*4))")
    # As a keyboard sends it, with the browser's paste command (a bare
    # rawKeyDown for Ctrl+V is swallowed by the automated browser).
    b.js(ACTIVE + ".querySelector('textarea').focus()")
    for t in ("keyDown", "keyUp"):
        b.call("Input.dispatchKeyEvent", type=t, key="v", code="KeyV", modifiers=CTRL,
               windowsVirtualKeyCode=86, nativeVirtualKeyCode=86,
               commands=["paste"] if t == "keyDown" else [])
    wait_screen("echo cv-$((4*4))", "the pasted text")
    time.sleep(0.6)
    b.type("")
    wait_screen("cv-16", "the pasted command ran")
    assert b.screen().count("echo cv-") == 1, b.screen()
    print("3b Ctrl+V pasted once")

    # A program's copy (OSC 52) reaches the clipboard; a query is ignored.
    b.type("clear")
    time.sleep(0.5)
    set_clip("untouched")
    b.type("printf '\\033]52;c;?\\a'; echo q-$((2+2))")
    wait_screen("q-4", "the query sent")
    assert clip() == "untouched", clip()
    b.type("printf '\\033]52;c;%s\\a' \"$(printf 'hello-osc \\303\\251' | base64)\"; echo o-$((3+3))")
    wait_screen("o-6", "the copy sent")
    wait_clip("hello-osc \u00e9", "the program's copy")
    print("3c OSC 52 copied; a query was ignored:", repr(clip()))

    # Shift+Insert: the browser's paste event, once (no clipboard read too).
    b.type("clear")
    time.sleep(0.5)
    set_clip("echo ins-$((3*3))")
    chord("Insert", "Insert", 45, SHIFT)
    wait_screen("echo ins-$((3*3))", "the pasted text")
    time.sleep(0.6)
    b.type("")
    wait_screen("ins-9", "the pasted command ran")
    assert b.screen().count("echo ins-") == 1, b.screen()
    print("4 Shift+Insert pasted once")

    # The menu's Paste.
    b.type("clear")
    time.sleep(0.5)
    set_clip("echo menu-$((5*5))")
    menu("Paste")
    wait_screen("echo menu-$((5*5))", "the pasted text")
    b.type("")
    wait_screen("menu-25", "the pasted command ran")
    print("5 the menu's Paste pasted")

    # Ctrl+C still interrupts the host's program.
    b.type("clear; sleep 30")
    time.sleep(0.5)
    # As a keyboard sends it (with its control character).
    for t in ("keyDown", "keyUp"):
        extra = {"text": "\x03", "unmodifiedText": "c"} if t == "keyDown" else {}
        b.call("Input.dispatchKeyEvent", type=t, key="c", code="KeyC", modifiers=CTRL,
               windowsVirtualKeyCode=67, nativeVirtualKeyCode=67, **extra)
    b.type("echo after-$((1+1))")
    wait_screen("after-2", "the shell back after Ctrl+C", 10)
    print("6 Ctrl+C went to the host")
    b.shot("w26-clipboard.png")
    b.assert_clean("7")
