# SPDX-License-Identifier: GPL-3.0-or-later
"""The sign-in animation (0.6.0): the setting is "Match skin" or "Off". Match
skin plays Real Blood only on a skin that names it (Cursed) and nothing on
any other; a click ends it, and so does a key; "Off" plays nothing; reduced
motion plays nothing; the choice is kept on the account, so another sign-in
finds it."""
import json
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import PASSWORD, READY, Browser  # noqa: E402

ANIM = "document.querySelector('.signin-anim')?.dataset.anim || ''"
OPTIONS = "[...document.querySelectorAll('#signin-animation option')].map(o => [o.value, o.innerText.trim()])"


def pick(b, value):
    b.js("""(() => { const s = document.querySelector('#signin-animation');
        s.value = %s; s.dispatchEvent(new Event('change', {bubbles: true})); })()""" % json.dumps(value))


def settled(b):
    b.wait("!document.querySelector('#signin-animation').disabled", "the choice saved")


def unlock(b):
    b.settings("Lock")
    b.wait("document.querySelector('h1')?.innerText == 'Locked'", "the locked screen")
    b.js("document.querySelector('input[type=password]').value = %s; document.querySelector('form button[type=submit]').click()"
         % json.dumps(PASSWORD))
    b.wait("document.querySelectorAll('.host-row').length >= 6", "the hosts after unlocking")


def nothing_plays(b, what):
    # Longer than the longest animation (2.4 s), polled so a brief one shows.
    seen = b.js("""new Promise(r => { const end = Date.now() + 3000;
        const t = setInterval(() => {
            if (document.querySelector('.signin-anim')) { clearInterval(t); r(true); }
            else if (Date.now() > end) { clearInterval(t); r(false); }
        }, 50); })""", await_promise=True)
    assert not seen and b.js(ANIM) == "", what


with Browser(1100, 700) as b:
    b.open()
    b.sign_in(wait=False)
    b.wait("document.querySelectorAll('.host-row').length >= 6", "the host list", 60)
    # The server's default is Match skin, and the default skin has no
    # animation: it goes straight in.
    nothing_plays(b, "an animation played on Default Dark with Match skin")
    print("1 Match skin on Default Dark: nothing plays")

    b.open_settings("General")
    b.wait("document.querySelector('#signin-animation') && !document.querySelector('#signin-animation').disabled",
           "Settings, General")
    options = b.js(OPTIONS)
    assert options == [["", "Server default (Match skin)"], ["match_skin", "Match skin"], ["off", "Off"]], options
    b.close_settings()
    print("2 General offers Server default, Match skin and Off")

    # Cursed names Real Blood: Match skin plays it, over the vault.
    b.skin("cursed")
    unlock(b)
    got = b.wait(ANIM, "Real Blood after unlocking on Cursed")
    assert got == "real_blood", got
    assert b.js("document.querySelectorAll('.host-row').length") >= 6, "the vault is not underneath"
    b.shot("w9-1-real-blood.png")
    b.js("document.querySelector('.signin-anim').click()")
    b.wait("!document.querySelector('.signin-anim')", "a click to end it")
    print("3 Real Blood played over the vault on Cursed; a click ended it")

    b.open_settings("General")
    b.wait("document.querySelector('#signin-animation') && !document.querySelector('#signin-animation').disabled",
           "Settings, General")
    pick(b, "match_skin")
    settled(b)
    b.shot("w9-2-account.png")
    b.close_settings()
    unlock(b)
    got = b.wait(ANIM, "Real Blood after unlocking again")
    assert got == "real_blood", got
    b.call("Input.dispatchKeyEvent", type="keyDown", key="Shift", code="ShiftLeft")
    b.call("Input.dispatchKeyEvent", type="keyUp", key="Shift", code="ShiftLeft")
    b.wait("!document.querySelector('.signin-anim')", "a key to end it")
    print("4 chose Match skin; Real Blood again after unlocking; a key ended it")

    # Kept on the account: a new sign-in (after a reload) plays it too, in
    # the skin the account keeps.
    b.call("Page.reload")
    b.wait(READY, "the page again")
    b.sign_in(wait=False)
    got = b.wait(ANIM, "Real Blood after signing in again", 30)
    assert got == "real_blood", got
    print("5 the choice and the skin are kept on the account")

    b.wait("!document.querySelector('.signin-anim')", "the animation to end")
    b.open_settings("General")
    b.wait("!document.querySelector('#signin-animation').disabled", "Settings, General")
    pick(b, "off")
    settled(b)
    b.close_settings()
    unlock(b)
    nothing_plays(b, "played with Off")
    print("6 Off: nothing plays on Cursed")

    # Back to the server's default, then reduced motion: nothing plays.
    b.open_settings("General")
    b.wait("!document.querySelector('#signin-animation').disabled", "Settings, General")
    pick(b, "")
    settled(b)
    b.close_settings()
    b.call("Emulation.setEmulatedMedia", features=[{"name": "prefers-reduced-motion", "value": "reduce"}])
    unlock(b)
    nothing_plays(b, "played with reduced motion")
    print("7 reduced motion: nothing plays")
    b.assert_clean("animation")
print("w9_signin_animation passed")
