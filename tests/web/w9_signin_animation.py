# SPDX-License-Identifier: GPL-3.0-or-later
"""The torn edge beside the signed-out screens and the sign-in animation. The
tear opens a little for a name, shuts for the password field (shown or not)
and is still for people who ask for less motion. Once someone is in, it runs
over the page and goes, with Match skin; on Cursed Real blood plays instead,
and a click or a key ends it. With Off nothing plays, which this browser knows before anyone signs in. The choice is on the account
and survives a reload."""
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import PASSWORD, READY, Browser  # noqa: E402

OPTIONS = "[...document.querySelectorAll('#signin-animation option')].map(o => [o.value, o.innerText.trim()])"
ROWS = "document.querySelectorAll('.host-row').length >= 6"
TEAR = "document.querySelector('op-tear').textContent"
# How many characters are drawn: more when the tear is open.
DRAWN = TEAR + ".replace(/\\s/g, '').length"


def pick(b, value):
    b.js("""(() => { const s = document.querySelector('#signin-animation');
        s.value = %s; s.dispatchEvent(new Event('change', {bubbles: true})); })()""" % json.dumps(value))


def settled(b):
    b.wait("!document.querySelector('#signin-animation').disabled", "the choice saved")


def watch(b):
    """Notes from now on whether the animation shows."""
    b.js("""(() => { window.__played = window.__blood = false; window.__watch?.disconnect();
        window.__watch = new MutationObserver(() => {
            if (document.querySelector('.signin-anim')) window.__played = true;
            if (document.querySelector('.signin-anim.blood')) window.__blood = true; });
        window.__watch.observe(document.body, {childList: true}); })()""")


def got_in(b, plays, what, blood=False):
    b.wait(ROWS, "the hosts", 60)
    time.sleep(4 if blood else 1.5)  # longer than it lasts
    assert b.js("window.__blood") == blood, what + ": the wrong animation"
    assert b.js("window.__played") == plays, what
    assert not b.js("!!document.querySelector('.signin-anim')"), what + ": it stayed"


def unlock(b, plays, what, blood=False):
    start_unlock(b)
    got_in(b, plays, what, blood)


def start_unlock(b):
    b.account("Lock")
    b.wait("document.querySelector('h1')?.innerText == 'Locked'", "the locked screen")
    watch(b)
    b.js("document.querySelector('input[type=password]').value = %s; document.querySelector('form button[type=submit]').click()"
         % json.dumps(PASSWORD))


def general(b):
    b.open_settings("General")
    b.wait("document.querySelector('#signin-animation') && !document.querySelector('#signin-animation').disabled",
           "Settings, General")


with Browser(1200, 800) as b:
    b.open()
    b.wait("document.querySelector('h1')?.innerText == 'Sign in' && !!%s.trim()" % TEAR, "the torn edge")
    first = b.js(TEAR)
    b.wait("%s != %s" % (TEAR, json.dumps(first)), "the characters to move")
    idle = b.js(DRAWN)
    b.js("document.querySelector('input[autocomplete=current-password]').focus()")
    b.wait("%s < %d" % (DRAWN, idle * 0.5), "the tear to shut for the password")
    b.js("document.querySelector('.show-password').click()")
    b.wait("document.querySelector('input[autocomplete=current-password]').type == 'text'", "the password shown")
    time.sleep(1)
    assert b.js(DRAWN) < idle * 0.5, "the tear opened for a shown password"
    b.js("document.querySelector('.show-password').click()")
    b.js("document.querySelector('#signin-name').focus()")
    b.wait("%s > %d" % (DRAWN, idle * 0.8), "the tear to open again")
    print("1 the torn edge moves, shuts for the password (shown or not) and opens again")

    b.call("Emulation.setEmulatedMedia", features=[{"name": "prefers-reduced-motion", "value": "reduce"}])
    time.sleep(0.5)
    before = b.js(TEAR)
    time.sleep(1)
    assert b.js(TEAR) == before, "it moved with reduced motion"
    b.call("Emulation.setEmulatedMedia", features=[])
    print("2 with reduced motion it stands still")

    watch(b)
    b.sign_in(wait=False)
    got_in(b, True, "signing in, Match skin")
    general(b)
    options = b.js(OPTIONS)
    assert options == [["", "Server default (Match skin)"], ["match_skin", "Match skin"], ["off", "Off"]], options
    b.close_settings()
    unlock(b, True, "unlocking, Match skin")
    b.skin("cursed")
    unlock(b, True, "unlocking on Cursed, Match skin", blood=True)
    for how in ("click", "key"):
        start_unlock(b)
        b.wait("!!document.querySelector('.signin-anim.blood')", "Real blood", 60)
        at = time.time()
        if how == "click":
            for kind in ("mousePressed", "mouseReleased"):
                b.call("Input.dispatchMouseEvent", type=kind, x=600, y=400, button="left", clickCount=1)
        else:
            b.call("Input.dispatchKeyEvent", type="keyDown", key="Escape", code="Escape", windowsVirtualKeyCode=27)
            b.call("Input.dispatchKeyEvent", type="keyUp", key="Escape", code="Escape", windowsVirtualKeyCode=27)
        assert not b.js("!!document.querySelector('.signin-anim')"), "a %s did not end it" % how
        assert time.time() - at < 2, "too slow to tell whether the %s ended it" % how
    print("3 it runs over the page after signing in and unlocking, and goes; on Cursed it is Real blood, "
          "which a click or a key ends")

    general(b)
    pick(b, "off")
    settled(b)
    b.shot("w9-1-account.png")
    b.close_settings()
    unlock(b, False, "unlocking with Off")
    b.call("Page.reload")
    b.wait(READY, "the page again")
    b.wait("document.querySelector('h1')?.innerText == 'Locked'", "resumed, locked", 30)
    watch(b)
    b.sign_in(wait=False)
    got_in(b, False, "unlocking with Off after a reload")
    b.account("Sign out")
    b.wait("document.querySelector('h1')?.innerText == 'Sign in'", "signed out")
    watch(b)
    b.sign_in(wait=False)
    got_in(b, False, "signing in with Off")
    general(b)
    assert b.js("document.querySelector('#signin-animation').value") == "off"
    print("4 Off: nothing plays, also after a reload and signing in again, and Off is kept")

    # Back to Server default (saved as null): it sticks after a reload.
    pick(b, "")
    settled(b)
    b.close_settings()
    unlock(b, True, "unlocking, Server default again", blood=True)  # still Cursed
    b.call("Page.reload")
    b.wait(READY, "the page again")
    b.sign_in(wait=False)
    b.wait(ROWS, "the host list after reload", 60)
    general(b)
    assert b.js("document.querySelector('#signin-animation').value") == "", "Server default did not stick after reload"
    b.close_settings()
    print("5 Server default is kept (and clears the earlier choice) across a reload")
    b.assert_clean("animation")
print("w9_signin_animation passed")
