# SPDX-License-Identifier: GPL-3.0-or-later
"""PowerShell (WinRM) hosts: one is added, HTTP is asked about before it is
used and the port follows. Only the server opens such a host, so the page
asks about its certificate, also when it changes, and never tries the
relay; without server sessions it says so. A PowerShell script runs there
through the server, its output shown as it comes, and Cancel closes the
request. A host of a type that only a newer version knows is greyed among
the others."""
import json
import os
import socket
import ssl
import sys
import tempfile
import threading
import time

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
        self.port = 0
        self.listen()

    def listen(self):
        self.listener = socket.create_server(("127.0.0.1", self.port))
        self.port = self.listener.getsockname()[1]
        threading.Thread(target=self._run, daemon=True).start()

    def _run(self):
        while True:
            try:
                c, _ = self.listener.accept()
            except OSError:
                return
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


def ctrl_k(b):
    for t in ("rawKeyDown", "keyUp"):
        b.call("Input.dispatchKeyEvent", type=t, modifiers=2, key="k", code="KeyK",
               windowsVirtualKeyCode=75)


def palette(b, title, ready):
    ctrl_k(b)
    b.wait("document.activeElement?.classList.contains('palette-input')", "the palette")
    b.js("""(() => { const i = document.querySelector('.palette-input');
        i.value = %s; i.dispatchEvent(new Event('input', {bubbles: true})); })()""" % json.dumps(title.lower()))
    b.wait("document.querySelector('.palette-item.current .palette-title')?.innerText == %s" % json.dumps(title),
           "%s in the palette" % title)
    b.js("document.querySelector('.palette-input').dispatchEvent("
         "new KeyboardEvent('keydown', {key: 'Enter', bubbles: true, cancelable: true}))")
    b.wait(ready, "the %s page" % title)


def run_on(b, script, host):
    """Starts `script` on `host` from the run form."""
    b.js("""(() => { const s = document.querySelector('#run-script');
        s.value = [...s.options].find(o => o.innerText.startsWith(%s)).value;
        s.dispatchEvent(new Event('change', {bubbles: true})); })()""" % json.dumps(script))
    box = "document.querySelector('#run-hosts input[data-host=%s]')" % json.dumps(host)
    b.wait("!!" + box, "%s offered for %s" % (host, script))
    b.js(box + ".click()")
    b.wait("document.querySelector('#run-hosts legend').innerText.includes('(1 checked)')", "the host checked")
    b.js("""document.querySelectorAll('input[data-param]').forEach(i => { i.value = 'web';
        i.dispatchEvent(new Event('input', {bubbles: true})); })""")
    b.js("document.querySelector('#run-start').click()")


