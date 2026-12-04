# SPDX-License-Identifier: GPL-3.0-or-later
"""Editing (phase W4): a folder with an inherited login, a host in it that
connects, a key credential loaded from a file and used, snippets, workspace
defaults, a conflict between two tabs (two devices) and Restore, deleting a
folder with its host, a folder and a credential made from inside the host
editor, and the page tab back to the Dashboard. Everything is reached as in
the apps: the sidebar's rows and their right-click menus, New host,
Credentials and the Settings menu."""
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import KEY, VISIBLE, Browser  # noqa: E402

ACTIVE = VISIBLE + "[0]"

with Browser(1300, 900) as a:
    a.open()
    a.sign_in()
    print("1 signed in")

    def section(t, name):
        if name == "Credentials":
            t.js("document.querySelector('.side-foot .ghost').click()")
        elif name == "Snippets":
            t.settings("Snippets\u2026")
        elif name == "Workspace":
            t.settings("Workspace settings\u2026")

    def rows(t):
        return t.js("[...document.querySelectorAll('.rows .row')].map(r => r.innerText.replace(/\\n/g, ' | '))")

    def submit(t):
        t.js("document.querySelector('.details form.editor').requestSubmit()")

    def heading(t, text, what):
        t.wait("document.querySelector('.details h2')?.innerText == %s" % json.dumps(text), what)

    def wait_screen(t, text, what, timeout=25):
        t.wait(ACTIVE + "?.querySelector('.xterm-rows')?.innerText.includes(%s)" % json.dumps(text), what, timeout)

    def has_row(t, name, what, timeout=20):
        t.wait("[...document.querySelectorAll('.host-row .name, .folder-name')].some(n => n.innerText == %s)"
               % json.dumps(name), what, timeout)

    def expand(t, folder):
        t.js("""(() => { const f = window.__row(%s);
            if (f.getAttribute('aria-expanded') != 'true') f.querySelector('.chev').click(); })()"""
             % json.dumps(folder))

    def connect(t, name):
        t.js("window.__row(%s).querySelector('.term-btn').click()" % json.dumps(name))

    def back_to_hosts(t):
        t.js("document.querySelector('.page-tab').click()")

    # A folder whose hosts sign in with the saved "Fixture" password.
    a.js("document.querySelector('.ws-head .plus').click()")
    heading(a, "New folder", "the folder editor")
    a.js("window.__set('Name', 'Web lab')")
    a.js("window.__pick('Login', 'A saved credential')")
    a.wait("!!window.__label('Saved credential')", "the credential choice")
    a.js("window.__pick('Saved credential', 'Fixture · Password')")
    submit(a)
    has_row(a, "Web lab", "the folder")
    print("2 folder made")

    # A host in it: the login is inherited, and the editor says from where.
    a.js("document.querySelector('.side-foot .new-host').click()")
    heading(a, "New host", "the host editor")
    a.js("window.__set('Name', 'made-in-web')")
    a.js("window.__pick('Folder', 'Web lab')")
    a.js("window.__set('Address', '127.0.0.1')")
    a.js("window.__set('Port', '2222')")
    time.sleep(0.2)
    inherited = a.js("window.__options('Login')[0]")
    assert "Fixture" in inherited and "Web lab" in inherited, inherited
    submit(a)
    expand(a, "Web lab")
    has_row(a, "made-in-web", "the host in the sidebar")
    print("3 host made; login inherited:", inherited)

    connect(a, "made-in-web")
    a.wait("document.querySelector('.dialog')?.innerText.includes('First connection')", "the host key")
    a.click(".dialog button", "Trust and connect")
    wait_screen(a, "$", "the prompt")
    a.type("echo made-$((1+1))")
    wait_screen(a, "made-2", "output")
    print("4 connected to the host made in the browser")
    back_to_hosts(a)

    # A key credential, loaded from a file.
    section(a, "Credentials")
    a.click(".list .toolbar button", "New credential")
    heading(a, "New credential", "the credential editor")
    a.js("window.__set('Name', 'Ops key')")
    a.js("window.__set('Username', 'opnterm')")
    a.js("window.__set('Signs in with', 'key')")
    a.wait("!!document.querySelector('.details input[type=file]')", "the file input")
    a.set_files(".details input[type=file]", [KEY])
    a.wait("[...document.querySelectorAll('.details p')].some(p => p.innerText.startsWith('Private key set'))",
           "the key loaded")
    a.js("document.querySelectorAll('.details input[type=password]')[0].value = 'opnterm'")
    submit(a)
    a.wait("[...document.querySelectorAll('.rows .row')].some(r => r.innerText.includes('Ops key'))", "the credential")
    print("5 key credential made from a file")

    # The host uses it now; it signs in with the key.
    a.row_menu("made-in-web", "Edit\u2026")
    heading(a, "Edit host", "the host editor")
    a.js("window.__pick('Login', 'A saved credential')")
    a.wait("!!window.__label('Saved credential')", "the credential choice")
    a.js("window.__pick('Saved credential', 'Ops key')")
    submit(a)
    a.wait("!document.querySelector('.details form.editor')", "the host saved")
    a.row_menu("made-in-web", "Edit\u2026")
    heading(a, "Edit host", "the host editor")
    a.wait("window.__label('Saved credential')?.querySelector('select').selectedOptions[0]?.text.startsWith('Ops key')",
           "the host using the key")
    section(a, "Credentials")
    a.wait("[...document.querySelectorAll('.rows .row')].some(r => r.innerText.includes('Ops key'))", "the list")
    used = [r for r in rows(a) if "Ops key" in r]
    assert any("made-in-web" in r or "1 host" in r for r in used), used
    connect(a, "made-in-web")
    time.sleep(0.5)
    assert not a.js("!!document.querySelector('.dialog')"), "asked about the host key again"
    wait_screen(a, "$", "the key sign-in prompt")
    a.type("whoami")
    wait_screen(a, "opnterm\n", "whoami")
    print("6 the credential list shows its use; the host signs in with it")
    back_to_hosts(a)

    # Snippets: make, rename, delete.
    section(a, "Snippets")
    a.click(".list .toolbar button", "New snippet")
    heading(a, "New snippet", "the snippet editor")
    a.js("window.__set('Name', 'disk')")
    a.js("window.__set('Command', 'df -h')")
    submit(a)
    heading(a, "Edit snippet", "the snippet saved")
    a.js("window.__set('Name', 'disk usage')")
    submit(a)
    a.wait("[...document.querySelectorAll('.rows .row')].some(r => r.innerText.includes('disk usage'))", "renamed")
    a.click(".details button", "Delete")
    a.wait("![...document.querySelectorAll('.rows .row')].some(r => r.innerText.includes('disk'))", "deleted")
    print("7 snippet made, renamed and deleted")

    # Workspace defaults.
    section(a, "Workspace")
    a.wait("!!window.__label('Start in tmux')", "the defaults")
    a.js("window.__set('Start in tmux', 'off')")
    submit(a)
    a.wait("document.querySelector('.details')?.innerText.includes('Saved.')", "the defaults saved")
    a.wait("document.querySelector('.details')?.innerText.includes('Everything is synced.')", "synced", 15)
    print("8 workspace defaults saved and synced")

    # A second tab (another device): both rename the same host.
    b = a.browser.new_page()
    b.open()
    b.sign_in()
    for t, name in ((a, "from-a"), (b, "from-b")):
        expand(t, "Web lab")
        has_row(t, "made-in-web", "the host")
        t.row_menu("made-in-web", "Edit\u2026")
        heading(t, "Edit host", "the editor")
        t.js("window.__set('Name', %s)" % json.dumps(name))
        submit(t)
        has_row(t, name, "saved as " + name)
        time.sleep(3)  # synced
    b.wait("document.querySelector('.statusbar .conflicts')?.innerText == '1 conflict'", "the conflict in the status bar")
    b.js("document.querySelector('.statusbar .conflicts').click()")
    notice = b.wait("document.querySelector('.notices li')?.innerText", "the conflict notice")
    b.click(".notices button", "Restore")
    b.wait("!document.querySelector('.notices li')", "the notice gone")
    time.sleep(3)
    a.settings("Sync now")
    has_row(a, "from-a", "the restored name in the first tab", 15)
    print("9 conflict shown in the second tab; Restore reached the first:", notice.split("\n")[0])

    # Delete the folder with its host.
    a.row_menu("Web lab", "Delete\u2026")
    asked = a.js("window.__asked[window.__asked.length - 1]")
    assert "Web lab" in asked, asked
    TREE = "[...document.querySelectorAll('.host-row, .folder-row')]"
    a.wait("!" + TREE + ".some(r => r.innerText.includes('Web lab') || r.innerText.includes('from-a'))",
           "the folder gone")
    time.sleep(3)
    b.settings("Sync now")
    b.wait("!" + TREE + ".some(r => r.innerText.includes('Web lab'))", "the folder gone in the second tab", 15)
    print("10 folder and its host deleted, on both tabs")

    # A folder and a credential made from the host editor: it stays open,
    # with what was typed, and chooses them.
    def chosen(t, label):
        return t.js("window.__label(%s).querySelector('select').selectedOptions[0]?.text" % json.dumps(label))

    def heading_text(t):
        return t.js("document.querySelector('.details h2')?.innerText")

    a.js("document.querySelector('.side-foot .new-host').click()")
    heading(a, "New host", "the host editor")
    a.js("window.__set('Name', 'inline-made')")
    a.js("window.__set('Address', '127.0.0.1')")
    a.click(".details button", "New folder…")
    a.wait("!!window.__label('New folder')", "the new folder field")
    a.js("window.__set('New folder', 'Inline lab')")
    a.click(".details button", "Create folder")
    a.wait("window.__label('Folder').querySelector('select').selectedOptions[0]?.text == 'Inline lab'",
           "the new folder chosen")
    a.js("window.__pick('Login', 'A saved credential')")
    a.click(".details button", "New credential…")
    a.wait("!!window.__label('Credential name')", "the new credential fields")
    a.js("window.__set('Credential name', 'Inline cred')")
    a.js("window.__set('Username', 'opnterm')")
    a.js("window.__label('Password').querySelector('input').value = 'opnterm'")
    a.click(".details button", "Create credential")
    a.wait("window.__label('Saved credential').querySelector('select').selectedOptions[0]?.text.startsWith('Inline cred')",
           "the new credential chosen")
    assert heading_text(a) == "New host", heading_text(a)
    assert a.js("window.__label('Name').querySelector('input').value") == "inline-made"
    assert a.js("window.__label('Address').querySelector('input').value") == "127.0.0.1"
    a.js("window.__pick('SSH algorithms', 'Also older ones')")
    a.js("window.__pick('Collect metrics', 'On')")
    # Metrics need the credential kept on the server: asked, and switched.
    asked = a.js("window.__asked[window.__asked.length - 1]")
    assert asked.startswith("Collect metrics needs the credential kept on the server"), asked
    assert chosen(a, "Run sessions on the server") == "Credential kept on the server", \
        chosen(a, "Run sessions on the server")
    submit(a)
    has_row(a, "Inline lab", "the new folder in the sidebar")
    expand(a, "Inline lab")
    has_row(a, "inline-made", "the host saved")
    # The settings the apps used to own are kept and shown again.
    a.row_menu("inline-made", "Edit\u2026")
    heading(a, "Edit host", "the host editor again")
    assert chosen(a, "SSH algorithms").startswith("Also older ones"), chosen(a, "SSH algorithms")
    assert chosen(a, "Collect metrics") == "On", chosen(a, "Collect metrics")
    assert chosen(a, "Run sessions on the server") == "Credential kept on the server"
    a.click(".details button", "Cancel")
    print("11 folder and credential made inside the host editor, typed fields kept; algorithms and metrics saved")

    # Back to the Dashboard: the page tab, clicked again.
    a.row_menu("inline-made", "Edit\u2026")
    heading(a, "Edit host", "the editor")
    a.js("document.querySelector('.page-tab').click()")
    a.wait("!!document.querySelector('.dashboard-page')", "the dashboard")
    # Hosts the server does not check, each with a way to set it up.
    a.wait("!!document.querySelector('.unchecked-row')", "the hosts not checked", 20)
    a.js("document.querySelector('.unchecked-row button').click()")
    heading(a, "Edit host", "the host editor from the Dashboard")
    a.click(".details button", "Cancel")
    print("12 the page tab goes back to the Dashboard; unchecked hosts open their editor")

    a.assert_clean("13 first tab:")
    b.assert_clean("14 second tab:")
