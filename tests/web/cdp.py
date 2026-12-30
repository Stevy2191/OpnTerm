# SPDX-License-Identifier: GPL-3.0-or-later
"""The web client's browser tests: a headless Chromium driven over the
DevTools protocol, with nothing but Python's standard library (no npm, no
browser driver to download). tests/web/run.sh starts the server and runs
each test; a test exits non-zero on the first thing that is wrong.

Settings come from the environment (run.sh sets them):
  OPNTERM_URL       the server, e.g. http://127.0.0.1:18742
  OPNTERM_PASSWORD  the seeded admin's master password
  OPNTERM_KEY       the fixtures' private key file
  OPNTERM_OUT       a folder for screenshots and downloads
  CHROME            the browser (default: chromium, else google-chrome)
"""
import base64
import json
import os
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import time
import urllib.request

# A page ready to use: sign-in with the server reached, or (with a session
# resumed from this browser's cookie, #77) the lock screen.
READY = ("document.querySelector('#server-status')?.innerText.includes('Connected')"
         " || document.querySelector('h1')?.innerText == 'Locked'")
URL = os.environ.get("OPNTERM_URL", "http://127.0.0.1:18742")
PASSWORD = os.environ.get("OPNTERM_PASSWORD", "web test master password")
KEY = os.environ.get("OPNTERM_KEY", "")
OUT = os.environ.get("OPNTERM_OUT") or tempfile.mkdtemp(prefix="opnterm-web-")
EMAIL = "admin@example.com"

# Installed on every page before its own scripts run.
HELPERS = r"""
window.__csp = [];
document.addEventListener('securitypolicyviolation',
    e => window.__csp.push(e.violatedDirective + ' ' + e.blockedURI + ' ' + (e.sample || '')));
window.__asked = [];
window.confirm = (q) => { window.__asked.push(q); return true; };
// The page's own confirm dialog (as the apps'): each question is noted in
// __asked ("Title\n\nBody") and, unless __autoconfirm is false, answered
// yes, as the browser's confirm was above.
window.__autoconfirm = true;
new MutationObserver(() => {
  const d = document.querySelector('.modal.confirm');
  if (!d || d.__seen) return;
  d.__seen = true;
  const body = d.querySelector('.confirm-body')?.innerText || '';
  window.__asked.push(d.querySelector('.modal-title').innerText + (body ? '\n\n' + body : ''));
  if (window.__autoconfirm) setTimeout(() => d.querySelector('.confirm-yes')?.click(), 0);
}).observe(document, {childList: true, subtree: true});
// The top dialog (editors open as a stack).
window.__top = () => { const m = [...document.querySelectorAll('.modal')]; return m[m.length - 1]; };
// A form field by its label's own text (the top dialog's first).
window.__label = (text) => {
  const find = (root) => [...root.querySelectorAll('label')]
      .find(l => l.firstChild && l.firstChild.textContent.trim() === text);
  const top = window.__top();
  return (top && find(top)) || find(document);
};
// A segmented control by its caption, and picking one of its segments.
window.__field = (text) => {
  const find = (root) => [...root.querySelectorAll('.field')]
      .find(f => f.querySelector('.caption')?.textContent.trim() === text);
  const top = window.__top();
  const f = (top && find(top)) || find(document);
  if (!f) throw new Error('no field ' + text);
  return f;
};
window.__seg = (text, part) => {
  const segs = [...window.__field(text).querySelectorAll('.segment')];
  const b = segs.find(b => b.innerText.trim() === part) || segs.find(b => b.innerText.trim().startsWith(part));
  if (!b) throw new Error('no segment ' + part + ' in ' + segs.map(s => s.innerText));
  b.click();
};
window.__segval = (text) => window.__field(text).querySelector('.segment.current')?.innerText.trim();
// The top dialog's tab `name`.
// (or, with no dialog open, the Settings page's: Host defaults has them).
window.__tab = (name) => {
  const root = window.__top() || document.querySelector('.settings-page') || document;
  const t = [...root.querySelectorAll('.modal-tab')].find(t => t.innerText.trim() === name);
  if (!t) throw new Error('no tab ' + name);
  t.click();
};
// A host editor row by its label (the top dialog's, else the page's), its
// switch, and flipping that switch.
window.__hrow = (text) => {
  const find = (root) => [...root.querySelectorAll('.he-row')]
      .find(r => r.querySelector('.he-name')?.textContent.trim() === text);
  const top = window.__top();
  const r = (top && find(top)) || find(document);
  if (!r) throw new Error('no row ' + text);
  return r;
};
window.__switch = (text) => window.__hrow(text).querySelector('input[role=switch]');
window.__flip = (text) => window.__switch(text).click();
window.__set = (text, value) => {
  const el = window.__label(text).querySelector('input,select,textarea');
  el.value = value;
  el.dispatchEvent(new Event(el.tagName === 'SELECT' ? 'change' : 'input', {bubbles: true}));
};
window.__pick = (text, part) => {
  const el = window.__label(text).querySelector('select');
  const o = [...el.options].find(o => o.text === part || o.text.startsWith(part));
  if (!o) throw new Error('no option ' + part + ' in ' + [...el.options].map(o => o.text));
  el.value = o.value; el.dispatchEvent(new Event('change', {bubbles: true}));
};
window.__options = (text) => [...window.__label(text).querySelector('select').options].map(o => o.text);
// Clicks the first match of `sel` whose first line of text is `text`.
window.__click = (sel, text) => {
  const b = [...document.querySelectorAll(sel)].find(x => x.innerText.trim().split('\n')[0] === text);
  if (!b) throw new Error('no ' + sel + ' "' + text + '" among ' +
      [...document.querySelectorAll(sel)].map(x => x.innerText.trim().split('\n')[0]));
  b.click();
};
// The sidebar's row for host or folder `name`.
window.__row = (name) => {
  const r = [...document.querySelectorAll('.host-row, .folder-row')]
      .find(x => (x.querySelector('.name, .folder-name')?.innerText || '').trim() === name);
  if (!r) throw new Error('no row ' + name + ' among ' +
      [...document.querySelectorAll('.host-row .name, .folder-name')].map(x => x.innerText));
  return r;
};
// Opens the right-click menu of `el`.
window.__context = (el) => {
  const b = el.getBoundingClientRect();
  el.dispatchEvent(new MouseEvent('contextmenu', {bubbles: true, cancelable: true,
      clientX: b.left + 20, clientY: b.top + b.height / 2}));
};
// Clicks the open menu's item `text`.
window.__item = (text) => window.__click('.menu .menu-item', text);
// Visible terminal i's text.
window.__screen = (i) => [...document.querySelectorAll('.tabview:not(.hidden)')][i]
    ?.querySelector('.xterm-rows')?.innerText || '';
"""

