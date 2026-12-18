# SPDX-License-Identifier: GPL-3.0-or-later
"""The sign-in animation setting. For now the web plays no sign-in or unlock
animation at all, on any skin: nothing plays after unlocking or signing in on
Default Dark or on Cursed, with Match skin or Off. The setting is still kept
on the account (so the desktop app follows it): the picker lists Server
default / Match skin / Off, and the choice survives a reload."""
import json
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import PASSWORD, READY, Browser  # noqa: E402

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
    # Polled for 3 s (longer than any animation was) so a brief one shows.
    seen = b.js("""new Promise(r => { const end = Date.now() + 3000;
        const t = setInterval(() => {
            if (document.querySelector('.signin-anim')) { clearInterval(t); r(true); }
            else if (Date.now() > end) { clearInterval(t); r(false); }
        }, 50); })""", await_promise=True)
    assert not seen, what


with Browser(1100, 700) as b:
    b.open()
    b.sign_in(wait=False)
    b.wait("document.querySelectorAll('.host-row').length >= 6", "the host list", 60)
    nothing_plays(b, "an animation played on Default Dark after signing in (Match skin)")
    print("1 Default Dark, Match skin: nothing plays after signing in")

    b.open_settings("General")
    b.wait("document.querySelector('#signin-animation') && !document.querySelector('#signin-animation').disabled",
           "Settings, General")
    options = b.js(OPTIONS)
    assert options == [["", "Server default (Match skin)"], ["match_skin", "Match skin"], ["off", "Off"]], options
    b.close_settings()
    print("2 General offers Server default, Match skin and Off")

    unlock(b)
    nothing_plays(b, "an animation played on Default Dark after unlocking (Match skin)")
    print("3 Default Dark, Match skin: nothing plays after unlocking")

    b.skin("cursed")
    unlock(b)
    nothing_plays(b, "an animation played on Cursed after unlocking (Match skin)")
    print("4 Cursed, Match skin: nothing plays after unlocking")

    b.open_settings("General")
    b.wait("document.querySelector('#signin-animation') && !document.querySelector('#signin-animation').disabled",
           "Settings, General")
    pick(b, "match_skin")
    settled(b)
    b.shot("w9-1-account.png")
    b.close_settings()
    unlock(b)
    nothing_plays(b, "an animation played on Cursed after choosing Match skin")
    print("5 chose Match skin: still nothing on Cursed")

    # Kept on the account: after a reload the choice is still Match skin.
    b.call("Page.reload")
    b.wait(READY, "the page again")
    b.sign_in(wait=False)
    b.wait("document.querySelectorAll('.host-row').length >= 6", "the host list after reload", 60)
    nothing_plays(b, "an animation played on Cursed after signing in again")
    b.open_settings("General")
    b.wait("!document.querySelector('#signin-animation').disabled", "Settings, General")
    assert b.js("document.querySelector('#signin-animation').value") == "match_skin"
    print("6 the choice is kept across a reload; nothing plays on Cursed after signing in")

    pick(b, "off")
    settled(b)
    b.close_settings()
    unlock(b)
    nothing_plays(b, "played with Off on Cursed")
    b.skin("default-dark")
    unlock(b)
    nothing_plays(b, "played with Off on Default Dark")
    b.open_settings("General")
    b.wait("!document.querySelector('#signin-animation').disabled", "Settings, General")
    assert b.js("document.querySelector('#signin-animation').value") == "off"
    print("7 Off: nothing plays on Cursed or Default Dark, and Off is kept")

    # Back to Server default (saved as null): it sticks, in the picker and
    # after a reload, and does not fall back to Off or Match skin.
    pick(b, "")
    settled(b)
    assert b.js("document.querySelector('#signin-animation').value") == "", "Server default not selected after choosing it"
    b.call("Page.reload")
    b.wait(READY, "the page again")
    b.sign_in(wait=False)
    b.wait("document.querySelectorAll('.host-row').length >= 6", "the host list after reload", 60)
    b.open_settings("General")
    b.wait("!document.querySelector('#signin-animation').disabled", "Settings, General")
    assert b.js("document.querySelector('#signin-animation').value") == "", "Server default did not stick after reload"
    print("8 Server default is kept (and clears the earlier choice) across a reload")

    b.close_settings()
    b.assert_clean("animation")
print("w9_signin_animation passed")
