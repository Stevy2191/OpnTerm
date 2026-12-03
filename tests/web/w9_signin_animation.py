# SPDX-License-Identifier: GPL-3.0-or-later
"""The sign-in animation (phase 1b): the server's default (Molten pour) plays
over the vault after signing in and a click ends it; the person picks Torn
open in Account, which plays after unlocking and which a key ends; "Off"
plays nothing; reduced motion plays nothing; the choice is kept on the
account, so another sign-in finds it."""
import json
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import PASSWORD, Browser  # noqa: E402

ANIM = "document.querySelector('.signin-anim')?.dataset.anim || ''"


def pick(b, value):
    b.js("""(() => { const s = document.querySelector('#signin-animation');
        s.value = %s; s.dispatchEvent(new Event('change', {bubbles: true})); })()""" % json.dumps(value))


def unlock(b):
    b.click("header button", "Lock")
    b.wait("document.querySelector('h1')?.innerText == 'Locked'", "the locked screen")
    b.js("document.querySelector('input[type=password]').value = %s; document.querySelector('form button[type=submit]').click()"
         % json.dumps(PASSWORD))
    b.wait("document.querySelectorAll('.row.host').length >= 6", "the hosts after unlocking")


with Browser(1100, 700) as b:
    b.open()
    b.sign_in(wait=False)
    b.wait("document.querySelectorAll('.row.host').length >= 6", "the host list", 60)
    got = b.wait(ANIM, "the animation after signing in")
    assert got == "molten_pour", got
    assert b.js("document.querySelectorAll('.row.host').length") >= 6, "the vault is not underneath"
    b.shot("w9-1-molten.png")
    b.js("document.querySelector('.signin-anim').click()")
    b.wait("!document.querySelector('.signin-anim')", "a click to end it")
    print("1 Molten pour played over the vault; a click ended it")

    b.click("header button", "Account")
    b.wait("document.querySelector('#signin-animation') && !document.querySelector('#signin-animation').disabled",
           "the Account dialog")
    first = b.js("document.querySelector('#signin-animation option').innerText")
    assert first == "Server default (Molten pour)", first
    pick(b, "torn_open")
    b.wait("!document.querySelector('#signin-animation').disabled", "the choice saved")
    b.shot("w9-2-account.png")
    b.click(".dialog button", "Close")
    print("2 chose Torn open in Account")

    unlock(b)
    got = b.wait(ANIM, "the animation after unlocking")
    assert got == "torn_open", got
    b.shot("w9-3-torn.png")
    b.call("Input.dispatchKeyEvent", type="keyDown", key="Shift", code="ShiftLeft")
    b.call("Input.dispatchKeyEvent", type="keyUp", key="Shift", code="ShiftLeft")
    b.wait("!document.querySelector('.signin-anim')", "a key to end it")
    print("3 Torn open after unlocking; a key ended it")

    # Kept on the account: a new sign-in (after a reload) plays it too.
    b.call("Page.reload")
    b.wait("document.querySelector('#server-status')?.innerText.includes('Connected')", "the page again")
    b.sign_in(wait=False)
    got = b.wait(ANIM, "the animation after signing in again", 30)
    assert got == "torn_open", got
    print("4 the choice is kept on the account")

    b.wait("!document.querySelector('.signin-anim')", "the animation to end")
    b.click("header button", "Account")
    b.wait("!document.querySelector('#signin-animation').disabled", "the Account dialog")
    pick(b, "off")
    b.wait("!document.querySelector('#signin-animation').disabled", "Off saved")
    b.click(".dialog button", "Close")
    unlock(b)
    b.js("new Promise(r => setTimeout(r, 400))", await_promise=True)
    assert b.js(ANIM) == "", "played with Off"
    print("5 Off: nothing plays")

    # Back to the server's default, then reduced motion: nothing plays.
    b.click("header button", "Account")
    b.wait("!document.querySelector('#signin-animation').disabled", "the Account dialog")
    pick(b, "")
    b.wait("!document.querySelector('#signin-animation').disabled", "the default saved")
    b.click(".dialog button", "Close")
    b.call("Emulation.setEmulatedMedia", features=[{"name": "prefers-reduced-motion", "value": "reduce"}])
    unlock(b)
    b.js("new Promise(r => setTimeout(r, 400))", await_promise=True)
    assert b.js(ANIM) == "", "played with reduced motion"
    print("6 reduced motion: nothing plays")
    b.assert_clean("animation")
print("w9_signin_animation passed")
