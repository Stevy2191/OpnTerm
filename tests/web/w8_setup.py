# SPDX-License-Identifier: GPL-3.0-or-later
"""First set-up on the server's web page (phase 1a): the setup link the
server printed opens "Create the admin account" (the token after `#` is
taken out of the address bar), a short password refused, the recovery key
shown once, two-factor offered and set up with the authenticator's QR code,
the first workspace made, and signing in again with a code. Runs on a server
with no account (run.sh does not seed it)."""
import base64
import hashlib
import hmac
import json
import os
import re
import struct
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import URL, Browser  # noqa: E402

TOKEN = os.environ["OPNTERM_SETUP_TOKEN"]
EMAIL = "admin@example.com"
PASSWORD = "set-up test master password"
H1 = "document.querySelector('h1')?.innerText"


def totp(secret, step):
    key = base64.b32decode(secret.replace(" ", "").upper() + "=" * (-len(secret) % 8))
    mac = hmac.new(key, struct.pack(">Q", step), hashlib.sha1).digest()
    o = mac[-1] & 0x0F
    return "%06d" % ((struct.unpack(">I", mac[o:o + 4])[0] & 0x7FFFFFFF) % 1000000)


def fill(b, selector, value, index=0):
    b.js("""(() => { const e = document.querySelectorAll(%s)[%d];
        e.value = %s; e.dispatchEvent(new Event('input', {bubbles: true})); })()"""
         % (json.dumps(selector), index, json.dumps(value)))


with Browser(1100, 800) as b:
    b.call("Browser.grantPermissions", origin=URL,
           permissions=["clipboardReadWrite", "clipboardSanitizedWrite"])
    # The server's address with the token after `#`, as the installer prints it.
    b.call("Page.navigate", url=f"{URL}/#setup={TOKEN}")
    b.wait(f"{H1} == 'Create the admin account'", "the set-up screen")
    href = b.js("location.href")
    assert "/app/" in href and TOKEN not in href, href
    assert b.js("document.querySelectorAll('input[type=text]').length") == 0, "asked for the token"
    print("1 set-up screen; the token left the address bar:", href)
    b.shot("w8-1-create.png")

    fill(b, "input[type=email]", EMAIL)
    fill(b, "input[type=password]", "short", 0)
    fill(b, "input[type=password]", "short", 1)
    b.js("document.querySelector('form button[type=submit]').click()")
    err = b.wait("document.querySelector('.banner.err')?.innerText", "the password error")
    assert "12 characters" in err, err
    print("2 a short password:", err)

    fill(b, "input[type=password]", PASSWORD, 0)
    fill(b, "input[type=password]", PASSWORD, 1)
    b.js("document.querySelector('form button[type=submit]').click()")
    b.wait(f"{H1} == 'Save your recovery key'", "the recovery key", 60)
    key = b.js("document.querySelector('#recovery-key').innerText")
    assert re.fullmatch(r"[0-9A-Z]{4}(-[0-9A-Z]{1,4}){13}", key), key
    assert b.js("[...document.querySelectorAll('button')].find(x => x.innerText == 'Continue').disabled")
    print("3 recovery key shown, Continue waits for the checkbox")
    b.shot("w8-2-recovery.png")

    b.js("document.querySelector('label.check input').click()")
    b.click("button", "Continue")
    b.wait("!!document.querySelector('#two-factor-title')", "the two-factor offer", 30)
    print("4 vault shown; two-factor offered")

    fill(b, ".dialog input[type=password]", PASSWORD)
    b.js("document.querySelector('.dialog form button[type=submit]').click()")
    b.wait("document.querySelector('img.qr')?.complete", "the QR code", 60)
    secret = b.js("document.querySelector('#totp-secret').innerText")
    print("5 QR code and key shown")
    b.shot("w8-3-two-factor.png")

    step = int(time.time()) // 30
    fill(b, ".dialog input[inputmode=numeric]", totp(secret, step))
    b.js("document.querySelector('.dialog form button[type=submit]').click()")
    b.wait("document.querySelectorAll('#recovery-codes li').length == 10", "the recovery codes")
    b.js("document.querySelector('.dialog label.check input').click()")
    b.click(".dialog button", "Continue")
    b.wait("!document.querySelector('.dialog')", "the dialog closing")
    print("6 two-factor on, 10 recovery codes shown")

    # The first workspace: hosts can be added at once.
    b.click(".toolbar button", "New host")
    b.wait("!!document.querySelector('.details form, .details input')", "the host editor")
    assert not b.js("!!document.querySelector('.banner.err')"), b.js("document.querySelector('.banner.err')?.innerText")
    print("7 the first workspace takes hosts")
    b.shot("w8-4-vault.png")

    b.click("header button", "Sign out")
    b.wait(f"{H1} == 'Sign in'", "signed out")
    b.js("""(() => { const e = document.querySelector('input[type=email]');
        e.value = %s; e.dispatchEvent(new Event('input', {bubbles: true}));
        document.querySelector('input[type=password]').value = %s;
        document.querySelector('form button[type=submit]').click(); })()"""
         % (json.dumps(EMAIL), json.dumps(PASSWORD)))
    b.wait(f"{H1} == 'Two-factor sign-in'", "the code screen", 60)
    fill(b, "input[inputmode=numeric]", totp(secret, step + 1))
    b.js("document.querySelector('form button[type=submit]').click()")
    b.wait("!!document.querySelector('.vault')", "the vault", 30)
    print("8 signed in again with a code")

    # The server has its admin now: its address shows the sign-in.
    b.call("Page.navigate", url=f"{URL}/")
    b.wait(f"{H1} == 'Sign in'", "the sign-in screen")
    print("9 set-up is over: the address shows Sign in")
    b.assert_clean("set-up")
print("w8_setup passed")
