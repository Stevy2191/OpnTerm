# SPDX-License-Identifier: GPL-3.0-or-later
"""Undoing a server update from the page: "Go back" is there only when the
host has a backup from before an update; it says what is undone, asks the
host for that version alone, and shows how it went."""
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import Browser  # noqa: E402

UPDATE = os.path.join(os.environ["OPNTERM_DATA"], "update")
ASKED = "!!document.querySelector('.modal.confirm')"
TEXT = "document.querySelector('.modal.confirm')?.innerText"
RUN = "document.querySelector('#update-run')?.innerText || ''"


def put(name, text):
    path = os.path.join(UPDATE, name)
    with open(path + ".new", "w") as f:
        f.write(text)
    os.replace(path + ".new", path)


def server_page(b):
    b.admin("Server")
    b.wait("document.querySelector('#server-version')?.innerText", "the version")


os.makedirs(UPDATE, exist_ok=True)
now = int(time.time())
with Browser(1300, 900) as b:
    b.open()
    b.js("window.__autoconfirm = false")
    b.sign_in()
    server_page(b)
    assert not b.js("!!document.querySelector('#go-back')"), "nothing to go back to yet"
    print("1 no backup from before an update: no button")

    put("updater", "1")
    put("rollback", json.dumps({"version": "0.0.9", "at": now - 3600}))
    put("status", json.dumps({"state": "done", "version": "0.1.0", "at": now - 3500}))
    b.open()
    b.js("window.__autoconfirm = false")
    b.sign_in()
    server_page(b)
    b.wait("document.querySelector('#go-back')?.innerText == 'Go back to 0.0.9\u2026'", "the button")
    b.js("document.querySelector('#go-back').scrollIntoView({block: 'center'})")
    b.shot("w43-button")
    b.js("document.querySelector('#go-back').click()")
    b.wait(ASKED, "the question")
    text = b.js(TEXT)
    assert "Go back to 0.0.9, as it was before the update?" in text, text
    assert "by anyone on this server, is undone" in text, text
    b.shot("w43-question")
    assert not os.path.exists(os.path.join(UPDATE, "request")), "asked before the answer"
    print("2 it says what is undone, and asks nothing of the host yet")

    b.js("document.querySelector('.confirm-yes').click()")
    b.wait("(%s).startsWith('Going back to 0.0.9')" % RUN, "going back")
    asked = json.load(open(os.path.join(UPDATE, "request")))
    assert asked["rollback"] == "0.0.9" and "version" not in asked, asked
    assert b.js("document.querySelector('#go-back').disabled")
    b.shot("w43-going")
    print("3 the host is asked for that version alone")

    os.remove(os.path.join(UPDATE, "request"))
    put("status", json.dumps({"state": "failed", "version": "0.0.9", "at": now + 5,
                              "message": "the backup was changed since it was made"}))
    b.wait("(%s).includes('the backup was changed since it was made')" % RUN, "why it failed", 20)
    b.wait("!document.querySelector('#go-back').disabled", "the button again")
    b.shot("w43-failed")
    print("4 a failure says why")
