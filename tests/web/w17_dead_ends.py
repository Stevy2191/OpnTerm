# SPDX-License-Identifier: GPL-3.0-or-later
"""No "use the OpnTerm app" dead ends (0.4.2, part 3), with a backup made
by the app's code (tests/web/fixtures/dead-ends.opnbackup): a host whose
saved credential was deleted offers Choose a credential, which opens its
editor there; a changed host key is replaced from the page; a custom SSH
algorithm set made in the app is edited in the Security section (and
checked: one of each kind); the Terminal section's settings are edited and
kept; and the Forwarding section shows the server's tunnels for the host, with New
tunnel."""
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import VISIBLE, Browser  # noqa: E402

HERE = os.path.dirname(os.path.abspath(__file__))
BACKUP = os.path.join(HERE, "fixtures", "dead-ends.opnbackup")
PASSPHRASE = "dead ends passphrase"
ACTIVE = VISIBLE + "[0]"


def show(b, name):
    """Shows the workspace holding host `name` (the drawer lists one at a
    time): old-key is in "Key changed", the others in "Dead ends"."""
    want = "Key changed" if name == "old-key" else "Dead ends"
    if b.js("(document.querySelector('.ws-switch-name')?.innerText || '').trim()") != want:
        b.show_workspace(want)


def connect(b, name):
    """Opens `name` afresh. The row's button shows the host's tab when it
    has one (the tool strip), so a tab left from an earlier try is closed
    first."""
    tab = ("[...document.querySelectorAll('.tabstrip .tab:not(.page-tab)')]"
           ".find(t => t.querySelector('.tab-title')?.innerText.trim() == %s)" % json.dumps(name))
    if b.js("!!" + tab):
        b.js(tab + ".querySelector('.tab-close').click()")
        b.wait("!" + tab, "the old tab of " + name + " closed", 20)
    show(b, name)
    b.js("window.__row(%s).querySelector('.term-btn').click()" % json.dumps(name))


def wait_screen(b, text, what, timeout=30):
    b.wait(ACTIVE + "?.querySelector('.xterm-rows')?.innerText.includes(%s)" % json.dumps(text),
           what, timeout)


def trust_if_asked(b):
    b.wait("document.querySelector('.dialog')?.innerText.includes('First connection') "
           "|| (" + ACTIVE + "?.querySelector('.xterm-rows')?.innerText || '').includes('$')",
           "the host key or the prompt", 30)
    if b.js("!!document.querySelector('.dialog')"):
        b.click(".dialog button", "Trust and connect")


def edit(b, name, tab=None):
    show(b, name)
    b.row_menu(name, "Edit…")
    b.dialog(name)
    if tab:
        b.js("window.__tab(%s)" % json.dumps(tab))


def chosen(b, label):
    return b.js("window.__label(%s).querySelector('select').selectedOptions[0]?.text" % json.dumps(label))


def checked(b, alg):
    return b.js("document.getElementById(%s).checked" % json.dumps("alg-" + alg))


def closed(b, what):
    b.wait("!document.querySelector('.modal')", what)


