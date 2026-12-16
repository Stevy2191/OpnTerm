# SPDX-License-Identifier: GPL-3.0-or-later
""""Remember me" (#78) and the page check link (#67): the sign-in screen
offers "Remember me for 30 days" and a link to check the page; ticked, the
resume cookie outlives the browser for that long; the status bar and Admin >
Server and updates point to the check (the latter with the command for this
server); the admin shortens the period, which applies to this browser at
its next reload, and turns it off, which hides the box."""
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import PASSWORD, READY, URL, Browser  # noqa: E402

DAY = 24 * 60 * 60
H1 = "document.querySelector('h1')?.innerText"
BOX = "document.querySelector('#remember-me')"
LABEL = "document.querySelector('#remember-me')?.parentElement.innerText.trim()"


def resume_cookie(b):
    """The resume cookie as the browser keeps it (CDP sees HttpOnly ones)."""
    cookies = b.call("Network.getAllCookies")["cookies"]
    return next((c for c in cookies if c["name"] == "opnterm_resume"), None)


def days(b, n):
    """Sets "Remember me" lasts at most (days) in Settings, Users and invites."""
    b.admin("Sign-in")
    b.wait("document.querySelector('#remember-days') && !document.querySelector('#remember-days').disabled",
           "the Remember me field")
    # A change made while the page is still loading is ignored: let it settle.
    b.wait("document.querySelector('.settings-page .admin')?.dataset.busy == 'false'", "the page to settle", 30)
    b.js("""(() => { const e = document.querySelector('#remember-days');
        e.value = %s; e.dispatchEvent(new Event('change', {bubbles: true})); })()""" % json.dumps(str(n)))
    b.wait("document.querySelector('#remember-days').value == %s"
           " && !document.querySelector('#remember-days').disabled" % json.dumps(str(n)),
           "the period saved", 30)
    # The server has it once the page is not busy (leaving earlier could drop the save).
    b.wait("document.querySelector('.settings-page .admin')?.dataset.busy == 'false'", "the save to finish", 30)
    b.close_settings()


def days_at_once(b, n):
    """Changes the days the moment the page shows the field, while Recovery
    still holds the account loading: the edit must be kept, not dropped."""
    b.open_settings("Users & invites")
    b.wait("document.querySelector('#remember-days') && !document.querySelector('#remember-days').disabled",
           "the Remember me field")
    b.js("""(() => { const e = document.querySelector('#remember-days');
        e.value = %s; e.dispatchEvent(new Event('change', {bubbles: true})); })()""" % json.dumps(str(n)))
    b.wait("!!document.querySelector('#recovery-state')", "Recovery to load", 60)
    b.wait("document.querySelector('.settings-page .admin')?.dataset.busy == 'false'", "the save to finish", 30)
    b.close_settings()


def sign_out(b):
    b.settings("Sign out")
    b.wait(f"{H1} == 'Sign in'", "signed out")


with Browser(1200, 800) as b:
    b.open()
    b.wait(f"{H1} == 'Sign in'", "the sign-in screen")
    label = b.wait(LABEL, "Remember me on the sign-in screen", 30)
    assert label == "Remember me for 30 days", label
    assert not b.js(BOX + ".checked"), "ticked by default"
    href = b.js("document.querySelector('#check-page').href")
    assert href.endswith("SERVER.md#checking-the-page-your-server-serves"), href
    b.shot("w20-1-sign-in.png")
    print("1 the sign-in screen offers Remember me for 30 days, and a link to check the page")

    b.js(BOX + ".click()")
    b.sign_in()
    c = None
    for _ in range(50):
        c = resume_cookie(b)
        if c and not c.get("session", True):
            break
        time.sleep(0.1)
    assert c and not c["session"], c
    left = c["expires"] - time.time()
    assert 29 * DAY < left <= 30 * DAY + 60, left
    assert c["httpOnly"], c
    print("2 ticked: the resume cookie outlives the browser, for %.1f days" % (left / DAY))

    href = b.js("document.querySelector('.statusbar #check-page')?.href")
    assert href and href.endswith("#checking-the-page-your-server-serves"), href
    b.admin("Server")
    cmd = b.wait("document.querySelector('#check-page-admin .mono')?.innerText", "the check command")
    assert cmd == "deploy/check-web.sh " + URL, cmd
    b.shot("w20-2-server.png")
    b.close_settings()
    print("3 the status bar links to the check; Server and updates shows:", cmd)

    # An edit made at once, while Recovery loads, is kept (it reaches the server).
    days_at_once(b, 14)
    b.call("Page.reload")
    b.wait(READY, "the page again")
    b.wait(f"{H1} == 'Locked'", "resumed, locked", 30)
    b.sign_in()
    b.admin("Sign-in")
    kept = b.js("document.querySelector('#remember-days').value")
    assert kept == "14", "an edit made while Recovery loaded was lost: " + repr(kept)
    b.close_settings()
    print("3b an edit made right after the page opened is kept:", kept, "days")

    # A shorter period applies to this browser at its next reload.
    days(b, 7)
    b.call("Page.reload")
    b.wait(READY, "the page again")
    b.wait(f"{H1} == 'Locked'", "resumed, locked", 30)
    for _ in range(50):
        c = resume_cookie(b)
        if c and c["expires"] - time.time() <= 7 * DAY + 60:
            break
        time.sleep(0.1)
    left = c["expires"] - time.time()
    assert 6 * DAY < left <= 7 * DAY + 60, left
    b.sign_in()
    print("4 the admin set 7 days: after a reload this browser has %.1f days left" % (left / DAY))

    # Off: the box goes away.
    days(b, 0)
    sign_out(b)
    assert resume_cookie(b) is None, "the cookie outlived signing out"
    b.call("Page.reload")
    b.wait(READY, "the page again")
    b.wait(f"{H1} == 'Sign in'", "the sign-in screen")
    b.wait("document.querySelector('#server-status')?.innerText.startsWith('Connected')", "the server's info")
    assert not b.js("!!" + BOX), "Remember me offered while off"
    print("5 turned off: signing out forgot the cookie, and the sign-in screen offers no Remember me")
    b.assert_clean("remember me")
print("w20_remember passed")