def outcome(b, wanted, timeout=45):
    b.wait("document.querySelector('#run-outcome')?.innerText == %s" % json.dumps(wanted), wanted, timeout)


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

    # Nothing on the HTTPS port: how to set it up, or HTTP.
    win.listener.shutdown(socket.SHUT_RDWR)
    win.listener.close()
    confirm = "(document.querySelector('.modal.confirm')?.innerText || '')"
    b.js("window.__autoconfirm = false")
    b.click(".tabview:not(.hidden) button", "Reconnect")
    b.wait(confirm + ".includes('win-01 did not answer')", "the ways on", 45)
    assert "Copy setup command" in b.js(confirm), b.js(confirm)
    assert b.js("(() => { const f = document.querySelector('.modal.confirm .modal-foot'); return f.scrollWidth <= f.clientWidth; })()"), "a button sticks out"
    b.shot("w52-6b-no-https.png")
    b.click(".modal.confirm .confirm-other", "Use HTTP for this host")
    b.wait(confirm + ".includes(%s)" % json.dumps(HTTP), "the question about HTTP")
    b.click(".modal.confirm .confirm-no", "Cancel")
    b.wait("!document.querySelector('.modal.confirm')", "the question closed")
    b.js("window.__autoconfirm = true")
    win.listen()
    print("5b no answer over HTTPS offers the ways on")

    # A login Windows refuses is said once, and not tried again.
    b.js("""(() => { const f = window.fetch; window.__real = f; window.fetch = function (r) {
        const u = String(r.url || r); window.__calls.push(u);
        return u.endsWith('/v1/server-sessions/start')
            ? Promise.resolve(new Response('{"status":"sign_in_refused","message":"Windows refused the sign-in."}',
                {headers: {'Content-Type': 'application/json'}}))
            : f.apply(this, arguments); }; })()""")
    b.click(".tabview:not(.hidden) button", "Reconnect")
    b.wait("window.__screen(0).includes('Windows refused the sign-in.')", "the refusal", 45)
    b.js("window.fetch = window.__real")
    print("5c a refused login is said")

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

    # Scripts: the real server first, which meets another certificate again.
    with tempfile.TemporaryDirectory() as d:
        paths = [os.path.join(d, n) for n in ("greet.ps1", "tidy.sh")]
        for path, text in zip(paths, ("# @param who Who\n\"hello {who}\"\n", "#!/bin/sh\necho hi\n")):
            with open(path, "w") as f:
                f.write(text)
        b.js("document.querySelector('.page-tab').click(); document.activeElement?.blur()")  # a terminal would take Ctrl+K
        palette(b, "Scripts", "!!document.querySelector('.scripts-page')")
        b.set_files("#script-import", paths)
        b.wait("(document.querySelector('#script-note')?.innerText || '').includes('Imported')", "the import")
    b.js("[...document.querySelectorAll('.script-row')].find(r => r.querySelector('.script-name')"
         ".innerText.trim() == 'tidy').click()")
    b.wait("document.querySelector('#script-name')?.value == 'tidy'", "tidy picked")
    b.js("document.querySelector('#script-run').click()")
    b.wait("!!document.querySelector('#run-hosts input[data-host=\"modern\"]')", "the run form")
    assert not b.js("!!document.querySelector('#run-hosts input[data-host=\"win-01\"]')"), \
        "a shell script offered a PowerShell host"
    win.ctx = context("a")
    run_on(b, "greet", "win-01")
    b.wait(DIALOG + ".includes('the certificate has changed')", "the changed certificate", 45)
    b.click(".dialog button", "Replace saved certificate…")
    b.wait("!!document.querySelector('.dialog button.danger')", "the second click")
    b.click(".dialog button", "Replace and connect")
    outcome(b, "Failed", 60)
    assert not b.js("!!document.querySelector('.dialog')"), "asked again about a replaced certificate"
    b.shot("w52-8-script-refused.png")
    print("7 a script asked about the certificate:", b.js("document.querySelector('.scripts-main').innerText")[-200:])

    # There is no Windows here: an answer in its place, piece by piece.
    b.js("""(() => { window.__sent = []; window.__closed = 0; const f = window.fetch;
        window.fetch = function (r) {
            if (!String(r.url || r).endsWith('/v1/server-sessions/script')) return f.apply(this, arguments);
            r.clone().text().then(t => window.__sent.push(JSON.parse(t)));
            return Promise.resolve(new Response(new ReadableStream({start(c) {
                const bytes = new TextEncoder();
                window.__say = t => c.enqueue(bytes.encode(t));
                window.__end = () => c.close();
                r.signal.addEventListener('abort', () => {
                    window.__closed += 1; try { c.error(r.signal.reason); } catch (e) {} });
            }}))); }; })()""")
    log = "(document.querySelector('#run-log')?.innerText || '')"
    b.js("document.querySelector('#run-new-button').click()")
    b.wait("!!document.querySelector('#run-new')", "the run form")
    run_on(b, "greet", "win-01")
    b.wait("window.__sent.length == 1", "the request")
    sent = b.js("window.__sent[0]")
    assert "hello web" in sent["body"] and sent["values"] == {"who": "web"}, sent
    assert not sent.get("approval"), sent
    b.js("window.__say('\\n{\"out\":\"hello')")
    b.js("window.__say(' web\\\\n\"}\\n')")
    b.wait(log + ".includes('hello web')", "the output before the end")
    assert b.js("document.querySelector('#run-outcome').innerText") == "Running"
    b.js("window.__say('{\"end\":{\"status\":0}}\\n'); window.__end()")
    outcome(b, "Done")
    b.shot("w52-9-script-done.png")
    print("8 a script's output came as it ran")

    b.js("window.__closed = 0; document.querySelector('#run-new-button').click()")
    b.wait("!!document.querySelector('#run-new')", "the run form")
    run_on(b, "greet", "win-01")
    b.wait("window.__sent.length == 2", "the second request")
    b.js("window.__say('{\"out\":\"started\\\\n\"}\\n')")
    b.wait(log + ".includes('started')", "the second script started")
    assert b.js("window.__closed") == 0
    b.js("document.querySelector('#run-cancel').click()")
    outcome(b, "Cancelled")
    b.wait("window.__closed == 1", "the request closed")
    print("9 Cancel closed the request")

    # No more than four at once, or the browser has no connection left for
    # anything else.
    sent = b.js("window.__sent.length")
    for _ in range(6):
        b.js("document.querySelector('#run-new-button').click()")
        b.wait("!!document.querySelector('#run-new')", "the run form")
        run_on(b, "greet", "win-01")
        b.wait("!document.querySelector('#run-new')", "the run started")
    time.sleep(1)
    assert b.js("window.__sent.length") == sent + 4, b.js("window.__sent.length") - sent
    b.js("window.__say('{\"end\":{\"status\":0}}\\n'); window.__end()")
    b.wait("window.__sent.length == %d" % (sent + 5), "the fifth once one ended")
    print("10 four scripts at once")
    b.assert_clean("11")
print("w52_powershell passed")
