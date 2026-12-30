# SPDX-License-Identifier: GPL-3.0-or-later
"""Passkey unlock (phase W7), with the browser's virtual authenticators: an
authenticator without PRF refused, a wrong master password refused, set up,
unlock after locking and after a reload (#77), sign-in with no password when
the browser lost its session cookie, a passkey that is not there refused,
turning it off, and signing out removing it.

WebAuthn needs a secure origin: run.sh points this test at localhost, not
127.0.0.1."""
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import PASSWORD, Browser  # noqa: E402

DIALOG = "document.querySelector('.settings-page')"
HOSTS = "document.querySelectorAll('.host-row').length >= 6"

with Browser(1300, 900) as b:
    b.call("WebAuthn.enable")

    def authenticator(prf):
        return b.call("WebAuthn.addVirtualAuthenticator", options={
            "protocol": "ctap2", "ctap2Version": "ctap2_1", "transport": "internal",
            "hasResidentKey": True, "hasUserVerification": True, "isUserVerified": True,
            "hasPrf": prf, "automaticPresenceSimulation": True})["authenticatorId"]

    def remove(auth):
        b.call("WebAuthn.removeVirtualAuthenticator", authenticatorId=auth)

    def submit_password(pw):
        b.js(DIALOG + ".querySelector('input[type=password]').value = %s" % json.dumps(pw))
        b.js(DIALOG + ".querySelector('form').requestSubmit()")

    def open_dialog():
        # Settings, Account and security: the passkey's row.
        b.open_settings("Account")
        b.wait("!!document.querySelector('.passkey-set-up, .passkey-off')", "the passkey row")
        if b.js("!!document.querySelector('.passkey-set-up')"):
            b.js("document.querySelector('.passkey-set-up').click()")
            b.wait("!!document.querySelector('.setting-more.passkey form')", "the set-up form")

    error = lambda: b.js(DIALOG + "?.querySelector('.err')?.innerText || ''")
    offered = lambda: b.js("!!document.querySelector('.passkey-signin')")

    b.open()
    assert not offered()
    b.sign_in()
    print("1 no passkey yet; signed in with the password")

    no_prf = authenticator(False)
    open_dialog()
    submit_password(PASSWORD)
    b.wait("!!" + DIALOG + ".querySelector('.err')", "the refusal without PRF", 30)
    # The authenticator kept the passkey it made: the message says so.
    assert "PRF" in error() and "delete it" in error(), error()
    remove(no_prf)
    print("2 an authenticator without PRF is refused:", error()[:70])

    submit_password("not the password")
    b.wait(DIALOG + "?.querySelector('.err')?.innerText.toLowerCase().includes('password')", "the wrong password", 30)
    print("3 a wrong master password is refused")

    auth = authenticator(True)
    submit_password(PASSWORD)
    b.wait(DIALOG + "?.innerText.includes('On in this browser')", "the passkey set up", 30)
    creds = b.call("WebAuthn.getCredentials", authenticatorId=auth)["credentials"]
    assert len(creds) == 1 and creds[0]["rpId"] == "localhost", creds
    b.close_settings()
    print("4 set up; one credential for", creds[0]["rpId"])

    b.account("Lock")
    b.wait("!!document.querySelector('button.passkey-unlock')", "the passkey unlock button")
    signs = creds[0]["signCount"]
    b.press("button.passkey-unlock", "the passkey button to be ready")
    b.wait(HOSTS, "unlocked with the passkey", 30)
    assert b.call("WebAuthn.getCredentials", authenticatorId=auth)["credentials"][0]["signCount"] > signs
    print("5 locked, then unlocked with the passkey")

    # A reload keeps the session, locked (#77): the passkey unlocks it.
    b.open()
    b.wait("document.querySelector('h1')?.innerText == 'Locked'"
           " && !!document.querySelector('button.passkey-unlock')", "locked after a reload")
    b.press("button.passkey-unlock", "the passkey button to be ready")
    b.wait(HOSTS, "unlocked with the passkey after a reload", 30)
    print("6 after a reload, locked; unlocked with the passkey")

    # The browser restarted (no session cookie): the passkey signs in.
    b.call("Network.clearBrowserCookies")
    b.open()
    b.wait("!!document.querySelector('.passkey-signin')", "passkey sign-in offered")
    assert "admin@example.com" in b.js("document.querySelector('.passkey-signin').innerText")
    t0 = time.time()
    b.js("document.querySelector('.passkey-signin button').click()")
    b.wait(HOSTS, "signed in with the passkey", 60)
    print("6 without the cookie, signed in with the passkey in %.1fs" % (time.time() - t0))

    remove(auth)
    other = authenticator(True)
    b.account("Lock")
    b.wait("!!document.querySelector('button.passkey-unlock')", "locked")
    b.press("button.passkey-unlock", "the passkey button to be ready")
    b.wait("!!document.querySelector('.banner.err')", "the refusal", 30)
    assert b.js("document.querySelector('h1')?.innerText") == "Locked"
    remove(other)
    print("7 a passkey that is not there:", b.js("document.querySelector('.banner.err').innerText"))

    b.js("document.querySelector('form input[type=password]').value = %s" % json.dumps(PASSWORD))
    b.js("document.querySelector('form').requestSubmit()")
    b.wait(HOSTS, "unlocked with the password", 30)
    open_dialog()
    b.js("document.querySelector('.passkey-off').click()")
    b.wait("!!document.querySelector('.passkey-set-up')", "turned off")
    b.close_settings()
    b.open()
    time.sleep(0.5)
    assert not offered(), "still offered after turning it off"
    assert not b.js("!!document.querySelector('button.passkey-unlock')"), "unlock still offered"
    print("8 turned off: not offered after a reload")

    b.sign_in()
    auth = authenticator(True)
    open_dialog()
    submit_password(PASSWORD)
    b.wait(DIALOG + "?.innerText.includes('On in this browser')", "set up again", 30)
    b.close_settings()
    b.account("Sign out")
    b.wait("document.querySelector('h1')?.innerText == 'Sign in'", "signed out")
    time.sleep(0.5)
    assert not offered()
    b.open()
    time.sleep(0.5)
    assert not offered(), "offered after signing out"
    print("9 signing out removes it")
    b.assert_clean("10")
