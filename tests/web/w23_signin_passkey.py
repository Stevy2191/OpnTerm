# SPDX-License-Identifier: GPL-3.0-or-later
"""Sign-in passkeys (#70), with a virtual authenticator that has no PRF, as
Bitwarden: a wrong master password refused, a passkey added in Settings,
Account, signing in with it after the browser lost its session (no email,
no password, no code), the vault locked until the master password, the
admin's user list counting it, and a removed passkey refused.

WebAuthn needs a secure origin: run.sh points this test at localhost, not
127.0.0.1."""
import json
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import EMAIL, PASSWORD, Browser  # noqa: E402

DIALOG = "document.querySelector('.settings-page')"
HOSTS = "document.querySelectorAll('.host-row').length >= 6"
H1 = "document.querySelector('h1')?.innerText"

with Browser(1300, 900) as b:
    b.call("WebAuthn.enable")
    auth = b.call("WebAuthn.addVirtualAuthenticator", options={
        "protocol": "ctap2", "ctap2Version": "ctap2_1", "transport": "internal",
        "hasResidentKey": True, "hasUserVerification": True, "isUserVerified": True,
        "hasPrf": False, "automaticPresenceSimulation": True})["authenticatorId"]

    def add(password, name):
        b.open_settings("Account")
        b.wait("!!document.querySelector('#add-sign-in-passkey')", "the sign-in passkeys row")
        if not b.js("!!document.querySelector('#sign-in-passkey-form')"):
            b.js("document.querySelector('#add-sign-in-passkey').click()")
            b.wait("!!document.querySelector('#sign-in-passkey-form')", "the add form")
        b.js("""(() => { const f = document.querySelector('#sign-in-passkey-form');
            const n = f.querySelector('input[type=text]');
            n.value = %s; n.dispatchEvent(new Event('input', {bubbles: true}));
            f.querySelector('input[type=password]').value = %s;
            f.requestSubmit(); })()""" % (json.dumps(name), json.dumps(password)))

    error = lambda: b.js(DIALOG + "?.querySelector('.err')?.innerText || ''")

    b.open()
    b.wait("!!document.querySelector('#passkey-sign-in')", "the passkey button")
    b.sign_in()
    print("1 signed in with the password; the passkey button is offered")

    add("not the password", "Bitwarden")
    b.wait("(%s).toLowerCase().includes('password')" % ("(" + DIALOG + "?.querySelector('.err')?.innerText || '')"),
           "the wrong password refused", 30)
    assert b.call("WebAuthn.getCredentials", authenticatorId=auth)["credentials"] == []
    print("2 a wrong master password is refused before any passkey is made:", error()[:60])

    add(PASSWORD, "Bitwarden")
    b.wait(DIALOG + "?.querySelector('.passkey-list')?.innerText.includes('Bitwarden')",
           "the passkey listed", 30)
    creds = b.call("WebAuthn.getCredentials", authenticatorId=auth)["credentials"]
    assert len(creds) == 1 and creds[0]["rpId"] == "localhost" and creds[0]["isResidentCredential"], creds
    print("3 added with no PRF; one discoverable credential for", creds[0]["rpId"])

    b.admin("Users")
    b.wait(DIALOG + "?.querySelector('tr.user .passkeys')?.innerText.includes('1 passkey')",
           "the passkey counted in the user list")
    b.close_settings()
    print("4 the admin's user list shows 1 passkey")

    # The browser restarted: no session cookie. The passkey signs in, with
    # no email typed, and the vault waits for the master password.
    b.call("Network.clearBrowserCookies")
    b.open()
    b.wait("!!document.querySelector('#passkey-sign-in') && !document.querySelector('#passkey-sign-in').disabled",
           "the passkey button")
    signs = creds[0]["signCount"]
    b.js("document.querySelector('#passkey-sign-in').click()")
    b.wait(H1 + " == 'Locked'", "signed in and locked", 30)
    assert b.call("WebAuthn.getCredentials", authenticatorId=auth)["credentials"][0]["signCount"] > signs
    b.sign_in()
    print("5 signed in with the passkey, locked; the master password unlocked it")

    # Passkey unlock in this browser (#91): the master password once, then
    # the passkey's answer.
    b.open_settings("Account")
    b.wait("!!document.querySelector('.device-unlock-set-up') && !document.querySelector('.device-unlock-set-up').disabled",
           "the passkey unlock row")
    b.js("document.querySelector('.device-unlock-set-up').click()")
    b.wait("!!document.querySelector('#device-unlock-form')", "its form")
    b.js("""(() => { const f = document.querySelector('#device-unlock-form');
        f.querySelector('input[type=password]').value = %s; f.requestSubmit(); })()""" % json.dumps(PASSWORD))
    b.wait("!!document.querySelector('.device-unlock-off')", "passkey unlock on", 30)
    stored = b.js("""new Promise(ok => { const r = indexedDB.open('opnterm-device');
        r.onsuccess = () => r.result.transaction('keys').objectStore('keys').get('unlock').onsuccess =
            e => ok(e.target.result && e.target.result.extractable === false) })""", await_promise=True)
    assert stored is True, "this browser's own key is kept, not extractable"
    b.close_settings()
    print("6 passkey unlock turned on with the master password and the passkey (no PRF)")

    b.account("Lock")
    b.wait("!!document.querySelector('.device-unlock')", "the lock screen's passkey button")
    b.press(".device-unlock", "the passkey button to be ready")
    b.wait(HOSTS, "unlocked with the passkey", 30)
    print("7 the lock screen unlocked with the sign-in passkey, no master password")

    b.call("Network.clearBrowserCookies")
    b.open()
    b.wait("!!document.querySelector('#passkey-sign-in') && !document.querySelector('#passkey-sign-in').disabled",
           "the passkey button")
    assert "unlocks the vault in this browser too" in b.js("document.querySelector('.passkey-any').innerText")
    b.js("document.querySelector('#passkey-sign-in').click()")
    b.wait(HOSTS, "signed in and unlocked with the passkey", 30)
    print("8 a passkey sign-in opened the vault too: no email, no password, no code")

    b.open_settings("Account")
    b.wait(DIALOG + "?.querySelector('.passkey-list')?.innerText.includes('last used')", "last used shown")
    b.js("[...document.querySelectorAll('.passkey-list button')].find(x => x.innerText.trim() == 'Remove').click()")
    b.wait(DIALOG + "?.innerText.includes('Passkey removed')", "the passkey removed")
    b.close_settings()
    b.call("Network.clearBrowserCookies")
    b.open()
    b.wait("!!document.querySelector('#passkey-sign-in') && !document.querySelector('#passkey-sign-in').disabled",
           "the passkey button")
    b.js("document.querySelector('#passkey-sign-in').click()")
    b.wait("(document.querySelector('.banner.err')?.innerText || '').includes('not one this server knows')",
           "the removed passkey refused", 30)
    assert b.js(H1) == "Sign in"
    print("9 a removed passkey is refused:", b.js("document.querySelector('.banner.err').innerText")[:60])

    # Removing the passkey removed passkey unlock's server part: after the
    # password sign-in, the lock screen's button says so and turns it off.
    b.sign_in()
    b.account("Lock")
    b.wait("!!document.querySelector('.device-unlock')", "the lock screen's passkey button")
    b.press(".device-unlock", "the passkey button to be ready")
    b.wait("(document.querySelector('.banner.err, .err')?.innerText || '').includes('no longer works')",
           "passkey unlock gone", 30)
    assert not b.js("!!document.querySelector('.device-unlock')")
    print("10 with the passkey removed, passkey unlock is gone and says so")
    b.assert_clean("11", expected=("400", "401", "404", "invalid_credentials", "not one of this account"))
    assert EMAIL
