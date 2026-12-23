# SPDX-License-Identifier: GPL-3.0-or-later
"""Refreshing the page (#150): the browser asks before it ends terminals, and
after unlocking the tabs and splits that were open are offered again."""
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import VISIBLE, Browser  # noqa: E402

OFFER = "document.querySelector('.banner.reopen')"
NAMES = "[...document.querySelectorAll('.tab:not(.page-tab):not(.split-tab) .tab-name')].map(t => t.innerText.trim())"
SCREENS = "(" + VISIBLE + ").map(v => v.querySelector('.xterm-rows')?.innerText || '')"

with Browser(1400, 900) as b:
    b.open()
    b.sign_in()
    assert not b.js("!!" + OFFER), "an offer without tabs before"
    b.open()
    assert b.asked_to_leave == 0, "asked with no terminal open"
    b.sign_in()

    b.js("window.__row('modern').querySelector('.term-btn').click()")
    b.wait("document.querySelector('.dialog')?.innerText.includes('First connection')", "the host key question", 45)
    b.click(".dialog button", "Trust and connect")
    b.wait(SCREENS + ".some(s => s.includes('$'))", "the first prompt", 45)
    # The next one beside it.
    b.js("window.__context(document.querySelector('.tab:not(.page-tab)'))")
    b.wait("!!document.querySelector('.menu')", "the tab's menu")
    b.js("window.__item('Split right')")
    b.wait(VISIBLE + ".length == 2 && " + SCREENS + ".every(s => s.includes('$'))", "two panes", 45)
    b.type("echo before-$((1+1))")
    b.wait(SCREENS + ".some(s => s.includes('before-2'))", "typed")
    names = b.js(NAMES)
    kept = b.js("sessionStorage.getItem('opnterm.open-tabs')")
    assert kept and "modern" not in kept, "the list is not sealed: %r" % kept
    print("1 two terminals side by side; the kept list is sealed")

    # Stay: nothing ends.
    b.stay = True
    b.js("setTimeout(() => location.reload(), 0)")
    end = time.time() + 15
    while not b.asked_to_leave and time.time() < end:
        b.js("1")
        time.sleep(0.1)
    assert b.asked_to_leave == 1, "refreshing with terminals open asked nothing"
    b.type("echo still-$((2+2))")
    b.wait(SCREENS + ".some(s => s.includes('still-4'))", "the terminal after Stay")
    print("2 the browser asks; Stay keeps the terminals")

    # Leave, unlock: offered, not opened by itself.
    b.stay = False
    b.open()
    assert b.asked_to_leave == 2, b.asked_to_leave
    b.sign_in()
    b.wait("!!" + OFFER, "the offer")
    text = b.js(OFFER + ".querySelector('span').innerText")
    assert text == "You had 2 tabs open: modern and modern.", text
    assert b.js(NAMES) == [], "opened without asking"
    b.shot("w45-offer.png")
    b.click(".banner.reopen button", "Open again")
    b.wait(VISIBLE + ".length == 2 && " + SCREENS + ".every(s => s.includes('$'))", "both panes again", 60)
    assert b.js(NAMES) == names, b.js(NAMES)
    assert not b.js("!!" + OFFER), "the offer stayed"
    b.type("echo again-$((3+3))")
    b.wait(SCREENS + ".some(s => s.includes('again-6'))", "a terminal that works")
    b.shot("w45-again.png")
    print("3 after unlocking the tabs and the split are offered, and open again")

    # Dismissed: not offered a second time.
    b.open()
    b.sign_in()
    b.wait("!!" + OFFER, "the offer again")
    b.js(OFFER + ".querySelector('[aria-label=Dismiss]').click()")
    b.wait("!" + OFFER, "the offer to go")
    time.sleep(0.5)
    b.open()
    b.sign_in()
    time.sleep(1)
    assert not b.js("!!" + OFFER), "offered after Dismiss"
    print("4 dismissed, it is not offered again")

    # Signing out drops the list.
    b.js("window.__row('modern').querySelector('.term-btn').click()")
    b.wait("(" + NAMES + ").length == 1", "a tab")
    b.wait("!!sessionStorage.getItem('opnterm.open-tabs')", "the list")
    b.settings("Sign out")
    b.wait("document.querySelector('h1')?.innerText == 'Sign in'", "signed out")
    assert b.js("sessionStorage.getItem('opnterm.open-tabs')") is None, "kept after signing out"
    print("5 signing out drops the list")
    b.assert_clean("6")