with Browser(1300, 900) as b:
    b.open()
    b.sign_in()

    # The app's backup: two workspaces.
    b.open_settings("General")
    b.js("document.querySelector('.settings-page .restore').click()")
    b.dialog("Restore from a backup")
    b.set_files("#restore-file", [BACKUP])
    b.wait("!!document.querySelector('#restore-passphrase')", "the passphrase step")
    b.js("window.__set('Passphrase', %s)" % json.dumps(PASSPHRASE))
    b.save()
    b.wait("!!document.querySelector('#restore-rows')", "the backup's workspaces", 60)
    b.save()
    b.wait("window.__top()?.querySelector('p.ok')?.innerText == '2 workspaces restored.'", "the restore", 30)
    b.save()
    b.close_settings()
    for name in ("cred-gone", "old-switch", "old-key"):
        show(b, name)
        b.wait("!!window.__row(%s)" % json.dumps(name), name)
    print("1 the app's backup restored: Dead ends and Key changed")

    # A deleted credential: Choose a credential opens the host's editor.
    edit(b, "cred-gone")
    b.cancel()
    closed(b, "the editor closed")
    b.credentials()
    b.js("[...document.querySelectorAll('.cred-item')].find(r => r.innerText.includes('Soon gone')).click()")
    b.wait("document.querySelector('#cred-title')?.innerText == 'Soon gone'", "the credential's detail")
    b.js("[...document.querySelectorAll('.cred-actions button')].find(x => x.innerText.trim() == 'Edit').click()")
    b.dialog("Edit credential")
    b.js("window.__asked = []")
    b.click(".modal button", "Delete…")
    asked = b.wait("window.__asked[0]", "the question")
    assert "used by 1 host" in asked, asked
    b.wait("!document.querySelector('.modal') "
           "&& ![...document.querySelectorAll('.cred-item')].some(r => r.innerText.includes('Soon gone'))",
           "the credential deleted, the page on the next row")
    assert b.js("!!document.querySelector('#cred-title')"), "no credential picked after the delete"
    connect(b, "cred-gone")
    b.wait("document.querySelector('.banner.err')?.innerText.includes('was deleted')", "the error")
    text = b.js("document.querySelector('.banner.err').innerText")
    assert "OpnTerm app" not in text, text
    fix = b.js("document.querySelector('.banner.err .fix')?.innerText")
    assert fix == "Choose a credential", fix
    b.shot("w17-1-deleted-credential.png")
    b.js("document.querySelector('.banner.err .fix').click()")
    b.dialog("cred-gone", "the host editor")
    assert b.js("window.__top().querySelector('.modal-tab.current').innerText.trim()") == "Basics"
    assert not b.js("!!document.querySelector('.banner.err')")
    b.js("window.__seg('Sign in as', 'Saved credential')")
    b.wait("!!window.__label('Saved credential')", "the credential choice")
    b.js("window.__pick('Saved credential', 'Fixture login')")
    b.save()
    closed(b, "the host saved")
    connect(b, "cred-gone")
    trust_if_asked(b)
    wait_screen(b, "$", "the prompt")
    print("2 a deleted credential: the error says so, Choose a credential, and it connects")

    # A changed host key: replaced from the page.
    connect(b, "old-key")
    b.wait("document.querySelector('.dialog')?.innerText.includes('Keep saved key')", "the changed key")
    assert "OpnTerm app" not in b.js("document.querySelector('.dialog').innerText")
    b.shot("w17-2-changed-key.png")
    b.click(".dialog button", "Replace saved key…")
    b.wait("[...document.querySelectorAll('.dialog button')].some(x => x.innerText == 'Replace and connect')",
           "the second click")
    b.click(".dialog button", "Replace and connect")
    wait_screen(b, "$", "the prompt")
    print("3 a changed host key replaced in the browser, and it connects")

    # A custom algorithm set from the app: the fixture refuses it, and it
    # is edited here.
    connect(b, "old-switch")
    wait_screen(b, "in common", "no key exchange in common")
    assert "OpnTerm app" not in b.js(ACTIVE + ".querySelector('.xterm-rows').innerText")
    edit(b, "old-switch", "Security")
    assert b.js("window.__segval('Algorithms')") == "Override", b.js("window.__segval('Algorithms')")
    assert b.js("document.getElementById('alg-legacy').checked")
    assert checked(b, "diffie-hellman-group1-sha1") and not checked(b, "curve25519-sha256")
    assert checked(b, "ssh-ed25519") and checked(b, "hmac-sha1")
    b.shot("w17-3-algorithms.png")
    # Nothing left for key exchange: refused.
    b.js("document.getElementById('alg-diffie-hellman-group1-sha1').click()")
    b.save()
    b.wait("window.__top().querySelector('.err')?.innerText.includes('one key exchange algorithm')",
           "one of each kind")
    b.js("document.getElementById('alg-curve25519-sha256').click()")
    b.save()
    closed(b, "the set saved")
    edit(b, "old-switch", "Security")
    assert checked(b, "curve25519-sha256") and not checked(b, "diffie-hellman-group1-sha1")
    # Legacy off: the legacy ones are off and can't be ticked.
    b.js("document.getElementById('alg-legacy').click()")
    assert not checked(b, "hmac-sha1")
    assert b.js("document.getElementById('alg-hmac-sha1').disabled")
    b.cancel()
    closed(b, "the editor closed")
    connect(b, "old-switch")
    trust_if_asked(b)
    wait_screen(b, "$", "the prompt")
    print("4 a custom algorithm set made in the app, edited in the Security section, connects")

    # The Terminal section.
    edit(b, "old-key", "Terminal")
    b.js("window.__set('Scrollback', 'lots')")
    b.save()
    b.wait("window.__top().querySelector('.err')?.innerText.startsWith('Scrollback must be')", "a bad number")
    b.js("window.__set('Scrollback', '4000'); window.__set('Font size', '15')")
    assert b.js("window.__switch('Sudo password').checked") is False, "filling sudo is off by default"
    b.js("window.__flip('Save terminal output'); window.__flip('Sudo password')")
    b.save()
    closed(b, "the terminal settings saved")
    edit(b, "old-key", "Terminal")
    assert b.js("window.__label('Scrollback').querySelector('input').value") == "4000"
    assert b.js("window.__label('Font size').querySelector('input').value") == "15"
    assert b.js("window.__switch('Save terminal output').checked") is True
    # Filling sudo prompts is off by default, so the flip turned it on.
    assert b.js("window.__switch('Sudo password').checked") is True
    b.shot("w17-4-terminal.png")
    b.cancel()
    closed(b, "the editor closed")
    print("5 scrollback, font size, logging and sudo filling edited in the browser")

    # Nothing to set for it: hosts connect from the server.
    edit(b, "cred-gone", "Connection")
    text = b.js("window.__top().innerText")
    assert "Server sessions" not in text and "Connect from" not in text, "the old setting"
    b.cancel()
    closed(b, "the editor closed")
    # The server's sessions key was pinned at sign-in (#75): the session runs
    # on the server without opening Settings first, and does not fall back.
    connect(b, "cred-gone")
    wait_screen(b, "$", "the prompt on the server")
    assert "run this session" not in b.js(ACTIVE + ".querySelector('.xterm-rows').innerText"), \
        "the session fell back to this browser"
    edit(b, "cred-gone", "Forwarding")
    b.wait("!!document.querySelector('#new-tunnel')", "New tunnel", 30)
    b.js("(() => { const i = document.querySelector('#new-tunnel'); i.value = 'not an address';"
         "i.dispatchEvent(new Event('input', {bubbles: true})) })()")
    b.click(".modal button", "New tunnel")
    b.wait("document.querySelector('.tunnel-error')?.innerText.includes('host:port')", "a bad address")
    b.js("(() => { const i = document.querySelector('#new-tunnel'); i.value = '127.0.0.1:22';"
         "i.dispatchEvent(new Event('input', {bubbles: true})) })()")
    b.click(".modal button", "New tunnel")
    b.wait("[...document.querySelectorAll('.host-tunnels .tunnel')].some(t => t.innerText.includes('127.0.0.1:22'))",
           "the tunnel", 30)
    b.shot("w17-5-tunnels.png")
    b.click(".host-tunnels button", "Remove")
    b.wait("document.querySelectorAll('.host-tunnels .tunnel').length == 0", "the tunnel removed", 30)
    b.cancel()
    closed(b, "the editor closed")
    print("6 the Forwarding section: a tunnel on the server added and removed")

    # The Server page (#76): the sidebar shows only hosts, each with a marker
    # when something of it runs on the server; the title bar's
    # Server button counts the running sessions and opens the page, with
    # (one dot per host row: its status; nothing more),
    # Running sessions, Tunnels and Scheduled snippets.
    b.wait("!!document.querySelector('.server-toggle .server-count')", "the running count", 45)
    count = "document.querySelector('.server-toggle .server-count')?.innerText.trim() ?? '0'"
    assert not b.js("!!document.querySelector('.sidebar .running-list')"), "lists left in the sidebar"
    show(b, "cred-gone")
    assert not b.js("!!window.__row('cred-gone').querySelector('.on-server')"), "a second dot on the row"
    b.js("window.__context(window.__row('cred-gone'))")
    items = b.wait("[...document.querySelectorAll('.menu .menu-item')].map(x => x.innerText)", "the host menu")
    assert "Attach to the session on the server" in items, items
    b.js("document.querySelector('.menu-backdrop').click()")
    b.js("document.querySelector('.server-toggle').click()")
    b.wait("!!document.querySelector('.server-page')", "the Server page")
    # #117: three cards; the chosen one's list shows under them.
    running = ".server-page [aria-label=\"Running sessions\"] tbody"
    b.wait(f"document.querySelector('{running}')?.innerText.includes('cred-gone')",
           "the running session", 30)
    card = "[...document.querySelectorAll('.server-card')].find(c => c.innerText.includes('{}'))"
    # The terminals still open from above, once the list is up to date (it
    # is fetched every 20 seconds).
    time.sleep(21)
    n = int(b.js(count))
    assert n >= 1, n
    assert f"{n} of 20 allowed" in b.js(card.format("Running sessions") + ".innerText")
    assert b.js(card.format("Running sessions") + ".classList.contains('chosen')")
    assert "A session nobody attaches to ends by itself after 8 h" in b.js(
        "document.querySelector('.server-page .server-list-head').innerText")
    assert b.js("document.querySelector('.server-toggle').getAttribute('aria-pressed')") == "true"
    b.shot("w17-6-server.png")
    # End: the row and the count go at once; Undo brings them back, and
    # nothing reached the server.
    rows = f"[...document.querySelectorAll('{running} tr')].filter(r => r.innerText.includes('cred-gone'))"
    had = b.js(rows + ".length")
    b.js(f"[...{rows}[0].querySelectorAll('button')].find(x => x.innerText == 'End').click()")
    b.wait(f"{rows}.length == {had - 1}", "the row gone at once", 5)
    b.wait(f"({count}) == '{n - 1}'", "the count down at once", 5)
    b.wait("document.querySelector('.toast')?.innerText.includes('Ended cred-gone session')", "the note")
    b.js("[...document.querySelectorAll('.toast button')].find(x => x.innerText == 'Undo').click()")
    b.wait(f"{rows}.length == {had}", "the row back", 30)
    b.wait(f"({count}) == '{n}'", "the count back", 30)
    b.shot("w17-6a-undo.png")
    # The Tunnels card: every SSH host the server can sign in to, to add one
    # to; the choice is remembered.
    b.wait("!!" + card.format("Tunnels"), "the Tunnels card", 45)
    b.js(card.format("Tunnels") + ".click()")
    b.wait("[...document.querySelectorAll('.server-page [aria-label=\"Tunnels\"] tbody tr')]"
           ".find(r => r.innerText.includes('cred-gone'))?.innerText.includes('Add tunnel')",
           "a host to add a tunnel to", 45)
    assert b.js("localStorage.getItem('opnterm.server-page-list')") == "tunnels"
    b.shot("w17-6b-tunnels.png")
    b.js(card.format("Scheduled snippets") + ".click()")
    b.wait("document.querySelector('.server-page [aria-label=\"Scheduled snippets\"]')"
           "?.innerText.includes('No scheduled snippets')", "the scheduled empty state")
    b.wait("document.querySelector('.server-page [aria-label=\"Scheduled snippets\"]')"
           "?.innerText.includes('Add a snippet, and an SSH host')", "what one needs")
    b.js(card.format("Running sessions") + ".click()")
    print("6b the Server page: cards, running (End and Undo), tunnels and scheduled; Attach")

    # A snippet of the workspace, scheduled on a host (#131): picked, run
    # now with its output, then deleted: the schedule says so.
    b.js("document.querySelector('.snippets-toggle').click()")
    b.wait("!!document.querySelector('aside.snippets .new-snippet')", "the snippets panel")
    for name, body in (("asks", "echo {word}"), ("said", "echo said-$((40+2))")):
        b.js("document.querySelector('aside.snippets .new-snippet').click()")
        b.dialog("New snippet", "the snippet editor")
        b.js("window.__set('Name', %s)" % json.dumps(name))
        b.js("window.__set('Commands', %s)" % json.dumps(body))
        b.save()
        closed(b, "the snippet saved")
    b.sync_now()
    b.js("if (!document.querySelector('.server-page')) document.querySelector('.server-toggle').click()")
    b.wait("!!" + card.format("Scheduled snippets"), "the Server page")
    b.js(card.format("Scheduled snippets") + ".click()")
    scheduled = ".server-page [aria-label=\"Scheduled snippets\"]"
    b.wait(f"[...document.querySelectorAll('{scheduled} button')].some(x => x.innerText == 'New scheduled snippet')",
           "New scheduled snippet")
    b.click(scheduled.replace('"', "'") + " button", "New scheduled snippet")
    b.wait("!!document.querySelector('.schedule-form')", "the form")
    form = ("[...document.querySelectorAll('.schedule-form label')]"
            ".find(l => l.firstChild.textContent.trim() == '{}').querySelector('select')")
    offered = b.js("[..." + form.format("Snippet") + ".options].map(o => o.text)")
    assert offered == ["said"], offered
    hosts = b.js("[..." + form.format("Runs on") + ".options].map(o => o.text)")
    assert "cred-gone" in hosts, hosts
    b.js("(() => { const s = %s; s.value = [...s.options].find(o => o.text == 'cred-gone').value;"
         "s.dispatchEvent(new Event('change', {bubbles: true})) })()" % form.format("Runs on"))
    assert b.js(form.format("Snippet") + ".selectedOptions[0].text") == "said"
    b.shot("w17-7-schedule.png")
    # Saved while a sync runs (one that waits for the server here): it is
    # done after the sync, not dropped.
    b.js("""(() => { const real = window.fetch; let go; const gate = new Promise(r => go = r);
        window.__held = 0; window.__go = () => { window.fetch = real; go(); };
        window.fetch = (r, ...x) => String(r.url || r).includes('/v1/sync')
            ? (window.__held++, gate.then(() => real(r, ...x))) : real(r, ...x); })()""")
    b.js("document.querySelector('aside.snippets .new-snippet').click()")
    b.dialog("New snippet", "the snippet editor")
    b.js("window.__set('Name', 'later')")
    b.js("window.__set('Commands', 'true')")
    b.save()
    closed(b, "the snippet saved")
    b.wait("window.__held > 0", "a sync that waits")
    b.click(".schedule-form button", "Save")
    b.wait("!document.querySelector('.schedule-form')", "the form closed")
    b.js("window.__go()")
    b.wait(f"document.querySelector('{scheduled} ul')?.innerText.includes('on cred-gone')", "the schedule", 30)
    b.click(scheduled.replace('"', "'") + " button", "Run now")
    b.wait(f"document.querySelector('{scheduled} ul')?.innerText.includes('last: exit 0')", "the run", 45)
    b.click(scheduled.replace('"', "'") + " button", "Runs")
    b.wait("document.querySelector('.run-output')?.textContent.includes('said-42')", "its output", 30)
    b.shot("w17-8-scheduled.png")
    print("7 a snippet of the workspace scheduled, run on the server, and its output read")

    b.sync_now()
    b.assert_clean("8")
print("w17_dead_ends passed")
