# SPDX-License-Identifier: GPL-3.0-or-later
"""Snippets with the shared keyboard on: "Send to" follows it, so a snippet
reaches every pane of the group (from the palette too), and Enter at a sudo
prompt fills the password in every pane that asks for one."""
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import VISIBLE, Browser  # noqa: E402

SHARED = ".shared-toggle"
STRIP = "(document.querySelector('.shared-strip')?.innerText || '')"
OFFERS = VISIBLE + ".filter(v => v.querySelector('.term-sudo-offer')).length"
# Asks as sudo does, then says what it was given.
ASK = ("printf '[sudo] password for opnterm: '; read -rs x; echo; "
       "echo \"{tag}-$x-$((1+1))\"")


def current(b):
    return b.js("document.querySelector('aside.snippets .send-to .segment.current')?.innerText")


def send(b, name):
    b.js("[...document.querySelectorAll('aside.snippets .snippet')].find(c => c.querySelector('.name').innerText == %s)"
         ".querySelector('button.secondary').click()" % json.dumps(name))


def both(b, text, what):
    b.wait("[0, 1].every(i => window.__screen(i).includes(%s))" % json.dumps(text), what, 15)


def pick_in_palette(b, name):
    for t in ("rawKeyDown", "keyUp"):
        b.call("Input.dispatchKeyEvent", type=t, modifiers=10, key="K", code="KeyK", windowsVirtualKeyCode=75)
    b.wait("!!document.querySelector('.palette-input')", "the palette")
    b.js("""(() => { const i = document.querySelector('.palette-input');
        i.value = %s; i.dispatchEvent(new Event('input', {bubbles: true})); })()""" % json.dumps(name))
    b.wait("document.querySelector('.palette-item.current .palette-title')?.innerText == %s" % json.dumps(name),
           name + " first")
    b.js("document.querySelector('.palette-input').dispatchEvent("
         "new KeyboardEvent('keydown', {key: 'Enter', bubbles: true, cancelable: true}))")


def in_first(b):
    """Puts the keyboard in the first pane's terminal."""
    b.type("", enter=False, term=0)


