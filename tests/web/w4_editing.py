# SPDX-License-Identifier: GPL-3.0-or-later
"""Editing (phase W4): a folder with an inherited login, a host in it that
connects, a key credential loaded from a file and used, snippets, workspace
defaults, a conflict between two tabs (two devices) and Restore, deleting a
folder with its host, a folder and a credential made from inside the host
editor, and the header's Dashboard button."""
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
        t.click(".seg", name)

    def rows(t):
        return t.js("[...document.querySelectorAll('.rows .row')].map(r => r.innerText.replace(/\\n/g, ' | '))")

    def submit(t):
        t.js("document.querySelector('.details form.editor').requestSubmit()")

    def heading(t, text, what):
        t.wait("document.querySelector('.details h2')?.innerText == %s" % json.dumps(text), what)

    def wait_screen(t, text, what, timeout=25):
        t.wait(ACTIVE + "?.querySelector('.xterm-rows')?.innerText.includes(%s)" % json.dumps(text), what, timeout)

    def host_row(t, name):
        t.js("[...document.querySelectorAll('.row.host')].find(r => r.querySelector('.name').innerText == %s).click()"
             % json.dumps(name))

    def back_to_hosts(t):
        t.js("[...document.querySelectorAll('nav.tabs .tab')].find(x => x.innerText == 'Hosts')?.click()")

    # A folder whose hosts sign in with the saved "Fixture" password.
    a.click(".toolbar button", "New folder")
    heading(a, "New folder", "the folder editor")
    a.js("window.__set('Name', 'Web lab')")
    a.js("window.__pick('Login', 'A saved credential')")
    a.wait("!!window.__label('Saved credential')", "the credential choice")
    a.js("window.__pick('Saved credential', 'Fixture · Password')")
    submit(a)
    a.wait("[...document.querySelectorAll('.row.folder')].some(r => r.innerText.includes('Web lab'))", "the folder")
    print("2 folder made")

    # A host in it: the login is inherited, and the editor says from where.
    a.click(".toolbar button", "New host")
    heading(a, "New host", "the host editor")
    a.js("window.__set('Name', 'made-in-web')")
    a.js("window.__pick('Folder', 'Web lab')")
    a.js("window.__set('Address', '127.0.0.1')")
    a.js("window.__set('Port', '2222')")
    time.sleep(0.2)
    inherited = a.js("window.__options('Login')[0]")
    assert "Fixture" in inherited and "Web lab" in inherited, inherited
    submit(a)
    heading(a, "made-in-web", "the host's details")
    print("3 host made; login inherited:", inherited)

    a.click(".details .actions button", "Connect")
    a.wait("document.querySelector('.dialog')?.innerText.includes('First connection')", "the host key")
    a.click(".dialog button", "Trust and connect")
    wait_screen(a, "$", "the prompt")
    a.type("echo made-$((1+1))")
    wait_screen(a, "made-2", "output")
    print("4 connected to the host made in the browser")
    back_to_hosts(a)

    # A key credential, loaded from a file.
    section(a, "Credentials")
    a.click(".toolbar button", "New credential")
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
    section(a, "Hosts")
    host_row(a, "made-in-web")
    heading(a, "made-in-web", "details")
    a.click(".details .actions button", "Edit")
    heading(a, "Edit host", "the host editor")
    a.js("window.__pick('Login', 'A saved credential')")
    a.wait("!!window.__label('Saved credential')", "the credential choice")
    a.js("window.__pick('Saved credential', 'Ops key')")
    submit(a)
    a.wait("document.querySelector('.details')?.innerText.includes('a saved key')", "the host using the key")
    section(a, "Credentials")
    used = [r for r in rows(a) if "Ops key" in r]
    assert any("made-in-web" in r or "1 host" in r for r in used), used
    section(a, "Hosts")
    host_row(a, "made-in-web")
    heading(a, "made-in-web", "details")
    a.click(".details .actions button", "Connect")
    time.sleep(0.5)
    assert not a.js("!!document.querySelector('.dialog')"), "asked about the host key again"
    wait_screen(a, "$", "the key sign-in prompt")
    a.type("whoami")
    wait_screen(a, "opnterm\n", "whoami")
    print("6 the credential list shows its use; the host signs in with it")
    back_to_hosts(a)

    # Snippets: make, rename, delete.
    section(a, "Snippets")
    a.click(".toolbar button", "New snippet")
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
    section(a, "Hosts")
    section(b, "Hosts")
    for t, name in ((a, "from-a"), (b, "from-b")):
        t.js("""(() => { const f = [...document.querySelectorAll('.row.folder')].find(r => r.innerText.includes('Web lab'));
            if (f.getAttribute('aria-expanded') != 'true') f.click(); })()""")
        t.wait("[...document.querySelectorAll('.row.host .name')].some(n => n.innerText == 'made-in-web')", "the host")
        host_row(t, "made-in-web")
        heading(t, "made-in-web", "details")
        t.click(".details .actions button", "Edit")
        heading(t, "Edit host", "the editor")
        t.js("window.__set('Name', %s)" % json.dumps(name))
        submit(t)
        heading(t, name, "saved as " + name)
        time.sleep(3)  # synced
    b.wait("document.querySelector('.seg .badge')?.innerText == '1'", "the conflict badge")
    section(b, "Workspace")
    notice = b.wait("document.querySelector('.notices li')?.innerText", "the conflict notice")
    b.click(".notices button", "Restore")
    b.wait("!document.querySelector('.notices li')", "the notice gone")
    time.sleep(3)
    a.click("header button", "Refresh")
    a.wait("[...document.querySelectorAll('.row.host .name')].some(n => n.innerText == 'from-a')",
           "the restored name in the first tab", 15)
    print("9 conflict shown in the second tab; Restore reached the first:", notice.split("\n")[0])

    # Delete the folder with its host.
    a.js("[...document.querySelectorAll('.folder-line')].find(l => l.innerText.includes('Web lab')).querySelector('button.icon').click()")
    heading(a, "Edit folder", "the folder editor")
    a.click(".details button", "Delete")
    a.wait("![...document.querySelectorAll('.row')].some(r => r.innerText.includes('Web lab') || r.innerText.includes('from-a'))",
           "the folder gone")
    time.sleep(3)
    b.click("header button", "Refresh")
    b.wait("![...document.querySelectorAll('.row')].some(r => r.innerText.includes('Web lab'))",
           "the folder gone in the second tab", 15)
    print("10 folder and its host deleted, on both tabs")

    # A folder and a credential made from the host editor: it stays open,
    # with what was typed, and chooses them.
    def chosen(t, label):
        return t.js("window.__label(%s).querySelector('select').selectedOptions[0]?.text" % json.dumps(label))

    def heading_text(t):
        return t.js("document.querySelector('.details h2')?.innerText")

    section(a, "Hosts")
    a.click(".toolbar button", "New host")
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
    heading(a, "inline-made", "the host saved")
    assert "Inline lab" in str(rows(a)), rows(a)
    # The settings the apps used to own are kept and shown again.
    a.click(".details .actions button", "Edit")
    heading(a, "Edit host", "the host editor again")
    assert chosen(a, "SSH algorithms").startswith("Also older ones"), chosen(a, "SSH algorithms")
    assert chosen(a, "Collect metrics") == "On", chosen(a, "Collect metrics")
    assert chosen(a, "Run sessions on the server") == "Credential kept on the server"
    a.click(".details button", "Cancel")
    print("11 folder and credential made inside the host editor, typed fields kept; algorithms and metrics saved")

    # Dashboard from anywhere: the header button.
    a.click("header button", "Dashboard")
    a.wait("document.querySelector('.seg.current')?.innerText.startsWith('Dashboard')", "the dashboard")
    # Hosts the server does not check, each with a way to set it up.
    a.wait("!!document.querySelector('.unchecked-row')", "the hosts not checked", 20)
    a.js("document.querySelector('.unchecked-row button').click()")
    heading(a, "Edit host", "the host editor from the Dashboard")
    a.click(".details button", "Cancel")
    print("12 Dashboard button; unchecked hosts open their editor")

    a.assert_clean("13 first tab:")
    b.assert_clean("14 second tab:")
