# SPDX-License-Identifier: GPL-3.0-or-later
"""Notifications (#111) on the web page: the bell shows this sign-in's
notice and its list empties the count; an admin turns on Push with ntfy
(a pretend ntfy server here) with an access token that is never shown
again; Settings > Notifications shows the topic, keeps a kind turned on,
and Send test notification reaches the pretend server on that topic with
the token; the test then shows in the list, and the count stays read
after a reload."""
import json
import os
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import Browser  # noqa: E402

TOKEN = "tk_w34pretendsecret"
GOT = []


class Ntfy(BaseHTTPRequestHandler):
    def do_POST(self):  # noqa: N802
        n = int(self.headers.get("Content-Length") or 0)
        GOT.append({"path": self.path, "auth": self.headers.get("Authorization"),
                    "body": self.rfile.read(n).decode("utf-8", "replace")})
        self.send_response(200)
        self.send_header("Content-Length", "2")
        self.end_headers()
        self.wfile.write(b"{}")

    def log_message(self, *args):
        pass


ntfy = ThreadingHTTPServer(("127.0.0.1", 0), Ntfy)
threading.Thread(target=ntfy.serve_forever, daemon=True).start()
NTFY_URL = "http://127.0.0.1:%d" % ntfy.server_address[1]

COUNT = "document.querySelector('#notices-bell .bell-count')?.innerText || '0'"


def notices(b):
    return b.js("[...document.querySelectorAll('#notice-list .notice-title')].map(n => n.innerText)")


def set_value(b, sel, value, event="input"):
    b.js("""(() => { const e = document.querySelector(%s); e.value = %s;
        e.dispatchEvent(new Event(%s, {bubbles: true})); })()"""
         % (json.dumps(sel), json.dumps(value), json.dumps(event)))


with Browser(1300, 900) as b:
    b.open()
    b.sign_in()

    # This sign-in is in the list.
    b.wait("!!document.querySelector('#notices-bell')", "the bell", 30)
    b.wait("+(%s) >= 1" % COUNT, "an unread notice")
    b.js("document.querySelector('#notices-bell').click()")
    b.wait("document.querySelectorAll('#notice-list .notice-row').length >= 1", "the list")
    titles = notices(b)
    assert any(t.startswith("New sign-in") for t in titles), titles
    b.wait("!document.querySelector('#notices-bell .bell-count')", "the count to clear")
    print("1 the bell lists this sign-in, and opening the list reads it:", titles[0])

    # An admin turns push on, with a token.
    b.admin("Push notifications")
    b.wait("!!document.querySelector('#push-on') && !document.querySelector('#push-on').disabled",
           "the push settings")
    b.js("document.querySelector('#push-on').click()")
    set_value(b, "#push-url", NTFY_URL)
    set_value(b, "#push-auth", "token", "change")
    b.wait("!!document.querySelector('#push-secret')", "the token field")
    set_value(b, "#push-secret", TOKEN)
    b.js("document.querySelector('#push-save').click()")
    b.wait("(document.querySelector('.settings-page .banner.ok')?.innerText || '') == 'Saved.'",
           "push saved", 30)
    assert b.js("document.querySelector('#push-secret').value") == ""
    assert b.js("document.querySelector('#push-secret').placeholder") == "saved"
    assert b.js("document.querySelector('#push-on').checked")
    assert TOKEN not in b.js("document.body.innerHTML")
    print("2 push turned on; the token is kept but never shown again")

    # The user's own settings.
    b.open_settings("Notifications")
    b.wait("document.querySelector('#push-state')?.innerText.includes('is on')", "push is on")
    topic = b.wait("document.querySelector('#notify-topic')?.innerText", "the topic")
    assert topic.startswith("opnterm-") and len(topic) >= 30, topic
    sub = b.js("document.querySelector('#notify-subscribe').innerText")
    assert "%s/%s" % (NTFY_URL, topic) in sub, sub
    assert not b.js("document.querySelector('#notify-kind-hostok').checked")
    b.js("document.querySelector('#notify-kind-hostok').click()")
    b.wait("!document.querySelector('#notify-kind-hostok').disabled", "the kind saved")
    b.open_settings("Appearance")
    b.open_settings("Notifications")
    b.wait("document.querySelector('#notify-kind-hostok')?.checked", "the kind kept", 30)
    print("3 the topic and its subscribe address show; a kind turned on is kept")

    b.js("document.querySelector('#notify-test').click()")
    b.wait("(document.querySelector('#notify-test-result')?.innerText || '').startsWith('Sent')",
           "the test sent", 30)
    assert GOT, GOT
    got = GOT[-1]
    assert got["path"] == "/" + topic, got
    assert got["auth"] == "Bearer " + TOKEN, got
    assert got["body"] == "Test notification from OpnTerm", got
    print("4 Send test reached the ntfy server on the topic, with the token")
    b.close_settings()

    # The test is in the list too (opened now, so it is read at once).
    b.js("document.querySelector('#notices-bell').click()")
    b.wait("(document.querySelector('#notice-list')?.innerText || '').includes('Test notification')",
           "the test in the list", 30)
    b.wait("!document.querySelector('#notices-bell .bell-count')", "the count to stay clear")
    print("5 the test shows in the open list, read")

    # Read stays read after a reload.
    b.open()
    b.sign_in()
    b.wait("!!document.querySelector('#notices-bell')", "the bell again", 30)
    b.js("new Promise(r => setTimeout(r, 1500))", await_promise=True)
    assert b.js(COUNT) == "0", b.js(COUNT)
    print("6 nothing unread after a reload")

    b.assert_clean(7)

ntfy.shutdown()
