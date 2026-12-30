# SPDX-License-Identifier: GPL-3.0-or-later
"""The installer's admin account (server-web plan 5b to 5d): run.sh makes it
with `opnterm-server create-admin` instead of seeding. The sign-in screen
takes a user name; the temporary password leads to "Choose your master
password" (a short one refused), then the recovery key and the vault. The
temporary password then stops working, the master password signs in with
the user name or the email, and the user name is changed in Settings,
Account, after which the new one signs in."""
import json
import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import Browser  # noqa: E402

TEMP = os.environ["OPNTERM_TEMP_PASSWORD"]
PASSWORD = "installer admin master password"
H1 = "document.querySelector('h1')?.innerText"
ERR = "document.querySelector('.banner.err')?.innerText"


def fill(b, selector, value, index=0):
    b.js("""(() => { const e = document.querySelectorAll(%s)[%d];
        e.value = %s; e.dispatchEvent(new Event('input', {bubbles: true})); })()"""
         % (json.dumps(selector), index, json.dumps(value)))


def sign_in(b, name, password):
    b.wait(f"{H1} == 'Sign in' && !document.querySelector('form button[type=submit]').disabled",
           "the sign-in screen", 30)
    fill(b, "#signin-name", name)
    fill(b, "input[type=password]", password)
    b.js("document.querySelector('form button[type=submit]').click()")


def sign_out(b):
    b.settings("Sign out")
    b.wait(f"{H1} == 'Sign in'", "signed out")


with Browser(1100, 800) as b:
    b.open()
    b.wait(f"{H1} == 'Sign in'", "the sign-in screen")
    label = b.js("document.querySelector('#signin-name').parentElement.innerText.trim()")
    assert label == "Email or user name", label
    assert b.js("document.querySelector('#signin-name').type") == "text"
    note = b.js("document.querySelector('form .first-time').textContent")
    assert "temporary password the installer printed" in note, note
    print("1 the sign-in screen takes an email or a user name")

    sign_in(b, "Admin", TEMP)
    b.wait(f"{H1} == 'Choose your master password'", "the master password screen", 60)
    b.shot("w22-1-choose.png")
    fill(b, "input[type=password]", "short", 0)
    fill(b, "input[type=password]", "short", 1)
    b.js("document.querySelector('form button[type=submit]').click()")
    err = b.wait(ERR, "the short password refused")
    assert "12 characters" in err, err
    print("2 the temporary password leads to choosing the master password; a short one:", err)

    fill(b, "input[type=password]", PASSWORD, 0)
    fill(b, "input[type=password]", PASSWORD, 1)
    b.js("document.querySelector('form button[type=submit]').click()")
    b.wait(f"{H1} == 'Save your recovery key'", "the recovery key", 60)
    key = b.js("document.querySelector('#recovery-key').innerText")
    assert re.fullmatch(r"[0-9A-Z]{4}(-[0-9A-Z]{1,4}){13}", key), key
    b.js("document.querySelector('label.check input').click()")
    b.click("button", "Continue")
    b.wait("!!document.querySelector('#two-factor-title')", "the two-factor offer", 30)
    b.js("[...document.querySelectorAll('.dialog button')].find(x => /later|not now|close/i.test(x.innerText))?.click()")
    b.wait("!!document.querySelector('.sidebar')", "the vault", 30)
    print("3 recovery key shown, then the vault, with two-factor offered")

    b.open_settings("Account")
    name = b.wait("document.querySelector('.account-username')?.innerText", "the user name")
    assert name == "admin", name
    email = b.js("document.querySelector('.account-email').innerText")
    assert email == "admin@example.com", email
    b.shot("w22-2-account.png")
    b.close_settings()
    print("4 Settings, Account shows the user name", name, "and", email)

    sign_out(b)
    sign_in(b, "admin", TEMP)
    err = b.wait(ERR, "the temporary password refused", 60)
    assert "Wrong email, user name or master password" in err, err
    print("5 the temporary password no longer works:", err)
    sign_in(b, "admin@example.com", PASSWORD)
    b.wait("!!document.querySelector('.sidebar')", "the vault", 60)
    print("6 the master password signs in with the email")

    b.open_settings("Account")
    b.wait("!!document.querySelector('#change-username')", "the Change button")
    b.js("document.querySelector('#change-username').click()")
    b.wait("!!document.querySelector('#username-form')", "the user name form")
    fill(b, "#username-form input", "bad name")
    b.js("document.querySelector('#username-form button[type=submit]').click()")
    err = b.wait("document.querySelector('.settings-page .err')?.innerText", "a bad user name")
    assert "letters, digits" in err, err
    fill(b, "#username-form input", "Ops.Admin")
    b.js("document.querySelector('#username-form button[type=submit]').click()")
    b.wait("document.querySelector('.account-username')?.innerText == 'ops.admin'", "the new user name", 30)
    b.close_settings()
    print("7 a bad user name refused; changed to ops.admin")

    sign_out(b)
    sign_in(b, "admin", PASSWORD)
    err = b.wait(ERR, "the old user name refused", 60)
    assert "Wrong email, user name or master password" in err, err
    sign_in(b, "ops.admin", PASSWORD)
    b.wait("!!document.querySelector('.sidebar')", "the vault", 60)
    print("8 the old user name no longer signs in; the new one does")
    b.assert_clean("installer admin", expected=["401"])
print("w22_installer_admin passed")
