# SPDX-License-Identifier: GPL-3.0-or-later
"""First set-up on the server's web page (phase 1a): the setup link the
server printed opens "Create the admin account" (the token after `#` is
taken out of the address bar), a short password refused, the recovery key
shown once, two-factor offered and set up with the authenticator's QR code,
the first workspace made, and signing in again with a code; then the master
password changed and two-factor turned off in the browser, and signing in with
the new password. Runs on a server with no account (run.sh does not seed it)."""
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
    recovery_code = b.js("document.querySelector('#recovery-codes li').innerText")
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

    # Changing the master password in the browser.
    NEW = "changed test master password"
    b.click("header button", "Account")
    b.wait("!!document.querySelector('#account-title')", "the account dialog")
    b.click(".dialog button", "Change master password\u2026")
    b.wait("!!document.querySelector('.account-form')", "the password form")
    for i, v in enumerate([PASSWORD, NEW, NEW + " typo"]):
        fill(b, ".account-form input[type=password]", v, i)
    b.js("document.querySelector('.account-form button[type=submit]').click()")
    err = b.wait("document.querySelector('.dialog .err')?.innerText", "the mismatch")
    print("10 a mistyped new password:", err)
    for i, v in enumerate(["not the password at all", NEW, NEW]):
        fill(b, ".account-form input[type=password]", v, i)
    b.js("document.querySelector('.account-form button[type=submit]').click()")
    err = b.wait("document.querySelector('.dialog .err')?.innerText", "the wrong password", 60)
    assert "current master password" in err, err
    for i, v in enumerate([PASSWORD, NEW, NEW]):
        fill(b, ".account-form input[type=password]", v, i)
    b.js("document.querySelector('.account-form button[type=submit]').click()")
    ok = b.wait("document.querySelector('.dialog p.ok')?.innerText", "the password changed", 90)
    assert ok.startswith("Master password changed"), ok
    print("11 a wrong current password refused; changed:", ok.split(".")[0])

    # Turning two-factor off: the password and a code.
    b.click(".dialog button", "Turn off\u2026")
    b.wait("!!document.querySelector('.account-form')", "the two-factor form")
    fill(b, ".account-form input[type=password]", NEW)
    # A recovery code works too (a fresh time-based code may share the step
    # used to sign in, which the server refuses to reuse).
    fill(b, ".account-form input[autocomplete=one-time-code]", recovery_code)
    b.js("document.querySelector('.account-form button[type=submit]').click()")
    b.wait("document.querySelector('.dialog p.ok')?.innerText == 'Two-factor sign-in is off.'", "two-factor off", 60)
    b.wait("!![...document.querySelectorAll('.dialog button')].find(x => x.innerText == 'Set up two-factor')",
           "the set-up button back")
    b.click(".dialog button", "Close")
    print("12 two-factor turned off in the browser, with a recovery code")

    # Signing in again: the old password no longer works, the new one does,
    # without a code.
    b.click("header button", "Sign out")
    b.wait(f"{H1} == 'Sign in'", "signed out")

    def sign_in(pw):
        b.js("""(() => { const e = document.querySelector('input[type=email]');
            e.value = %s; e.dispatchEvent(new Event('input', {bubbles: true}));
            document.querySelector('input[type=password]').value = %s;
            document.querySelector('form button[type=submit]').click(); })()"""
             % (json.dumps(EMAIL), json.dumps(pw)))

    sign_in(PASSWORD)
    err = b.wait("document.querySelector('.banner.err')?.innerText", "the old password refused", 60)
    sign_in(NEW)
    b.wait("!!document.querySelector('.vault')", "the vault with the new password", 60)
    print("13 the old password refused (%s); the new one signs in" % err.split(".")[0])

    # Forgot master password: the recovery key from step 3 sets a new one.
    THIRD = "third test master password"
    b.click("header button", "Sign out")
    b.wait(f"{H1} == 'Sign in'", "signed out")
    b.click("button", "Forgot master password?")
    b.wait(f"{H1} == 'Forgot master password'", "the reset screen")
    fill(b, "input[type=email]", EMAIL)
    fill(b, "input[type=password]", "AAAA-" + key[5:], 0)
    fill(b, "input[type=password]", THIRD, 1)
    fill(b, "input[type=password]", THIRD, 2)
    b.js("document.querySelector('form button[type=submit]').click()")
    err = b.wait("document.querySelector('.banner.err')?.innerText", "a wrong recovery key refused", 60)
    fill(b, "input[type=password]", key, 0)
    fill(b, "input[type=password]", THIRD, 1)
    fill(b, "input[type=password]", THIRD, 2)
    b.js("document.querySelector('form button[type=submit]').click()")
    b.wait(f"{H1} == 'Save your new recovery key'", "the new recovery key", 90)
    new_key = b.js("document.querySelector('#recovery-key').innerText")
    assert re.fullmatch(r"[0-9A-Z]{4}(-[0-9A-Z]{1,4}){13}", new_key) and new_key != key, new_key
    b.js("document.querySelector('label.check input').click()")
    b.click("button", "Continue")
    b.wait(f"{H1} == 'Sign in'", "back to sign in")
    note = b.js("document.querySelector('#signin-note')?.innerText")
    assert "reset" in note, note
    sign_in(NEW)
    b.wait("document.querySelector('.banner.err')?.innerText", "the old password refused", 60)
    sign_in(THIRD)
    b.wait("!!document.querySelector('.vault')", "the vault after the reset", 60)
    print("14 a wrong recovery key refused (%s); reset with the right one, a new key shown, signed in"
          % err.split(".")[0])

    # The server has its admin now: its address shows the sign-in.
    b.call("Page.navigate", url=f"{URL}/")
    b.wait(f"{H1} == 'Sign in'", "the sign-in screen")
    print("15 set-up is over: the address shows Sign in")

    # Admin account recovery: off until the admin turns it on (with the
    # master password); an invited person is told, with the key's
    # fingerprint, before taking part; they forget everything and ask; the
    # admin approves and gets a one-time code; the code sets a new password.
    def sign_in_as(email, pw):
        b.js("""(() => { const e = document.querySelector('input[type=email]');
            e.value = %s; e.dispatchEvent(new Event('input', {bubbles: true}));
            document.querySelector('input[type=password]').value = %s;
            document.querySelector('form button[type=submit]').click(); })()"""
             % (json.dumps(email), json.dumps(pw)))

    def admin_tab(name):
        # The area may still be loading (it starts on Users): wait, then
        # click until the tab shows.
        b.wait("document.querySelector('.admin')?.dataset.busy == 'false'", "the admin area", 60)
        for _ in range(20):
            b.click(".admin-tabs button", name)
            if b.js(f"document.querySelector('.admin-tabs .seg.current')?.innerText == {json.dumps(name)}"):
                return
            b.js("new Promise(r => setTimeout(r, 200))", await_promise=True)
        raise AssertionError("the %s tab did not open" % name)

    sign_in_as(EMAIL, THIRD)
    b.wait("!!document.querySelector('.vault')", "the vault", 60)
    b.js("window.confirm = () => true")
    b.click("header button", "Admin")
    b.wait(f"{H1} == 'Server admin'", "the admin area")
    admin_tab("Recovery")
    state = b.wait("document.querySelector('#recovery-state')?.innerText", "the recovery state", 30)
    assert state.startswith("Off."), state
    fill(b, "#admin-recovery input[type=password]", "not the password at all")
    b.js("document.querySelector('#recovery-enable').click()")
    err = b.wait("document.querySelector('.banner.err')?.innerText", "a wrong password refused", 60)
    fill(b, "#admin-recovery input[type=password]", THIRD)
    b.js("document.querySelector('#recovery-enable').click()")
    state = b.wait("(document.querySelector('#recovery-state')?.innerText || '').startsWith('On.') && "
                   "document.querySelector('#recovery-state').innerText", "recovery on", 90)
    assert "1 of 1 accounts" in state, state
    fp = b.js("document.querySelector('#recovery-fingerprint').innerText")
    assert re.fullmatch(r"([0-9A-F]{4} ){7}[0-9A-F]{4}", fp), fp
    b.wait("!document.querySelector('.signin-anim')", "the animation to end", 30)
    b.shot("w8-5-recovery-on.png")
    print("16 admin recovery: a wrong password refused (%s); on, fingerprint %s"
          % (err.split(".")[0], fp))

    admin_tab("Invites")
    b.js("document.querySelector('#create-invite').click()")
    invite = b.wait("document.querySelector('#invite-web')?.value", "the invite link")
    b.click("header button", "Sign out")
    b.wait(f"{H1} == 'Sign in'", "signed out")
    PERSON = "person@example.com"
    PERSON_PW = "the invited person's password"
    b.call("Page.navigate", url=invite)
    b.wait(f"({H1} || '').startsWith('Create')", "the invite's create screen")
    fill(b, "input[type=email]", PERSON)
    fill(b, "input[type=password]", PERSON_PW, 0)
    fill(b, "input[type=password]", PERSON_PW, 1)
    b.js("document.querySelector('form button[type=submit]').click()")
    b.wait(f"{H1} == 'Save your recovery key'", "the person's recovery key", 60)
    b.js("document.querySelector('label.check input').click()")
    b.click("button", "Continue")
    told = b.wait("document.querySelector('#admin-notice')?.innerText", "the admin recovery notice", 30)
    assert "can read your vault" in told, told
    assert b.js("document.querySelector('#admin-notice-fingerprint').innerText") == fp
    b.wait("!document.querySelector('.signin-anim')", "the animation to end", 30)
    b.shot("w8-6-notice.png")
    b.js("document.querySelector('#admin-notice-ok').click()")
    b.wait("!document.querySelector('#admin-notice')", "the notice closing", 30)
    b.js("document.querySelector('.dialog button.secondary')?.click()")
    print("17 the invited person was told, with the same fingerprint, and takes part")

    b.click("header button", "Sign out")
    b.wait(f"{H1} == 'Sign in'", "signed out")
    b.click("button", "Forgot master password?")
    b.wait(f"{H1} == 'Forgot master password'", "the reset screen")
    fill(b, "input[type=email]", PERSON)
    b.js("document.querySelector('#ask-admin').click()")
    asked = b.wait("document.querySelector('#ask-admin-note')?.innerText", "the request sent")
    print("18 asked an admin:", asked.split(".")[0])

    b.click("button", "Back to sign in")
    b.wait(f"{H1} == 'Sign in'", "the sign-in screen")
    sign_in_as(EMAIL, THIRD)
    b.wait("!!document.querySelector('.vault')", "the admin's vault", 60)
    b.js("window.confirm = () => true")
    b.click("header button", "Admin")
    b.wait(f"{H1} == 'Server admin'", "the admin area")
    admin_tab("Recovery")
    b.wait("document.querySelectorAll('#recovery-requests button.approve').length == 1", "the request", 30)
    assert PERSON in b.js("document.querySelector('#recovery-requests').innerText")
    assert "2 of 2 accounts" in b.js("document.querySelector('#recovery-state').innerText")
    b.js("document.querySelector('#recovery-requests button.approve').click()")
    code = b.wait("document.querySelector('#recovery-code p.mono')?.innerText", "the one-time code", 60)
    assert re.fullmatch(r"[0-9A-Z]{4}(-[0-9A-Z]{1,4}){13}", code), code
    b.wait("!document.querySelector('.signin-anim')", "the animation to end", 30)
    b.shot("w8-7-code.png")
    print("19 the admin approved: a one-time code")

    b.click("header button", "Sign out")
    b.wait(f"{H1} == 'Sign in'", "signed out")
    b.click("button", "Forgot master password?")
    b.wait(f"{H1} == 'Forgot master password'", "the reset screen")
    RESTORED = "the person's password after recovery"
    fill(b, "input[type=email]", PERSON)
    fill(b, "input[type=password]", code, 0)
    fill(b, "input[type=password]", RESTORED, 1)
    fill(b, "input[type=password]", RESTORED, 2)
    b.js("document.querySelector('form button[type=submit]').click()")
    b.wait(f"{H1} == 'Save your new recovery key'", "the new recovery key", 90)
    b.js("document.querySelector('label.check input').click()")
    b.click("button", "Continue")
    b.wait(f"{H1} == 'Sign in'", "back to sign in")
    sign_in_as(PERSON, RESTORED)
    b.wait("!!document.querySelector('.vault')", "the person's vault after recovery", 60)
    assert not b.js("!!document.querySelector('#admin-notice')"), "told twice"
    print("20 the code set a new password; signed in, not told again")
    # The one console error: the 401 of the old password, typed on purpose.
    b.assert_clean("set-up", expected=["401 (Unauthorized)"])
print("w8_setup passed")
