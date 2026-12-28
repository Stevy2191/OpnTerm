# SPDX-License-Identifier: GPL-3.0-or-later
"""PowerShell (WinRM) hosts: one is added, HTTP is asked about before it is
used and the port follows. Only the server opens such a host, so the page
asks about its certificate, also when it changes, and never tries the
relay; without server sessions it says so. A host of a type that only a
newer version knows is greyed among the others."""
import json
import os
import socket
import ssl
import sys
import tempfile
import threading

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import Browser  # noqa: E402

CERTS = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../crates/opnterm-winrm/tests/fixtures")
DIALOG = "(document.querySelector('.dialog')?.innerText || '')"
HTTP = "Over HTTP the session is still encrypted, but nothing proves which machine answered"
# The tab offers to connect again (the terminal itself says "Reconnected").
ENDED = ("[...document.querySelectorAll('.tabview:not(.hidden) button')]"
         ".some(b => b.innerText.trim() == 'Reconnect')")
OFF = "PowerShell hosts need server sessions, which are off on this server."


def context(name):
    """TLS with the test certificate `name`."""
    def pem(ext, armour):
        with open(os.path.join(CERTS, "%s.%s.der" % (name, ext)), "rb") as f:
            return armour(f.read())

    def key(der):
        import base64
        body = base64.encodebytes(der).decode()
        return "-----BEGIN PRIVATE KEY-----\n%s-----END PRIVATE KEY-----\n" % body

    with tempfile.TemporaryDirectory() as d:
        c, k = os.path.join(d, "c"), os.path.join(d, "k")
        with open(c, "w") as f:
            f.write(pem("crt", ssl.DER_cert_to_PEM_cert))
        with open(k, "w") as f:
            f.write(pem("key", key))
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(c, k)
        return ctx