with Browser(1500, 950) as b:
    b.open()
    b.sign_in()

    b.row_menu("modern", "Edit…")
    b.dialog("modern", "the host editor")
    b.js("window.__set('Sudo password', 'mine')")
    b.save()
    b.wait("!document.querySelector('.modal')", "the host saved")

    b.js("document.querySelector('.snippets-toggle').click()")
    b.wait("!!document.querySelector('aside.snippets .new-snippet')", "the snippets panel")
    snippets = [("hello", "echo hello-$((1+1))"), ("palette hello", "echo palette-$((1+1))")]
    snippets += [("ask " + t, ASK.replace("{tag}", t)) for t in ("enter", "esc", "slow")]
    for name, body in snippets:
        b.js("document.querySelector('aside.snippets .new-snippet').click()")
        b.dialog("New snippet", "the snippet editor")
        b.js("window.__set('Name', %s)" % json.dumps(name))
        b.js("window.__set('Commands', %s)" % json.dumps(body))
        b.save()
        b.wait("!document.querySelector('.modal')", "snippet " + name)

    b.js("window.__row('modern').querySelector('.term-btn').click()")
    b.wait("document.querySelector('.dialog')?.innerText.includes('First connection')", "the host key")
    b.click(".dialog button", "Trust and connect")
    b.wait("window.__screen(0).includes('$')", "the prompt", 30)
    b.menu(".tabstrip .tab:not(.page-tab)", "Split right")
    b.wait(VISIBLE + ".length == 2 && window.__screen(1).includes('$')", "the second pane", 60)
    # A split starts without the panel (#123).
    b.wait("!document.querySelector('aside.snippets')", "the panel closed in the split")
    b.js("document.querySelector('.snippets-toggle').click()")
    b.wait("!!document.querySelector('aside.snippets .send-to')", "the panel in the split, with Send to")
    print("1 two panes, both with a saved sudo password")

    # Only the shared keyboard is turned on: nothing is picked in the panel.
    assert current(b) == "This pane", current(b)
    b.js("document.querySelector(%r).click()" % SHARED)
    b.wait("document.querySelector('aside.snippets .send-to .segment.current')?.innerText == 'Shared (2)'",
           "Send to following the shared keyboard", 5)
    b.js("window.__asked = []")
    send(b, "hello")
    both(b, "hello-2", "the snippet in both panes")
    assert len(b.js("window.__asked")) == 1, b.js("window.__asked")
    print("2 with the shared keyboard on, a snippet goes to both panes")

    # Both stop at a sudo prompt; one Enter answers both.
    in_first(b)
    send(b, "ask enter")
    b.wait(OFFERS + " == 2", "both panes offering the password", 15)
    b.shot("w49-1-both-ask.png")
    in_first(b)
    b.key("Enter", "\r", 13)
    both(b, "enter-mine-2", "the password filled in both panes")
    b.wait(OFFERS + " == 0", "no offer left")
    print("3 Enter fills the sudo password in both")

    # Esc in one puts both offers away, and the password is typed by hand.
    # A pane looks for a prompt a moment after its output (check_sudo): sent
    # faster than that, the next prompt would pass for the one just answered.
    time.sleep(0.5)
    send(b, "ask esc")
    b.wait(OFFERS + " == 2", "both panes offering again", 15)
    in_first(b)
    b.key("Escape", "\x1b", 27)
    b.wait(OFFERS + " == 0", "both offers put away")
    b.type("hand", term=0)
    both(b, "esc-hand-2", "the typed password in both panes")
    print("4 Esc puts both offers away; typing goes to both")

    # On a busy computer the terminal draws its output later than the page
    # used to look for the prompt: both must still offer.
    time.sleep(0.5)
    b.js("window.__timeout = window.setTimeout;"
         "window.setTimeout = (f, ms, ...a) => window.__timeout.call(window, f, (ms || 0) < 5 ? 400 : ms, ...a); 1")
    send(b, "ask slow")
    b.wait(OFFERS + " == 2", "both panes offering when drawing is slow", 15)
    b.js("window.setTimeout = window.__timeout; 1")
    in_first(b)
    b.key("Enter", "\r", 13)
    both(b, "slow-mine-2", "the password filled in both after slow drawing")
    print("4b a prompt drawn late is still offered")

    pick_in_palette(b, "palette hello")
    both(b, "palette-2", "the palette's snippet in both panes")
    print("5 a snippet picked with Ctrl+Shift+K goes to both")

    # A choice made by hand stays; a panel opened later follows again.
    b.click("aside.snippets .segment", "This pane")
    # The palette took the K's keyup, and xterm drops inserted text (not real
    # keys) while it thinks a key is down: a tap of Shift ends that.
    in_first(b)
    b.key("Shift", "", 16)
    b.type("clear", term=0)
    b.wait("[0, 1].every(i => !window.__screen(i).includes('hello-2'))", "both cleared")
    # The second pane is the current one, since the split.
    assert b.js(VISIBLE + "[1].classList.contains('focused')"), "the second pane is not the current one"
    send(b, "hello")
    b.wait("window.__screen(1).includes('hello-2')", "sent to this pane")
    time.sleep(0.5)
    assert not b.js("window.__screen(0).includes('hello-2')"), "This pane reached the other one"
    for _ in range(2):
        b.js("document.querySelector('.snippets-toggle').click()")
        time.sleep(0.3)
    assert current(b) == "Shared (2)", current(b)
    b.js("document.querySelector(%r).click()" % SHARED)
    b.wait("document.querySelector('aside.snippets .send-to .segment.current')?.innerText == 'This pane'",
           "back to this pane with sharing off", 5)
    print("6 This pane can still be picked; sharing off goes back to it")

    # Files in one of the panes, and back: sharing waits for it (#139).
    b.js("document.querySelector(%r).click()" % SHARED)
    b.wait(STRIP + ".includes('typing goes to 2 panes')", "sharing on again")
    tool = lambda name: b.js("[...document.querySelectorAll('button')].filter(e => e.offsetParent"
                             " && e.innerText.trim() == %s).pop().click()" % json.dumps(name))
    tool("Files")
    b.wait(STRIP + ".includes('waiting')", "the strip saying sharing waits", 15)
    b.shot("w49-2-waiting.png")
    tool("Terminal")
    b.wait(STRIP + ".includes('typing goes to 2 panes')", "sharing back with the terminal", 15)
    print("7 sharing waits while a pane shows Files, and comes back")

    # A pane split off a shared one shares too; one left out says so.
    b.menu(".pane-card.focused .pane-tabs .tab", "Split down")
    b.wait(VISIBLE + ".length == 3 && " + STRIP + ".includes('typing goes to 3 panes')", "the new pane sharing", 60)
    b.wait("window.__screen(2).includes('$')", "its prompt", 30)
    b.js("[...document.querySelectorAll('.pane-card.focused .pane-kbd')].pop().click()")
    b.wait(STRIP + ".includes('This pane is not shared')", "the strip saying it is left out")
    b.shot("w49-3-left-out.png")
    b.js("document.querySelector('.shared-strip .include').click()")
    b.wait(STRIP + ".includes('typing goes to 3 panes')", "shared again")
    print("8 a pane split off joins; one left out says so and is taken back")