VISIBLE = "[...document.querySelectorAll('.tabview:not(.hidden)')]"
# The menu's items (the bar on a wide window, the drawer's tiles on a phone)
# and the account button.
SETTINGS_BUTTON = "document.querySelector('[data-nav=settings]')"
CREDENTIALS_BUTTON = "document.querySelector('[data-nav=credentials]')"
ACCOUNT_BUTTON = "document.querySelector('.account-btn')"


class Page:
    """One browser tab, over the DevTools WebSocket."""

    def __init__(self, ws_url):
        rest = ws_url[len("ws://"):]
        hostport, path = rest.split("/", 1)
        host, port = hostport.split(":")
        self.s = socket.create_connection((host, int(port)))
        key = base64.b64encode(os.urandom(16)).decode()
        self.s.sendall((f"GET /{path} HTTP/1.1\r\nHost: {hostport}\r\nUpgrade: websocket\r\n"
                        f"Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\n"
                        f"Sec-WebSocket-Version: 13\r\n\r\n").encode())
        buf = b""
        while b"\r\n\r\n" not in buf:
            buf += self.s.recv(1)
        assert b" 101 " in buf.split(b"\r\n")[0], buf
        self.id = 0
        self.events = []
        # "Leave site?" questions seen, and whether to answer Stay.
        self.asked_to_leave = 0
        self.stay = False

    def _send(self, text):
        data = text.encode()
        mask = os.urandom(4)
        n = len(data)
        hdr = bytes([0x81])
        if n < 126:
            hdr += bytes([0x80 | n])
        elif n < 65536:
            hdr += bytes([0x80 | 126]) + struct.pack(">H", n)
        else:
            hdr += bytes([0x80 | 127]) + struct.pack(">Q", n)
        self.s.sendall(hdr + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(data)))

    def _exact(self, n):
        b = b""
        while len(b) < n:
            c = self.s.recv(n - len(b))
            if not c:
                raise EOFError("the browser went away")
            b += c
        return b

    def _recv(self):
        msg = b""
        while True:
            h = self._exact(2)
            fin, n = h[0] & 0x80, h[1] & 0x7F
            if n == 126:
                n = struct.unpack(">H", self._exact(2))[0]
            elif n == 127:
                n = struct.unpack(">Q", self._exact(8))[0]
            msg += self._exact(n)
            if fin:
                return msg.decode()

    def call(self, method, **params):
        self.id += 1
        me = self.id
        self._send(json.dumps({"id": me, "method": method, "params": params}))
        while True:
            m = json.loads(self._recv())
            if m.get("id") == me:
                if "error" in m:
                    raise RuntimeError(f"{method}: {m['error']}")
                return m.get("result", {})
            self.events.append(m)
            if m.get("method") == "Page.javascriptDialogOpening":
                # "Leave site?": yes, unless a test wants to stay.
                self.asked_to_leave += 1
                self.id += 1
                self._send(json.dumps({"id": self.id, "method": "Page.handleJavaScriptDialog",
                                       "params": {"accept": not self.stay}}))

    def js(self, expr, await_promise=False):
        r = self.call("Runtime.evaluate", expression=expr, awaitPromise=await_promise,
                      returnByValue=True)
        if "exceptionDetails" in r:
            d = r["exceptionDetails"]
            raise RuntimeError(d.get("exception", {}).get("description") or d)
        return r["result"].get("value")

    def wait(self, expr, what, timeout=20):
        """Waits until `expr` is truthy (wrap element lookups in !!)."""
        end = time.time() + timeout
        while time.time() < end:
            try:
                v = self.js(expr)
            except RuntimeError as e:
                # Asked while the page was reloading: not yet.
                if "navigated or closed" not in str(e):
                    raise
                v = None
            if v:
                return v
            time.sleep(0.1)
        raise AssertionError(f"timed out waiting for {what}; page: {self.js('document.body.innerText')!r}")

    def click(self, sel, text):
        self.js(f"window.__click({json.dumps(sel)}, {json.dumps(text)})")

    def open(self, path="/app/"):
        self.call("Page.navigate", url=URL + path)
        self.wait(READY, "the server status")

    def menu(self, sel, item):
        """Right-clicks the first match of `sel` and picks `item`."""
        self.js(f"window.__context(document.querySelector({json.dumps(sel)}))")
        self.wait("!!document.querySelector('.menu')", "the menu")
        self.js(f"window.__item({json.dumps(item)})")

    def drawer_is_open(self):
        return self.js("!document.querySelector('.sidebar')?.classList.contains('hidden')")

    def open_drawer(self):
        """Opens the host drawer if it is closed: the rail's Hosts button on
        a wide window, the title bar's button on a phone. Opening a tab (or
        a click in the main area) closes it again on a wide window."""
        if self.drawer_is_open():
            return
        self.js("(document.querySelector('.rail-btn[aria-label^=\"Hosts\"]')"
                " || document.querySelector('.show-side')).click()")
        self.wait("!document.querySelector('.sidebar').classList.contains('hidden')", "the host drawer")

    def close_drawer(self):
        if not self.drawer_is_open():
            return
        self.js("(document.querySelector('.rail-btn[aria-label^=\"Hosts\"]')"
                " || document.querySelector('.side-backdrop')).click()")
        self.wait("document.querySelector('.sidebar').classList.contains('hidden')", "the host drawer closed")

    def workspaces(self):
        """The workspace names in the title bar's picker (opened, read, closed)."""
        self.js("document.querySelector('.ws-switch').click()")
        self.wait("!!document.querySelector('.menu')", "the workspace picker")
        names = self.js("[...document.querySelectorAll('.menu .menu-item.pick')].map(x => x.innerText.trim().replace(/^\u2713\\s*/, ''))")
        self.js("document.querySelector('.menu-backdrop').click()")
        self.wait("!document.querySelector('.menu')", "the picker closed")
        return names

    def new_workspace(self):
        """Opens the New workspace dialog from the title bar's picker."""
        self.js("document.querySelector('.ws-switch').click()")
        self.wait("!!document.querySelector('.menu')", "the workspace picker")
        self.js("[...document.querySelectorAll('.menu .menu-item')].find(x => x.innerText.includes('New workspace')).click()")

    def show_workspace(self, name):
        """Shows workspace `name` (the drawer lists one at a time) from the
        title bar's picker."""
        self.js("document.querySelector('.ws-switch').click()")
        self.wait("!!document.querySelector('.menu')", "the workspace picker")
        self.js("[...document.querySelectorAll('.menu .menu-item.pick')].find(x => x.innerText.trim()"
                ".replace(/^\u2713\\s*/, '') == %s).click()" % json.dumps(name))
        self.wait("(document.querySelector('.ws-switch-name')?.innerText || '').trim() == %s" % json.dumps(name),
                  "the workspace " + name)

    def row_menu(self, name, item):
        """Right-clicks the sidebar's row `name` and picks `item`."""
        self.open_drawer()
        self.js(f"window.__context(window.__row({json.dumps(name)}))")
        self.wait("!!document.querySelector('.menu')", "the menu")
        self.js(f"window.__item({json.dumps(item)})")

    def dialog(self, title, what=None):
        """Waits for the top dialog to be `title`."""
        return self.wait("window.__top()?.querySelector('.modal-title')?.innerText == %s"
                         % json.dumps(title), what or ("the dialog " + title))

    def dialog_title(self):
        return self.js("window.__top()?.querySelector('.modal-title')?.innerText || ''")

    def save(self):
        """Saves the top dialog (its Save button, as Enter does)."""
        self.js("window.__top().requestSubmit()")

    def cancel(self):
        self.js("[...window.__top().querySelectorAll('.modal-foot button')]"
                ".find(b => b.innerText.trim() == 'Cancel').click()")

    def credentials(self):
        """Opens the Credentials page from the menu."""
        self.js(CREDENTIALS_BUTTON + ".click()")
        self.wait("!!document.querySelector('.cred-page')", "the Credentials page")

    def account(self, item):
        """Picks `item` (Lock, Sign out, ...) in the account menu."""
        self.js(ACCOUNT_BUTTON + ".click()")
        self.wait("!!document.querySelector('.menu')", "the account menu")
        self.js(f"window.__item({json.dumps(item)})")

    def open_settings(self, section="General"):
        """Opens Settings (from the menu) on the page `section`."""
        # Older names of sections that moved or were renamed (page 5).
        section = {"Account": "Workspaces", "Account and security": "Workspaces",
                   "Workspace": "Workspaces", "Backup destinations": "Backups",
                   "Notifications": "General"}.get(section, section)
        if not self.js("!!document.querySelector('.settings-page')"):
            self.js(SETTINGS_BUTTON + ".click()")
            self.wait("!!document.querySelector('.settings-page')", "Settings")
        # On a phone a page hides the list: its back arrow shows it again.
        if self.js("!!document.querySelector('.settings-nav.hidden')"):
            self.js("document.querySelector('.settings-back').click()")
            self.wait("!document.querySelector('.settings-nav.hidden')", "Settings' list")
        # Search is cleared by picking a page; a result list has no pages. An
        # admin's server pages show once the server says so: wait for the item.
        self.wait("[...document.querySelectorAll('.settings-item')]"
                  ".some(b => b.innerText.trim() == %s)" % json.dumps(section),
                  "Settings' item " + section, 30)
        self.js("[...document.querySelectorAll('.settings-item')]"
                ".find(b => b.innerText.trim() == %s).click()" % json.dumps(section))
        self.wait("document.querySelector('.settings-heading')?.innerText.trim() == %s"
                  % json.dumps(section), "Settings, " + section)

    def close_settings(self):
        """Leaves the Settings page (the Dashboard's tab); it has no Done."""
        self.js("document.querySelector('.page-tab').click()")
        self.wait("!document.querySelector('.settings-page')", "Settings to close")

    def admin(self, name):
        """Opens the server page that holds `name` in Settings (an admin's);
        the admin area's old sections lead to the page of page 5."""
        section = {"Users": "Users & invites", "Invites": "Users & invites",
                   "Users and invites": "Users & invites", "Sign-in": "Users & invites",
                   "Sign-in and security": "Users & invites", "Recovery": "Users & invites",
                   "Logs": "Activity & limits", "Tunnels": "Activity & limits",
                   "Sessions": "Activity & limits", "Activity": "Activity & limits",
                   "Backups": "Server & updates", "Server backups": "Server & updates",
                   "Server": "Server & updates", "Server and updates": "Server & updates",
                   }.get(name, name)
        self.open_settings(section)
        self.wait("document.querySelector('.settings-page .admin')?.dataset.busy == 'false'",
                  "Settings, " + section, 60)
        if section == "Users & invites":
            # Recovery loads last and holds the account meanwhile: a change made
            # to the page's settings before that is silently dropped.
            self.wait("!!document.querySelector('#recovery-state')",
                      "Recovery to load", 60)

    def sync_now(self):
        """Sync now, in Settings, Workspaces."""
        self.open_settings("Workspaces")
        self.js("document.querySelector('.settings-page .sync-now').click()")
        self.close_settings()

    def skin(self, key):
        """Picks skin `key` in Settings, Appearance, and goes back to the
        terminal tab that was shown (Settings is a page, not a dialog)."""
        tab = self.js("[...document.querySelectorAll('.tabstrip .tab:not(.page-tab)')]"
                      ".findIndex(t => t.classList.contains('current'))")
        self.open_settings("Appearance")
        self.js("document.querySelector('.skin-choice[data-skin=%s]').click()" % json.dumps(key))
        self.wait("document.querySelector('.skin-choice.current')?.dataset.skin == %s" % json.dumps(key),
                  "the skin " + key)
        self.close_settings()
        if tab >= 0:
            self.js("document.querySelectorAll('.tabstrip .tab:not(.page-tab) .tab-name')[%d].click()" % tab)

    def press(self, selector, what, timeout=30):
        """Clicks a button once it can be pressed. The lock screen's are off
        while a sync that began before locking is still running, and a click
        on one that is off does nothing."""
        self.wait("(() => { const e = document.querySelector(%s); return !!e && !e.disabled; })()"
                  % json.dumps(selector), what, timeout)
        self.js("document.querySelector(%s).click()" % json.dumps(selector))

    def sign_in(self, password=PASSWORD, wait=True):
        """Signs in; after a reload the page resumes its session locked
        (#77), so this unlocks it instead."""
        screen = self.wait(
            "document.querySelector('h1')?.innerText == 'Locked' ? 'locked'"
            " : document.querySelector('input[autocomplete=username]')"
            " && !document.querySelector('form button[type=submit]')?.disabled ? 'sign-in' : ''",
            "the sign-in or lock screen", 30)
        if screen == "locked":
            self.js("document.querySelector('input[type=password]').value = %s;"
                    "document.querySelector('form button[type=submit]').click()" % json.dumps(password))
        else:
            self._sign_in_form(password)
        if wait:
            self.wait("document.querySelectorAll('.host-row').length >= 6", "the host list", 60)
            # The sign-in animation (welcome.rs) plays over the page for a moment.
            self.wait("!document.querySelector('.signin-anim')", "the sign-in animation to end")

    def _sign_in_form(self, password):
        self.js("""(() => { const e = document.querySelector('input[autocomplete=username]');
            e.value = %s; e.dispatchEvent(new Event('input', {bubbles: true}));
            document.querySelector('input[type=password]').value = %s;
            document.querySelector('form button[type=submit]').click(); })()"""
                % (json.dumps(EMAIL), json.dumps(password)))

    def type(self, text, enter=True, term=0):
        """Types into visible terminal `term` as the keyboard would."""
        self.js(VISIBLE + f"[{term}].querySelector('textarea').focus()")
        if text:
            self.call("Input.insertText", text=text)
        if enter:
            self.key("Enter", "\r", 13)

    def key(self, name, text, code):
        for t in ("keyDown", "keyUp"):
            extra = {"text": text} if t == "keyDown" and text else {}
            self.call("Input.dispatchKeyEvent", type=t, key=name, code=name,
                      windowsVirtualKeyCode=code, nativeVirtualKeyCode=code, **extra)

    def screen(self, i=0):
        return self.js(f"window.__screen({i})")

    def set_files(self, selector, files):
        """Puts files in a file input, as picking them would."""
        root = self.call("DOM.getDocument")["root"]["nodeId"]
        node = self.call("DOM.querySelector", nodeId=root, selector=selector)["nodeId"]
        self.call("DOM.setFileInputFiles", files=files, nodeId=node)

    def shot(self, name):
        path = os.path.join(OUT, name)
        with open(path, "wb") as f:
            f.write(base64.b64decode(self.call("Page.captureScreenshot", format="png")["data"]))
        return path

    def problems(self):
        """CSP violations and console errors seen so far."""
        csp = self.js("window.__csp") or []
        bad = [e for e in self.events if e.get("method") == "Runtime.exceptionThrown"
               or (e.get("method") == "Log.entryAdded" and e["params"]["entry"]["level"] == "error")
               or (e.get("method") == "Runtime.consoleAPICalled" and e["params"]["type"] == "error")]
        # A test's page was never clicked by a person: Chromium then leaves
        # the "Leave site?" question out, and says so. Not a fault.
        bad = [e for e in bad if "Blocked attempt to show a 'beforeunload'" not in json.dumps(e)]
        return csp, [json.dumps(e)[:4000] for e in bad]

    def assert_clean(self, step, expected=()):
        """No CSP violations, and no console errors but those that contain one
        of `expected` (say, the 401 of a wrong password the test typed), or
        that it accepts, when it is a function."""
        csp, errors = self.problems()
        errors = [e for e in errors if not any(x(e) if callable(x) else x in e for x in expected)]
        assert not csp, f"CSP violations: {csp}"
        assert not errors, f"console errors: {errors}"
        print(f"{step} no CSP violations or console errors")


