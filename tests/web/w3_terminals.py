# SPDX-License-Identifier: GPL-3.0-or-later
"""Terminals (phase W3): SSH with a saved password and a saved key, the host
key question, keyboard-interactive sign-in, Telnet direct (with its warning)
and through a jump host, tmux surviving a reconnect, its sessions' list (rename, connect) and
the list shown before connecting, the PTY following the
window size, locking with sessions open, closing and signing out."""
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import PASSWORD, VISIBLE, Browser  # noqa: E402

# The fixture's host key, as ssh-keygen shows it (run.sh sets it).
FINGERPRINT = os.environ.get("OPNTERM_FP", "")
ACTIVE = VISIBLE + "[0]"

with Browser(1300, 800) as b:
    b.open()
    b.sign_in()
    print("1 signed in")

    def connect(name):
        # The row's >_ button, as a click on it would.
        b.js("window.__row(%s).querySelector('.term-btn').click()" % json.dumps(name))

    def hosts():
        b.js("document.querySelector('.page-tab').click()")

    def wait_screen(text, what, timeout=25):
        b.wait(ACTIVE + "?.querySelector('.xterm-rows')?.innerText.includes(%s)" % json.dumps(text), what, timeout)

    dialog = lambda: b.js("document.querySelector('.dialog')?.innerText || ''")

    connect("modern")
    d = b.wait("document.querySelector('.dialog')?.innerText", "the host key question")
    if FINGERPRINT:
        assert FINGERPRINT in d, "the fingerprint the browser saw is not the host's"
    # Resized while connecting: the session starts with the new size (#81).
    b.call("Emulation.setDeviceMetricsOverride", width=900, height=560, deviceScaleFactor=1, mobile=False)
    time.sleep(0.8)
    b.click(".dialog button", "Trust and connect")
    wait_screen("$", "the shell prompt")
    b.type("stty size")
    time.sleep(1.0)
    pty = [l for l in b.screen().split("\n") if l.strip()][-2].split()
    shown = b.js("[...document.querySelectorAll('.status-bar *, footer *')].map(e => e.innerText)"
                 ".find(t => /^\\d+×\\d+$/.test(t))")
    assert shown and shown.split("×") == [pty[1], pty[0]], (pty, shown)
    print("1 resized while connecting: the PTY is", "x".join(pty))
    b.call("Emulation.setDeviceMetricsOverride", width=1300, height=800, deviceScaleFactor=1, mobile=False)
    time.sleep(0.8)
    b.type("echo hello-$((6*7)); stty size")
    wait_screen("hello-42", "command output")
    lines = [l for l in b.screen().split("\n") if l.strip()]
    big = lines[-2].split()
    print("2 host key checked; command ran; stty size", big)
    b.shot("w3-terminal.png")

    # #94: an image pasted into the terminal is copied to the host and its
    # path typed at the cursor.
    b.type("wc -c ", enter=False)
    b.js("""(() => {
        const png = Uint8Array.from(atob('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=='), c => c.charCodeAt(0));
        const dt = new DataTransfer();
        dt.items.add(new File([png], 'shot.png', { type: 'image/png' }));
        const ta = %s[0].querySelector('textarea');
        ta.dispatchEvent(new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true }));
    })()""" % VISIBLE)
    wait_screen(".cache/opnterm/paste/", "the pasted image's path", 30)
    notice = b.wait("document.querySelector('.term-notice')?.innerText.startsWith('Image pasted as') "
                    "&& document.querySelector('.term-notice').innerText", "the pasted note", 10)
    b.type("")
    wait_screen("70 /", "the image on the host (70 bytes)")
    print("2b pasted an image:", notice)

    # The PTY follows the window.
    b.call("Emulation.setDeviceMetricsOverride", width=900, height=600, deviceScaleFactor=1, mobile=False)
    time.sleep(0.8)
    b.type("stty size")
    time.sleep(1.0)
    small = [l for l in b.screen().split("\n") if l.strip()][-2].split()
    assert small != big and int(small[1]) < int(big[1]), (big, small)
    print("3 after a resize:", small)
    b.call("Emulation.setDeviceMetricsOverride", width=1300, height=800, deviceScaleFactor=1, mobile=False)

    # The key was saved: no question the second time; a saved private key.
    hosts()
    connect("modern-key")
    wait_screen("$", "the key sign-in prompt")
    assert not dialog(), "asked about the host key again"
    b.type("whoami")
    wait_screen("opnterm\n", "whoami")
    print("4 signed in with the vault's key, no second question")

    # Keyboard-interactive only, with no saved credential: the sign-in dialog.
    hosts()
    connect("kbd-only")
    b.wait("document.querySelector('.dialog')?.innerText.includes('Sign in to')", "the sign-in dialog")
    b.js("""(() => { const i = document.querySelectorAll('.dialog input');
        i[0].value = 'opnterm'; i[1].value = 'opnterm';
        document.querySelector('.dialog form').requestSubmit(); })()""")
    b.wait("document.querySelector('.dialog')?.innerText.includes('First connection')", "its host key")
    b.click(".dialog button", "Trust and connect")
    wait_screen("$", "the keyboard-interactive prompt")
    print("5 keyboard-interactive sign-in")

    # Telnet straight through the relay: a warning first.
    hosts()
    connect("telnet-direct")
    d = b.wait("document.querySelector('.dialog')?.innerText", "the Telnet warning")
    assert "not encrypted" in d.lower() or "unencrypted" in d.lower(), d
    b.click(".dialog button", "Connect anyway")
    wait_screen("login:", "the Telnet login", 30)
    b.type("opnterm")
    wait_screen("assword", "the Telnet password prompt")
    b.type("opnterm")
    time.sleep(1.5)
    b.type("echo telnet-$((2+3))")
    wait_screen("telnet-5", "Telnet output")
    print("6 Telnet, after the warning")

    # Telnet through a jump host: encrypted to the jump host, no warning.
    hosts()
    connect("telnet-via")
    time.sleep(1.0)
    assert not dialog(), "warned about Telnet through a jump host"
    wait_screen("login:", "the Telnet login through the jump host", 30)
    print("7 Telnet through a jump host, no warning")

    # tmux: the session survives a dropped connection. When the host
    # already runs one, the list comes first: Connect attaches to it.
    tmux_tab = ".tabview:not(.hidden) .tmux-tab"
    names = "[...document.querySelectorAll('%s .tmux-name')].map(n => n.innerText.trim())" % tmux_tab
    hosts()
    connect("tmux-box")
    b.wait("!!document.querySelector('%s .tmux-connect') || !!" % tmux_tab
           + ACTIVE + "?.querySelector('.xterm-rows')?.innerText.includes('$')", "the list or the shell", 30)
    if b.js("!!document.querySelector('%s .tmux-connect')" % tmux_tab):
        b.js("document.querySelector('%s .tmux-connect').click()" % tmux_tab)
    wait_screen("$", "the tmux shell", 30)
    time.sleep(3)
    b.type("export MARK=kept-$((40+2))")
    time.sleep(0.5)
    b.type("kill -HUP $PPID 2>/dev/null; tmux detach")
    bar = "[...document.querySelectorAll('.tabview:not(.hidden) .term-bar button')]"
    # `tmux detach` ends the session command cleanly: with the default
    # "Close the tab" the tab closes (a signal or a server close keeps it
    # with Reconnect). Either way the same tmux session comes back. A closed
    # tab hands the view to a neighbour, which has a terminal of its own, so
    # "closed" is the tab missing from the strip.
    ended = b.wait(
        "(" + bar + ".some(x => x.innerText == 'Reconnect') ? 'bar' : "
        "(![...document.querySelectorAll('.tabstrip .tab-title')].some(t => t.innerText.trim() == 'tmux-box') ? 'closed' : ''))",
        "the Reconnect bar or the tab closing", 20)
    if ended == "bar":
        b.js(bar + ".find(x => x.innerText == 'Reconnect').click()")
    else:
        hosts()
        connect("tmux-box")
        b.wait("!!document.querySelector('%s .tmux-connect')" % tmux_tab, "the running session", 30)
        b.js("document.querySelector('%s .tmux-connect').click()" % tmux_tab)
    time.sleep(3)
    b.type("echo $MARK")
    wait_screen("kept-42", "the same tmux session")
    print("8 reconnected to the same tmux session")

    # The host's tmux button: its sessions, each with Connect, Rename, End.
    hosts()
    b.js("window.__row('tmux-box').querySelector('.tmux-btn').click()")
    b.wait("document.querySelector('.tool-strip .tool.on')?.innerText.trim() == 'tmux'",
           "the tmux sessions tab", 20)
    b.wait(names + ".includes('opnterm-tmux-box')", "the session in the list", 30)
    b.shot("w3-8b-tmux-sessions.png")
    b.js("[...document.querySelectorAll('%s .tmux-session')].find(r => r.querySelector('.tmux-name').innerText.trim() == 'opnterm-tmux-box')"
         ".querySelector('.tmux-rename-btn').click()" % tmux_tab)
    b.wait("!!document.querySelector('%s .tmux-rename input')" % tmux_tab, "the rename field")
    b.js("""(() => { const i = document.querySelector('%s .tmux-rename input');
        i.value = 'work'; i.dispatchEvent(new Event('input', {bubbles: true}));
        i.form.requestSubmit(); })()""" % tmux_tab)
    b.wait(names + ".includes('work') && !" + names + ".includes('opnterm-tmux-box')", "the renamed session", 20)
    print("8b tmux button: lists opnterm-tmux-box, renamed it to work")

    # Opening the host again with a session running: the list comes first;
    # Connect attaches to it (the mark is still there).
    # The host's tab still has its terminal, and the row's button shows
    # that; close the tab first so the host is opened afresh.
    b.js("[...document.querySelectorAll('.tabstrip .tab:not(.page-tab)')]"
         ".find(t => t.innerText.includes('tmux-box')).querySelector('.tab-close').click()")
    b.wait("![...document.querySelectorAll('.tabstrip .tab:not(.page-tab)')].some(t => t.innerText.includes('tmux-box'))",
           "the host's tab closed", 20)
    hosts()
    connect("tmux-box")
    b.wait(names + ".includes('work')", "the running sessions before the terminal", 30)
    assert b.js("!!document.querySelector('%s .tmux-new')" % tmux_tab)
    b.shot("w3-8c-tmux-pick.png")
    b.js("[...document.querySelectorAll('%s .tmux-session')].find(r => r.querySelector('.tmux-name').innerText.trim() == 'work')"
         ".querySelector('.tmux-connect').click()" % tmux_tab)
    wait_screen("$", "the attached session", 30)
    time.sleep(3)
    b.type("echo $MARK-again")
    wait_screen("kept-42-again", "the same session, picked from the list")
    # The fixture outlives the run: leave no session behind.
    b.type("tmux kill-server")
    time.sleep(1)
    print("8c connecting with a session running: picked it from the list, attached")

    # Locked: terminals hidden, still running after unlocking.
    b.settings("Lock")
    b.wait("document.querySelector('h1')?.innerText == 'Locked'", "the locked screen")
    assert b.js("document.querySelector('.sessions').classList.contains('hidden')")
    b.js("document.querySelector('input[type=password]').value = %s; document.querySelector('form button[type=submit]').click()"
         % json.dumps(PASSWORD))
    b.wait("document.querySelector('h1')?.innerText != 'Locked'", "unlocked")
    b.wait("[...document.querySelectorAll('.tab .tab-name')].some(t => t.innerText.trim() == 'modern')",
           "the terminal's tab back")
    b.js("[...document.querySelectorAll('.tab .tab-name')].find(t => t.innerText.trim() == 'modern').click()")
    time.sleep(0.3)
    b.type("echo still-$((1+1))")
    wait_screen("still-2", "the session after unlocking")
    print("9 locked with sessions open: hidden, alive after unlocking")

    n = b.js("document.querySelectorAll('.tab-close').length")
    b.js("document.querySelector('.tab-close').click()")
    b.wait("document.querySelectorAll('.tab-close').length == %d" % (n - 1), "a tab closed")
    # A closed tab reloads "Running on the server"; let that answer come
    # before signing out, or the server can end the session first and the
    # request is refused (a 401 in the console).
    time.sleep(1.5)
    b.settings("Sign out")
    b.wait("document.querySelector('h1')?.innerText == 'Sign in'", "signed out")
    assert b.js("document.querySelectorAll('.xterm').length") == 0, "terminals left after signing out"
    print("10 closed a tab; signing out ended the rest")
    b.assert_clean("11")
