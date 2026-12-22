# SPDX-License-Identifier: GPL-3.0-or-later
"""The page hands an account's workspaces to the server (#131): it asks
once after unlock, with the server's key; "Not now" leaves a note with a
way back; "Hand over" clears it. The admin's user list says who has not
switched over yet."""
import json
import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import Browser  # noqa: E402

NOT_MOVED = "Unlock once in the app to switch over."
QUESTION = "Hand your server workspaces to this server? Its key: "
ASKED = "!!document.querySelector('.modal.confirm')"
TITLE = "document.querySelector('.modal.confirm .modal-title')?.innerText"
NOTE = "document.querySelector('.hand-over-note')?.innerText || ''"

with Browser(1300, 900) as b:
    b.open()
    b.js("window.__autoconfirm = false")
    b.sign_in()
    b.wait(ASKED, "the question", 30)
    title = b.js(TITLE)
    assert re.fullmatch(re.escape(QUESTION) + r"SHA256:[A-Za-z0-9+/]{43}", title), title
    assert b.js("document.querySelector('.confirm-yes').innerText") == "Hand over"
    assert "can then read the hosts and logins" in b.js("document.querySelector('.confirm-yes').closest('.modal').innerText"), \
        "the question does not say what the server gets"
    b.shot("w16-question")
    print("1 asked with the server's key, over a vault that already shows")

    b.js("__click('.modal.confirm button', 'Not now')")
    b.wait(NOTE + " && !" + ASKED, "the note")
    assert NOT_MOVED in b.js(NOTE), b.js(NOTE)
    b.shot("w16-note")
    b.js("__click('.hand-over-note button', 'Switch over\u2026')")
    b.wait(ASKED, "asked again", 30)
    print("2 Not now: a note, and a way back")

    b.js("document.querySelector('.confirm-yes').click()")
    b.wait("!" + ASKED + " && !document.querySelector('.hand-over-note')", "handed over", 30)
    b.wait("!document.body.innerText.includes(%s)" % json.dumps(NOT_MOVED), "the Dashboard to follow")
    assert b.js("document.querySelectorAll('.host-row').length") >= 6
    b.open()
    b.js("window.__autoconfirm = false")
    b.sign_in()
    b.wait("document.querySelector('.sync-dot, #server-status, .statusbar') && true", "the page")
    assert not b.js(ASKED), "asked again after the hand-over"
    print("3 handed over; the hosts open, and it isn't asked again")

    b.admin("Users")
    row = "[...document.querySelectorAll('tr.user')].find(r => r.dataset.email == %s)?.innerText"
    b.wait(row % json.dumps("second@example.com"), "the second account")
    assert NOT_MOVED in b.js(row % json.dumps("second@example.com"))
    assert NOT_MOVED not in b.js(row % json.dumps("admin@example.com"))
    b.shot("w16-users")
    print("4 the admin sees who has not switched over")
