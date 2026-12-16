# SPDX-License-Identifier: GPL-3.0-or-later
"""Editing (phase W4): a folder with an inherited login, a host in it that
connects, a key credential loaded from a file and used, snippets, workspace
defaults, a conflict between two tabs (two devices) and Restore, deleting a
folder with its host, a folder and a credential made from inside the host
editor, and the page tab back to the Dashboard. Everything is reached as in
the apps: the sidebar's rows and their right-click menus, New host,
Credentials, the snippets panel and the Settings menu; the editors are the
apps' dialogs."""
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
            t.credentials()
        elif name == "Workspaces":
            t.menu(".ws-head", "Workspace settings\u2026")
            t.wait("document.querySelector('.settings-item.current')?.innerText == 'Workspaces'", "Settings, Workspaces")
        elif name == "Host defaults":
            t.open_settings("Host defaults")

    def rows(t):
        return t.js("[...document.querySelectorAll('.cred-item')].map(r => r.innerText.replace(/[\\n\\t]+/g, ' | '))")

    def submit(t):
        t.save()

    def heading(t, text, what):
        t.dialog(text, what)

    def view_menu(t, item):
        """Picks `item` in the Dashboard's View menu (opened if closed)."""
        if not t.js("!!document.querySelector('#dash-view-menu')"):
            t.js("document.querySelector('#dash-view').click()")
            t.wait("!!document.querySelector('#dash-view-menu')", "the View menu")
        t.click("#dash-view-menu .dash-view-item", item)

    def closed(t, what):
        t.wait("!document.querySelector('.modal')", what)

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
    a.js("window.__seg('Sign in as', 'Saved credential')")
    a.wait("!!window.__label('Saved credential')", "the credential choice")
    a.js("window.__pick('Saved credential', 'Fixture · Password')")
    submit(a)
    closed(a, "the folder saved")
    has_row(a, "Web lab", "the folder")
    print("2 folder made")

    # A host in it: the login is inherited, and the editor says from where.
    a.js("document.querySelector('.side-foot .new-host').click()")
    heading(a, "New host", "the host editor")
    a.js("window.__set('Name', 'made-in-web')")
    a.js("window.__pick('Folder', 'Lab › Web lab')")
    a.js("window.__set('Address', '127.0.0.1')")
    a.js("window.__set('Port', '2222')")
    inherited = a.wait("window.__top().querySelector('.inherit-card')?.innerText.includes('Web lab') && "
                       "window.__top().querySelector('.inherit-card').innerText", "the inherited credential")
    assert "Fixture" in inherited and "Web lab" in inherited, inherited
    assert a.js("window.__segval('Sign in as')") == "Inherit from folder"
    submit(a)
    closed(a, "the host saved")
    expand(a, "Web lab")
    has_row(a, "made-in-web", "the host in the sidebar")
    print("3 host made; login inherited:", inherited.replace("\n", " | "))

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
    a.js("document.querySelector('#cred-new').click()")
    heading(a, "New credential", "the credential editor")
    a.js("window.__set('Name', 'Ops key')")
    a.js("window.__set('Username', 'opnterm')")
    a.js("window.__seg('Signs in with', 'Key')")
    a.wait("!!document.querySelector('.credential-editor input[type=file]')", "the file input")
    a.set_files(".credential-editor input[type=file]", [KEY])
    a.wait("document.querySelector('.credential-editor .key-note')?.innerText.startsWith('Private key set')",
           "the key loaded")
    a.js("document.querySelectorAll('.credential-editor input[type=password]')[0].value = 'opnterm'")
    submit(a)
    closed(a, "the editor closed")
    a.wait("[...document.querySelectorAll('.cred-item')].some(r => r.innerText.includes('Ops key'))", "the credential")
    print("5 key credential made from a file")

    # The host uses it now; it signs in with the key.
    a.row_menu("made-in-web", "Edit\u2026")
    heading(a, "made-in-web", "the host editor")
    a.js("window.__seg('Sign in as', 'Saved credential')")
    a.wait("!!window.__label('Saved credential')", "the credential choice")
    a.js("window.__pick('Saved credential', 'Ops key')")
    submit(a)
    closed(a, "the host saved")
    a.row_menu("made-in-web", "Edit\u2026")
    heading(a, "made-in-web", "the host editor")
    a.wait("window.__label('Saved credential')?.querySelector('select').selectedOptions[0]?.text.startsWith('Ops key')",
           "the host using the key")
    a.cancel()
    closed(a, "the editor closed")
    section(a, "Credentials")
    a.wait("[...document.querySelectorAll('.cred-item')].some(r => r.innerText.includes('Ops key'))", "the list")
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

    # Snippets: made from the snippets panel's +, renamed and deleted from
    # the card's menu.
    CARDS = "[...document.querySelectorAll('aside.snippets .snippet .name')].map(n => n.innerText)"
    a.js("document.querySelector('.snippets-toggle').click()")
    a.wait("!!document.querySelector('aside.snippets .new-snippet')", "the snippets panel")
    a.js("document.querySelector('aside.snippets .new-snippet').click()")
    heading(a, "New snippet", "the snippet editor")
    a.js("window.__set('Name', 'disk')")
    a.js("window.__set('Commands', 'df -h')")
    submit(a)
    closed(a, "the snippet saved")
    a.wait(CARDS + ".includes('disk')", "the snippet in the panel")
    card = "[...document.querySelectorAll('aside.snippets .snippet')].find(c => c.querySelector('.name').innerText == %s)"
    a.js((card % json.dumps("disk")) + ".querySelector('.snippet-menu').click()")
    a.wait("!!document.querySelector('.menu')", "the snippet's menu")
    a.js("window.__item('Edit\u2026')")
    heading(a, "Edit snippet", "the snippet editor again")
    a.js("window.__set('Name', 'disk usage')")
    submit(a)
    a.wait(CARDS + ".includes('disk usage')", "renamed")
    # Folders (#109): the card goes under its folder's heading, which closes
    # and opens.
    FOLDER = "document.querySelector('aside.snippets .snippet-folder button')"
    a.js((card % json.dumps("disk usage")) + ".querySelector('.snippet-menu').click()")
    a.wait("!!document.querySelector('.menu')", "the snippet's menu for its folder")
    a.js("window.__item('Edit\u2026')")
    heading(a, "Edit snippet", "the snippet editor for its folder")
    a.js("window.__set('Folder', '  Disks ')")
    submit(a)
    a.wait("(" + FOLDER + "?.innerText || '').includes('Disks')", "the folder's heading")
    a.js(FOLDER + ".click()")
    a.wait("!" + CARDS + ".includes('disk usage')", "the folder closed")
    a.js(FOLDER + ".click()")
    a.wait(CARDS + ".includes('disk usage')", "the folder open again")
    # "Save output by default" (#17) makes saving the card's button.
    a.js((card % json.dumps("disk usage")) + ".querySelector('.snippet-menu').click()")
    a.wait("!!document.querySelector('.menu')", "the snippet's menu again")
    a.js("window.__item('Edit…')")
    heading(a, "Edit snippet", "the snippet editor for saving")
    a.js("document.getElementById('snippet-save-output').click()")
    submit(a)
    a.wait((card % json.dumps("disk usage")) + "?.querySelector('.snippet-send').innerText == 'Save output'", "the card saves output")
    a.js("window.__context(" + (card % json.dumps("disk usage")) + ")")
    a.wait("!!document.querySelector('.menu')", "the snippet's right-click menu")
    a.js("window.__item('Delete\u2026')")
    a.wait("!" + CARDS + ".some(n => n.includes('disk'))", "deleted")
    assert a.js("window.__asked[window.__asked.length - 1]").startswith("Delete snippet?")
    a.js("document.querySelector('.snippets-toggle').click()")
    print("7 snippet made, renamed, put in a folder, set to save output and deleted from the snippets panel")

    # Host defaults.
    section(a, "Host defaults")
    a.wait("!!document.querySelector('.ws-defaults')", "the defaults")
    a.js("window.__tab('Terminal')")
    a.js("window.__flip('Start in tmux')")
    a.click(".ws-defaults button", "Save")
    a.wait("!!document.querySelector('.ws-defaults .ok')", "the defaults saved")
    a.close_settings()
    section(a, "Host defaults")
    a.wait("!!document.querySelector('.ws-defaults')", "the defaults again")
    assert a.js("window.__switch('Start in tmux').checked") is True
    # Leaving the page saves a change not saved yet, instead of dropping it
    # (#80): by the page's tab, by another page of Settings, and by a search hit.
    a.js("window.__tab('Terminal')")
    a.js("window.__flip('Start in tmux')")
    a.close_settings()
    section(a, "Host defaults")
    a.wait("!!document.querySelector('.ws-defaults')", "the defaults once more")
    a.js("window.__tab('Terminal')")
    assert a.js("window.__switch('Start in tmux').checked") is False
    a.js("window.__flip('Start in tmux')")
    a.open_settings("General")
    section(a, "Host defaults")
    a.wait("!!document.querySelector('.ws-defaults')", "the defaults after another page")
    a.js("window.__tab('Terminal')")
    assert a.js("window.__switch('Start in tmux').checked") is True
    a.js("window.__flip('Start in tmux')")
    a.js("(() => { const i = document.querySelector('#settings-search'); i.value = 'plain wording';"
         " i.dispatchEvent(new Event('input', {bubbles: true})); })()")
    a.wait("!!document.querySelector('.settings-hit')", "the search hit")
    a.js("document.querySelector('.settings-hit').click()")
    a.wait("document.querySelector('.settings-heading')?.innerText == 'General'", "the hit's page")
    section(a, "Host defaults")
    a.wait("!!document.querySelector('.ws-defaults')", "the defaults after a hit")
    a.js("window.__tab('Terminal')")
    assert a.js("window.__switch('Start in tmux').checked") is False
    a.open_settings("Workspaces")
    a.wait("document.querySelector('.settings-page')?.innerText.includes('Everything is synced.')", "synced", 15)
    a.close_settings()
    print("8 workspace defaults saved and synced")

    # A second tab (another device): both rename the same host.
    b = a.browser.new_page()
    b.open()
    b.sign_in()
    for t, name in ((a, "from-a"), (b, "from-b")):
        expand(t, "Web lab")
        has_row(t, "made-in-web", "the host")
        t.row_menu("made-in-web", "Rename\u2026")
        heading(t, "Rename host", "the rename dialog")
        t.js("window.__set('Name', %s)" % json.dumps(name))
        submit(t)
        closed(t, "renamed")
        has_row(t, name, "saved as " + name)
        time.sleep(3)  # synced
    b.wait("document.querySelector('.statusbar .conflicts')?.innerText == '1 conflict'", "the conflict in the status bar")
    b.js("document.querySelector('.statusbar .conflicts').click()")
    notice = b.wait("document.querySelector('.notices li')?.innerText", "the conflict notice")
    assert b.js("document.querySelector('.settings-item.current')?.innerText") == "Workspaces"
    b.click(".notices button", "Restore")
    b.wait("!document.querySelector('.notices li')", "the notice gone")
    b.close_settings()
    time.sleep(3)
    a.sync_now()
    has_row(a, "from-a", "the restored name in the first tab", 15)
    print("9 conflict shown in the second tab; Restore reached the first:", notice.split("\n")[0])

    # Delete the folder with its host.
    a.row_menu("Web lab", "Delete\u2026")
    asked = a.wait("window.__asked.length && window.__asked[window.__asked.length - 1]", "the question")
    assert "Web lab" in asked, asked
    TREE = "[...document.querySelectorAll('.host-row, .folder-row')]"
    a.wait("!" + TREE + ".some(r => r.innerText.includes('Web lab') || r.innerText.includes('from-a'))",
           "the folder gone")
    time.sleep(3)
    b.sync_now()
    b.wait("!" + TREE + ".some(r => r.innerText.includes('Web lab'))", "the folder gone in the second tab", 15)
    print("10 folder and its host deleted, on both tabs")

    # A folder and a credential made from the host editor: it stays open,
    # with what was typed, and chooses them.
    def chosen(t, label):
        return t.js("window.__label(%s).querySelector('select').selectedOptions[0]?.text" % json.dumps(label))

    def heading_text(t):
        return t.dialog_title()

    a.js("document.querySelector('.side-foot .new-host').click()")
    heading(a, "New host", "the host editor")
    a.js("window.__set('Name', 'inline-made')")
    a.js("window.__set('Address', '127.0.0.1')")
    a.click(".modal button", "+ New folder…")
    a.wait("!!window.__label('New folder')", "the new folder field")
    a.js("window.__set('New folder', 'Inline lab')")
    a.click(".modal button", "Create folder")
    a.wait("window.__label('Folder').querySelector('select').selectedOptions[0]?.text.endsWith('Inline lab')",
           "the new folder chosen")
    a.js("window.__seg('Sign in as', 'Saved credential')")
    a.click(".modal button", "+ New credential…")
    a.wait("!!window.__label('Credential name')", "the new credential fields")
    a.js("window.__set('Credential name', 'Inline cred')")
    a.js("window.__set('Username', 'opnterm')")
    a.js("window.__label('Password').querySelector('input').value = 'opnterm'")
    a.click(".modal button", "Create credential")
    a.wait("window.__label('Saved credential').querySelector('select').selectedOptions[0]?.text.startsWith('Inline cred')",
           "the new credential chosen")
    assert heading_text(a) == "New host", heading_text(a)
    assert a.js("window.__label('Name').querySelector('input').value") == "inline-made"
    assert a.js("window.__label('Address').querySelector('input').value") == "127.0.0.1"
    a.js("window.__tab('Security')")
    a.js("window.__flip('Legacy algorithms')")
    a.js("window.__tab('Monitoring')")
    a.js("window.__asked = []")
    # On unless something says otherwise: off and on again sets it.
    a.js("if (window.__switch('Collect metrics').checked) window.__flip('Collect metrics');"
         " window.__flip('Collect metrics')")
    # Metrics need the credential kept on the server: asked, and switched.
    asked = a.wait("window.__asked[0]", "the question about metrics")
    assert asked.startswith("Collect metrics needs the credential kept on the server"), asked
    a.js("window.__tab('Routing')")
    a.wait("window.__label('Server sessions').querySelector('select').selectedOptions[0]?.text"
           " == 'Credential kept on the server'", "kept on the server")
    submit(a)
    closed(a, "the host saved")
    has_row(a, "Inline lab", "the new folder in the sidebar")
    expand(a, "Inline lab")
    has_row(a, "inline-made", "the host saved")
    # The settings the apps used to own are kept and shown again.
    a.row_menu("inline-made", "Edit\u2026")
    heading(a, "inline-made", "the host editor again")
    a.js("window.__tab('Security')")
    assert a.js("window.__switch('Legacy algorithms').checked") is True
    a.js("window.__tab('Monitoring')")
    assert a.js("window.__switch('Collect metrics').checked") is True
    a.js("window.__tab('Routing')")
    assert chosen(a, "Server sessions") == "Credential kept on the server"
    a.cancel()
    closed(a, "the editor closed")
    print("11 folder and credential made inside the host editor, typed fields kept; algorithms and metrics saved")

    # About (#103): tags, a colour and an icon, Listed under; the row shows
    # them, a tag searches, and the host sits under its parent.
    a.row_menu("inline-made", "Edit\u2026")
    heading(a, "inline-made", "the host editor for About")
    a.js("window.__tab('Look & features')")
    a.wait("!!window.__label('Tags')", "the Look & features section")
    a.js("""(() => { const i = window.__label('Tags').querySelector('input');
        i.value = 'prod, web'; i.dispatchEvent(new Event('input', {bubbles: true}));
        i.dispatchEvent(new KeyboardEvent('keydown', {key: 'Enter', bubbles: true})); })()""")
    a.wait("[...document.querySelectorAll('.chips .chip')].length == 2", "two tags")
    a.js("document.querySelector('.swatch[title=Moss]').click()")
    a.js("document.querySelector('.icon-pick[title=Database]').click()")
    a.js("window.__pick('Listed under', 'modern')")
    submit(a)
    closed(a, "the host saved with About")
    a.wait("window.__row('inline-made')?.querySelector('.host-ico') != null", "the icon on the row")
    tags = a.js("[...window.__row('inline-made').querySelectorAll('.row-tag')].map(t => t.innerText)")
    assert tags == ["#prod", "#web"], tags
    # A host card is indented with its margin (a folder row, with its padding).
    depth = a.js("[window.__row('modern').style.marginLeft, window.__row('inline-made').style.marginLeft]")
    assert depth[0] != depth[1], depth
    a.js("window.__row('inline-made').querySelector('.row-tag').click()")
    a.wait("document.querySelector('.side-search input, input[type=search]')?.value == '#prod'", "the tag search")
    names = a.js("[...document.querySelectorAll('.host-row .name')].map(n => n.innerText)")
    assert "inline-made" in names and "modern" in names and len(names) == 2, names
    a.js("""(() => { const i = document.querySelector('.side-search input, input[type=search]');
        i.value = ''; i.dispatchEvent(new Event('input', {bubbles: true})); })()""")
    print("11b About: tags, colour, icon and Listed under saved and shown; a tag searches")

    # The Dashboard: hosts the server does not check, each with a way to
    # set it up.
    a.js("document.querySelector('.page-tab').click()")
    a.wait("!!document.querySelector('.dashboard-page')", "the dashboard")
    a.wait("!!document.querySelector('.unchecked-row')", "the hosts not checked", 20)
    # Each says why (#73, #79): one set up for monitoring is not told to
    # set it up.
    why = a.js("[...document.querySelectorAll('.unchecked-row')]"
               ".find(r => r.querySelector('.name').innerText == 'inline-made')"
               "?.querySelector('.why')?.innerText")
    assert why and "Edit the host" not in why, why
    a.js("[...document.querySelectorAll('.unchecked-row button')]"
         ".find(x => x.innerText == 'Set up…').click()")
    a.wait("!!document.querySelector('.host-editor')", "the host editor from the Dashboard")
    a.cancel()
    closed(a, "the editor closed")
    print("12 the Dashboard; unchecked hosts say why and open their editor:", why)

    # Grouped by folder (#100): a header per group with its counts; the View
    # menu's Collapse all and Expand all, a click on a header, and Group by
    # None.
    a.wait("!!document.querySelector('.dash-group')", "the Dashboard's groups")
    head = a.js("document.querySelector('.dash-group').innerText")
    assert "online" in head, head
    view_menu(a, "Collapse all")
    a.wait("!document.querySelector('.unchecked-row') && "
           "[...document.querySelectorAll('.dash-group')].every(g => g.getAttribute('aria-expanded') == 'false')",
           "every group collapsed")
    assert json.loads(a.js("localStorage.getItem('opnterm.dashboard-folds')"))["collapsed"]
    a.js("document.querySelector('.dash-group').click()")
    a.wait("document.querySelector('.dash-group').getAttribute('aria-expanded') == 'true'", "a group opened")
    view_menu(a, "Expand all")
    a.wait("!!document.querySelector('.unchecked-row')", "every group open")
    view_menu(a, "None")
    a.wait("!document.querySelector('.dash-group') && !!document.querySelector('.unchecked-row')", "no groups")
    assert a.js("localStorage.getItem('opnterm.dashboard-group')") == "none"
    view_menu(a, "Folder")
    a.wait("!!document.querySelector('.dash-group')", "grouped again")
    # The View button closes the menu again (its shield covers the page).
    a.js("document.querySelector('#dash-view').click()")
    a.wait("!document.querySelector('#dash-view-menu')", "the View menu closed")
    print("12b the Dashboard grouped by folder, with counts; the View menu collapses, expands and ungroups")

    # Add workspace, Rename and Delete workspace (#96), reaching the second tab.
    WS_NAMES = "[...document.querySelectorAll('.ws-name')].map(n => n.textContent)"

    def has_ws(t, name, what, timeout=15, present=True):
        """Waits for `name` to be (or not be) among the title bar picker's workspaces
        (the drawer lists only the one shown)."""
        end = time.time() + timeout
        while (name in t.workspaces()) != present:
            assert time.time() < end, "timed out waiting for " + what
            time.sleep(0.3)
    a.js("document.querySelector('#add-workspace').click()")
    heading(a, "New workspace", "the new workspace dialog")
    a.js("window.__set('Name', 'Lab space')")
    submit(a)
    closed(a, "the workspace made")
    has_ws(a, "Lab space", "the new workspace in the picker")
    time.sleep(3)
    b.sync_now()
    has_ws(b, "Lab space", "the new workspace in the second tab")
    a.show_workspace("Lab space")
    a.js("window.__context([...document.querySelectorAll('.ws-head')]"
         ".find(h => h.textContent.includes('Lab space')))")
    a.wait("!!document.querySelector('.menu')", "the workspace menu")
    a.js("window.__item('Workspace settings…')")
    a.wait("document.querySelector('.ws-settings-name')?.textContent == 'Lab space'", "its settings")
    a.js("document.querySelector('#rename-workspace').click()")
    heading(a, "Rename workspace", "the rename dialog")
    a.js("window.__set('Name', 'Lab renamed')")
    submit(a)
    has_ws(a, "Lab renamed", "renamed")
    time.sleep(3)
    b.sync_now()
    has_ws(b, "Lab renamed", "renamed in the second tab")
    a.js("window.__asked = []")
    a.js("document.querySelector('#delete-workspace').click()")
    asked = a.wait("window.__asked[0]", "the question")
    assert asked.startswith("Delete Lab renamed?"), asked
    has_ws(a, "Lab renamed", "the workspace gone", present=False)
    a.close_settings()
    time.sleep(3)
    b.sync_now()
    has_ws(b, "Lab renamed", "the workspace gone in the second tab", present=False)
    assert a.js(WS_NAMES + ".length") >= 1
    print("12c a workspace added, renamed and deleted, on both tabs")

    a.assert_clean("13 first tab:")
    b.assert_clean("14 second tab:")
