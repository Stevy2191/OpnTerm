# SPDX-License-Identifier: GPL-3.0-or-later
"""Unlock with the account, with a virtual authenticator that has no PRF,
as Bitwarden: off until an admin allows it; turned on in Settings, Account
and security with the master password once; then a passkey sign-in in a
browser that never had it set up opens the vault, and the lock screen
asks for a passkey; turned off, a passkey sign-in ends locked again.

WebAuthn needs a secure origin, and this needs a sessions key: run.sh
gives this test both."""
import json
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import PASSWORD, Browser  # noqa: E402

DIALOG = "document.querySelector('.settings-page')"
HOSTS = "document.querySelectorAll('.host-row').length >= 6"
H1 = "document.querySelector('h1')?.innerText"
PASSKEY = ("!!document.querySelector('#passkey-sign-in') && "
           "!document.querySelector('#passkey-sign-in').disabled")

with Browser(1300, 900) as b:
    b.call("WebAuthn.enable")
    b.call("WebAuthn.addVirtualAuthenticator", options={
        "protocol": "ctap2", "ctap2Version": "ctap2_1", "transport": "internal",
        "hasResidentKey": True, "hasUserVerification": True, "isUserVerified": True,
        "hasPrf": False, "automaticPresenceSimulation": True})

    b.open()
    b.sign_in()
    # Not offered until an admin allows it.
    b.open_settings("Account")
    b.wait("!!document.querySelector('#add-sign-in-passkey')", "the sign-in passkeys row")
    assert not b.js("!!document.querySelector('.account-unlock-set-up')")
    b.js("document.querySelector('#add-sign-in-passkey').click()")
    b.wait("!!document.querySelector('#sign-in-passkey-form')", "the add form")
    b.js("""(() => { const f = document.querySelector('#sign-in-passkey-form');
        const n = f.querySelector('input[type=text]');
        n.value = 'Bitwarden'; n.dispatchEvent(new Event('input', {bubbles: true}));
        f.querySelector('input[type=password]').value = %s;
        f.requestSubmit(); })()""" % json.dumps(PASSWORD))
    b.wait(DIALOG + "?.querySelector('.passkey-list')?.innerText.includes('Bitwarden')",
           "the passkey listed", 30)
    print("1 a sign-in passkey added (no PRF); unlock with the account not offered yet")

    b.admin("Sign-in")
    b.wait("!!document.querySelector('#account-unlock') && !document.querySelector('#account-unlock').disabled",
           "the admin's switch")
    assert not b.js("document.querySelector('#account-unlock').checked")
    b.js("document.querySelector('#account-unlock').click()")
    b.wait("document.querySelector('#account-unlock').checked && "
           "document.querySelector('.settings-page .admin')?.dataset.busy == 'false'", "allowed")
    b.close_settings()
    # The page learns it from the server's info, as a new visit would.
    b.open()
    b.sign_in()
    print("2 an admin allowed it (Sign-in and security)")

    b.open_settings("Account")
    b.wait("!!document.querySelector('.account-unlock-set-up') && "
           "!document.querySelector('.account-unlock-set-up').disabled", "the row")
    b.js("document.querySelector('.account-unlock-set-up').click()")
    b.wait("!!document.querySelector('#account-unlock-form')", "its form")
    assert "could read your hosts" in b.js("document.querySelector('#account-unlock-form').innerText")
    b.js("""(() => { const f = document.querySelector('#account-unlock-form');
        f.querySelector('input[type=password]').value = 'not the password'; f.requestSubmit(); })()""")
    b.wait("(%s?.querySelector('.err')?.innerText || '').length > 0" % DIALOG, "the wrong password refused", 30)
    b.js("""(() => { const f = document.querySelector('#account-unlock-form');
        f.querySelector('input[type=password]').value = %s; f.requestSubmit(); })()""" % json.dumps(PASSWORD))
    b.wait("!!document.querySelector('.account-unlock-off')", "turned on", 30)
    b.shot("w27-1-on.png")
    b.close_settings()
    print("3 turned on with the master password (a wrong one refused), with the warning shown")

    # Another browser, in effect: no cookies, nothing kept in this one.
    b.call("Network.clearBrowserCookies")
    b.js("localStorage.clear()")
    b.js("indexedDB.deleteDatabase('opnterm-device')")
    b.open()
    b.wait(PASSKEY, "the passkey button")
    b.js("document.querySelector('#passkey-sign-in').click()")
    b.wait(HOSTS, "signed in and unlocked with the passkey", 30)
    print("4 a passkey sign-in in a fresh browser opened the vault: no email, no password, no code")

    b.account("Lock")
    b.wait("!!document.querySelector('.account-unlock')", "the lock screen's passkey button")
    b.press(".account-unlock", "the passkey button to be ready")
    b.wait(HOSTS, "unlocked with the passkey", 30)
    print("5 the lock screen unlocked with the passkey")

    # Refreshed, and the server's info comes after the session: the lock
    # screen waits for it, it does not take "not known yet" for "off".
    slow = b.call("Page.addScriptToEvaluateOnNewDocument", source="""(() => {
        // Every screen shown on the way.
        window.__titles = [];
        new MutationObserver(() => {
            const t = document.querySelector('.screen h1')?.innerText;
            if (t && window.__titles.at(-1) != t) { window.__titles.push(t); }
        }).observe(document, {childList: true, subtree: true});
        const f = window.fetch;
        window.fetch = async (...a) => {
            const url = a[0]?.url ?? String(a[0]);
            if (url.endsWith('/info')) {
                window.__slow = true;
                await new Promise(r => setTimeout(r, 4000));
            }
            return f.apply(window, a);
        }; })()""")
    b.open()
    b.wait(H1 + " == 'Locked'", "locked after a refresh", 30)
    assert b.js("window.__slow === true"), "the server's info was not held back"
    # Still signed in: the sign-in screen, with its passkey button, must not
    # flash by first.
    titles = b.js("window.__titles")
    assert titles == ["Locked"], "screens shown on the way: %s" % titles
    assert not b.js("!!document.querySelector('.passkey-hint')"), "a hint before it is known"
    b.wait("!!document.querySelector('.account-unlock')", "the passkey button after a refresh", 15)
    b.call("Page.removeScriptToEvaluateOnNewDocument", identifier=slow["identifier"])
    b.shot("w27-2-locked.png")
    b.press(".account-unlock", "the passkey button to be ready")
    b.wait(HOSTS, "unlocked with the passkey after a refresh", 30)
    print("6 after a refresh too, also when the server's info comes late; no sign-in screen flashes by")

    b.open_settings("Account")
    b.wait("!!document.querySelector('.account-unlock-off')", "the row, on")
    b.js("document.querySelector('.account-unlock-off').click()")
    b.wait("!!document.querySelector('.account-unlock-set-up')", "turned off")
    b.close_settings()
    b.call("Network.clearBrowserCookies")
    b.open()
    b.wait(PASSKEY, "the passkey button")
    b.js("document.querySelector('#passkey-sign-in').click()")
    b.wait(H1 + " == 'Locked'", "signed in and locked", 30)
    assert not b.js("!!document.querySelector('.account-unlock')")
    b.wait("(document.querySelector('.passkey-hint')?.innerText || '').includes('Account and security')",
           "where to turn it on", 15)
    b.shot("w27-3-hint.png")
    print("7 turned off: a passkey sign-in ends locked, and the lock screen says where to turn it on")
    b.assert_clean("8", expected=("400", "401", "invalid_credentials"))