def chrome_binary():
    if os.environ.get("CHROME"):
        return os.environ["CHROME"]
    for name in ("chromium", "chromium-browser", "google-chrome", "google-chrome-stable"):
        if shutil.which(name):
            return name
    sys.exit("no Chromium or Chrome found (set CHROME)")


class Browser:
    """A headless browser with one page, closed on exit:

        with Browser() as b:
            b.open(); b.sign_in()
    """

    def __init__(self, width=1300, height=900, mobile=False, scale=1):
        self.size = (width, height, mobile, scale)

    def __enter__(self):
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            port = s.getsockname()[1]
        self.profile = tempfile.mkdtemp(prefix="opnterm-chrome-")
        self.proc = subprocess.Popen(
            [chrome_binary(), "--headless=new", "--no-sandbox", "--disable-gpu",
             "--no-first-run", f"--user-data-dir={self.profile}",
             f"--remote-debugging-port={port}", "about:blank"],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.port = port
        page = None
        for _ in range(200):
            try:
                pages = json.load(urllib.request.urlopen(f"http://127.0.0.1:{port}/json/list"))
                page = next(p for p in pages if p["type"] == "page")
                break
            except Exception:
                time.sleep(0.1)
        assert page, "the browser did not start"
        self.page = self._ready(page)
        self.page.browser = self
        return self.page

    def new_page(self):
        """Another tab of the same browser (it shares storage, not the page)."""
        req = urllib.request.Request(f"http://127.0.0.1:{self.port}/json/new?about:blank", method="PUT")
        return self._ready(json.load(urllib.request.urlopen(req)))

    def _ready(self, page):
        b = Page(page["webSocketDebuggerUrl"])
        for domain in ("Runtime", "Log", "Page", "DOM"):
            b.call(f"{domain}.enable")
        b.call("Emulation.setFocusEmulationEnabled", enabled=True)
        width, height, mobile, scale = self.size
        b.call("Emulation.setDeviceMetricsOverride", width=width, height=height,
               deviceScaleFactor=scale, mobile=mobile)
        if mobile:
            b.call("Emulation.setTouchEmulationEnabled", enabled=True, maxTouchPoints=5)
        b.call("Page.addScriptToEvaluateOnNewDocument", source=HELPERS)
        return b

    def __exit__(self, *exc):
        self.proc.terminate()
        try:
            self.proc.wait(10)
        except subprocess.TimeoutExpired:
            self.proc.kill()
        shutil.rmtree(self.profile, ignore_errors=True)
        return False