class Windows:
    """In place of a Windows host: it has a certificate, and answers every
    request with a server error."""

    def __init__(self):
        self.ctx = context("a")
        self.listener = socket.create_server(("127.0.0.1", 0))
        self.port = self.listener.getsockname()[1]
        threading.Thread(target=self._run, daemon=True).start()

    def _run(self):
        while True:
            c, _ = self.listener.accept()
            threading.Thread(target=self._one, args=(c,), daemon=True).start()

    def _one(self, c):
        try:
            with self.ctx.wrap_socket(c, server_side=True) as s:
                if s.recv(4096):
                    s.sendall(b"HTTP/1.1 503 Busy\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        except OSError:
            pass


def has(field):
    return ("[...document.querySelectorAll('.modal .field .caption')].some(c => c.textContent.trim() == %s)"
            % json.dumps(field))


def segment(b, field, name):
    b.js("[...window.__field(%s).querySelectorAll('.segment')].find(s => s.innerText.trim() == %s).click()"
         % (json.dumps(field), json.dumps(name)))


def port(b):
    return b.js("window.__label('Port').querySelector('input').value")


def fill(b, label, value):
    b.js("window.__set(%s, %s)" % (json.dumps(label), json.dumps(value)))


def asked(b):
    return b.js("window.__asked.filter(q => q.includes('Use HTTP?')).length")


def open_terminal(b, name):
    b.js("window.__row(%s).querySelector('.term-btn').click()" % json.dumps(name))


with Browser(1300, 900) as b:
    win = Windows()
    b.open()
    b.sign_in()

    # A host of a newer version: listed, greyed, and only to be deleted.
    row = "window.__row('from-the-future')"
    b.open_drawer()
    text = b.wait(row + "?.innerText", "the newer host")
    assert "Update OpnTerm to open this host" in text, text
    assert b.js(row + ".classList.contains('newer') && !" + row + ".querySelector('.term-btn')")
    assert not b.js("window.__row('modern').classList.contains('newer')")
    b.js("window.__context(%s)" % row)
    items = b.wait("[...document.querySelectorAll('.menu .menu-item')].map(x => x.innerText.trim())", "its menu")
    assert items == ["Delete…"], items
    b.shot("w52-1-newer.png")
    b.js("document.querySelector('.menu-backdrop').click()")
    print("1 a newer version's host is greyed among the others")

    b.js("document.querySelector('.new-host').click()")
    b.wait("!!window.__top()?.querySelector('.host-editor, .he-body')", "the host editor")
    segment(b, "Protocol", "PowerShell")
    b.wait(has("Connection"), "the connection row")
    assert port(b) == "5986", port(b)
    b.js("window.__asked.length = 0")
    segment(b, "Connection", "HTTP")
    b.wait("window.__segval('Connection') == 'HTTP'", "HTTP chosen")
    assert port(b) == "5985", port(b)
    assert HTTP in b.js("window.__asked.join(' ')"), b.js("window.__asked")
    # What is chosen already is not asked about again, nor is HTTPS.
    segment(b, "Connection", "HTTP")
    segment(b, "Connection", "HTTPS")
    b.wait("window.__segval('Connection') == 'HTTPS'", "HTTPS again")
    assert port(b) == "5986" and asked(b) == 1, (port(b), asked(b))
    b.shot("w52-2-editor.png")
    fill(b, "Name", "win-01")
    fill(b, "Address", "127.0.0.1")
    fill(b, "Port", str(win.port))
    b.save()
    b.wait("!document.querySelector('.modal') && !!window.__row('win-01')", "the host saved")
    assert "PowerShell" in b.js("window.__row('win-01').innerText")
    print("2 a PowerShell host added; HTTP was asked about once")

    # The server signs in with nobody to ask: it needs a saved login.
    open_terminal(b, "win-01")
    b.wait("document.body.innerText.includes('win-01 has no saved login')", "why it can't be opened")
    b.shot("w52-3-no-login.png")
    b.row_menu("win-01", "Edit…")
    b.wait(has("Sign in as"), "the host editor")
    segment(b, "Sign in as", "Saved credential")
    b.wait("!!window.__label('Saved credential')", "the credentials")
    b.js("""(() => { const s = window.__label('Saved credential').querySelector('select');
        s.value = [...s.options].find(o => o.text.startsWith('Fixture') && !o.text.startsWith('Fixture key')).value;
        s.dispatchEvent(new Event('change', {bubbles: true})); })()""")
    b.save()
    b.wait("!document.querySelector('.modal')", "the login saved")
    print("3 a login is needed, and says so")

    # From here on, every address the page opens is noted.
    b.js("""(() => { window.__calls = []; const f = window.fetch;
        window.fetch = function (r) { window.__calls.push(String(r.url || r)); return f.apply(this, arguments); }; })()""")
    open_terminal(b, "win-01")
    b.wait(DIALOG + ".includes('identifies itself with this certificate (SHA-256)')", "the certificate", 45)
    assert "ssh-keygen" not in b.js(DIALOG), b.js(DIALOG)
    b.shot("w52-4-certificate.png")
    b.click(".dialog button", "Trust and connect")
    b.wait("!document.querySelector('.dialog') && " + ENDED, "the stand-in's refusal", 60)
    b.shot("w52-5-refused.png")
    print("4 the certificate asked about:", b.screen()[-300:])

    win.ctx = context("b")
    b.click(".tabview:not(.hidden) button", "Reconnect")
    b.wait(DIALOG + ".includes('the certificate has changed')", "the changed certificate", 45)
    b.shot("w52-6-changed.png")
    b.click(".dialog button", "Replace saved certificate…")
    b.wait("!!document.querySelector('.dialog button.danger')", "the second click")
    b.click(".dialog button", "Replace and connect")
    b.wait("!document.querySelector('.dialog') && " + ENDED, "the stand-in's refusal again", 60)
    b.click(".tabview:not(.hidden) button", "Reconnect")
    b.wait(ENDED + " && window.__screen(0).split('Connecting to win-01').length > 3", "a third try", 60)
    assert not b.js("!!document.querySelector('.dialog')"), "asked again about a replaced certificate"
    print("5 the changed certificate replaced")

    # Only a server of another version says they are off.
    b.js("""(() => { const f = window.fetch; window.fetch = function (r) {
        const u = String(r.url || r); window.__calls.push(u);
        return u.endsWith('/v1/server-sessions')
            ? Promise.resolve(new Response('{"on":false,"allowed":true}', {headers: {'Content-Type': 'application/json'}}))
            : f.apply(this, arguments); }; })()""")
    b.click(".tabview:not(.hidden) button", "Reconnect")
    b.wait("window.__screen(0).replace(/\\s+/g, ' ').includes(%s)" % json.dumps(OFF), "the off message", 45)
    b.shot("w52-7-off.png")
    calls = b.js("window.__calls")
    assert any("server-sessions" in c for c in calls), calls
    assert not any("relay" in c for c in calls), calls
    print("6 off says so; the relay was never tried")
    b.assert_clean("7")
print("w52_powershell passed")
