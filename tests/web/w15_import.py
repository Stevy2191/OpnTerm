# SPDX-License-Identifier: GPL-3.0-or-later
"""Getting hosts in from the browser (0.4.2, part 1), with the app's code:
Import SSH config… (a file picked on the page, read in the tab: its hosts,
which are saved already, Include lines listed and not followed, key files
noted), Import… of a file made by the app's export (with its passphrase),
Duplicate… on a host, and Export workspace… downloaded with and without
passwords and keys, then imported again: into the same workspace (the
app's "hosts that already exist" choice) and into a new one."""
import glob
import json
import os
import shutil
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import OUT, Browser  # noqa: E402

HERE = os.path.dirname(os.path.abspath(__file__))
APP_EXPORT = os.path.join(HERE, "fixtures", "app-workspace.opnterm")
APP_PASSPHRASE = "app export passphrase"
PASSPHRASE = "web export passphrase"

CONFIG = """# A config as people keep it.
Include ~/.ssh/conf.d/*

Host cfg-web
    HostName 10.30.0.5
    User deploy
    Port 2200

Host cfg-db
    HostName 10.30.0.6
    ProxyJump cfg-web

Host modern
    HostName 127.0.0.1
    Port 2222
    User opnterm

Host *
    IdentityFile ~/.ssh/id_work
"""

# As Termix exports hosts with their credentials.
TERMIX = {"hosts": [
    {"exportId": 1, "connectionType": "ssh", "name": "tx-bastion", "ip": "10.50.0.1", "port": 22,
     "username": "ops", "password": "termix pw", "folder": "Tx lab / Edge", "authType": "password"},
    {"exportId": 2, "connectionType": "ssh", "name": "tx-web", "ip": "10.50.0.2", "port": 2200,
     "username": "ops", "password": "termix pw", "folder": "Tx lab / Edge", "authType": "password",
     "jumpHosts": [{"hostId": 1}]},
    {"exportId": 3, "connectionType": "rdp", "name": "tx-desk", "ip": "10.50.0.3", "port": 3389},
]}

downloads = os.path.join(OUT, "w15-downloads")
shutil.rmtree(downloads, ignore_errors=True)
os.makedirs(downloads)
config_path = os.path.join(OUT, "w15-ssh-config")
with open(config_path, "w") as f:
    f.write(CONFIG)
termix_path = os.path.join(OUT, "w15-termix.json")
with open(termix_path, "w") as f:
    json.dump(TERMIX, f)


def top_text(b):
    return b.js("window.__top()?.innerText || ''")


def rows(b):
    return b.js("[...document.querySelectorAll('.host-row .name')].map(x => x.innerText.trim())")


def downloaded(before, name):
    """Waits for a new, finished file in the downloads folder; copies it
    to `name` (the browser names it by a random id)."""
    end = time.time() + 30
    while time.time() < end:
        new = [p for p in glob.glob(os.path.join(downloads, "*")) if p not in before
               and not p.endswith(".crdownload")]
        if new and os.path.getsize(new[0]) > 0:
            time.sleep(0.3)
            path = os.path.join(OUT, name)
            shutil.copyfile(new[0], path)
            return path
        time.sleep(0.1)
    raise AssertionError("no download")


def press(b, sel):
    """Clicks `sel` with the mouse, as a person would."""
    r = b.js("document.querySelector(%s).getBoundingClientRect().toJSON()" % json.dumps(sel))
    x, y = r["x"] + r["width"] / 2, r["y"] + r["height"] / 2
    for t in ("mousePressed", "mouseReleased"):
        b.call("Input.dispatchMouseEvent", type=t, x=x, y=y, button="left", clickCount=1)


def import_file(b, path, menu=".ws-head"):
    b.menu(menu, "Import…")
    b.dialog("Import into “Lab”")
    b.set_files("#import-file", [path])


with Browser(1300, 900) as b:
    # Each download under its own name (a second Lab.opnterm would not be
    # told apart from the first).
    b.call("Browser.setDownloadBehavior", behavior="allowAndName", downloadPath=downloads)
    b.open()
    b.sign_in()
    before_hosts = len(rows(b))

    # Import SSH config…, from the workspace's menu.
    b.menu(".ws-head", "Import SSH config…")
    b.dialog("Import SSH config into “Lab”")
    b.set_files("#ssh-config-file", [config_path])
    b.wait("document.querySelectorAll('#ssh-config-rows .config-row').length == 3", "the config's hosts")
    found = b.js("document.querySelector('.config-found').innerText")
    assert found == "Found 3 hosts (1 already saved).", found
    notes = b.js("[...document.querySelectorAll('.config-note')].map(n => n.innerText)")
    assert any("(id_work)" in n for n in notes), notes
    assert any(n.startswith("Include ~/.ssh/conf.d/* was not read") for n in notes), notes
    ticks = b.js("[...document.querySelectorAll('#ssh-config-rows input')].map(i => i.checked)")
    assert ticks == [True, True, False], ticks
    text = b.js("document.querySelector('#ssh-config-rows').innerText")
    assert "deploy@10.30.0.5:2200" in text and "saved as " in text and "Connects through cfg-web" in text, text
    # cfg-db and modern have no User line: the page asks for one.
    b.js("window.__set('User name for hosts with no User line', 'admin');"
         " document.querySelector('#ssh-config-user').dispatchEvent(new Event('change', {bubbles: true}))")
    b.wait("document.querySelector('#ssh-config-rows').innerText.includes('admin@10.30.0.6')", "the user name")
    label = b.js("window.__top().querySelector('button[type=submit]').innerText")
    assert label == "Add 2 hosts", label
    b.shot("w15-1-ssh-config.png")
    b.save()
    b.wait("window.__top()?.querySelector('p.ok')?.innerText == 'Added 2 hosts to “Lab”.'",
           "the hosts added")
    b.save()
    b.wait("!window.__top()", "the dialog to close")
    b.wait("!!window.__row('cfg-web') && !!window.__row('cfg-db')", "the imported hosts")
    assert len(rows(b)) == before_hosts + 2
    # cfg-db connects through cfg-web, and both ask for the password.
    b.row_menu("cfg-db", "Edit…")
    b.dialog("cfg-db")
    through = b.js("window.__hrow('Jump host').querySelector('select').selectedOptions[0].text")
    assert through.startswith("cfg-web"), through
    b.cancel()
    print("1 Import SSH config: 3 found, 1 saved already, Include and keys noted, 2 added, the jump kept")

    # Import… of the app's export, sealed with a passphrase.
    import_file(b, APP_EXPORT)
    b.wait("!!document.querySelector('#import-passphrase')", "the passphrase step")
    b.js("window.__set('Passphrase', 'wrong passphrase here')")
    b.save()
    b.wait("window.__top().querySelector('.err')?.innerText.startsWith('Wrong passphrase')", "the wrong passphrase")
    b.js("window.__set('Passphrase', %s)" % json.dumps(APP_PASSPHRASE))
    b.save()
    b.wait("!!window.__top().querySelector('.import-counts')", "the preview", 60)
    counts = b.js("window.__top().querySelector('.import-counts').innerText")
    assert counts.startswith("2 hosts, 1 folder"), counts
    assert b.js("window.__segval('Import into')") == "“Lab”"
    b.shot("w15-2-import-preview.png")
    b.save()
    b.wait("window.__top()?.querySelector('p.ok')?.innerText.startsWith('Imported 2 hosts, 1 folder')",
           "the import")
    b.save()
    b.wait("!window.__top()", "the dialog to close")
    b.wait("!!document.querySelector('.folder-row') && "
           "[...document.querySelectorAll('.folder-name')].some(f => f.innerText.trim() == 'App lab')",
           "the imported folder")
    # Its hosts, inside the folder (opened), with the password from the file.
    b.js("(() => { const f = window.__row('App lab');"
         " if (f.getAttribute('aria-expanded') != 'true') f.querySelector('.chev').click(); })()")
    b.wait("[...document.querySelectorAll('.host-row .name')].some(x => x.innerText.trim() == 'app-db')",
           "app-db in its folder")
    b.js("window.__context(window.__row('app-db'))")
    items = b.wait("[...document.querySelectorAll('.menu .menu-item')].map(x => x.innerText)", "the menu")
    assert "Copy password" in items and "Duplicate…" in items, items
    b.js("document.querySelector('.menu-backdrop').click()")
    print("2 the app's export imported with its passphrase: App lab, app-web, app-db with its password")

    # Duplicate…: the editor with "<name> copy", saved as a new host.
    b.row_menu("cfg-web", "Duplicate…")
    b.wait("window.__label('Name')?.querySelector('input')?.value == 'cfg-web copy'", "the copy's editor")
    assert b.js("window.__label('Address').querySelector('input').value") == "10.30.0.5"
    b.save()
    b.wait("!window.__top()", "the copy saved")
    b.wait("!!window.__row('cfg-web copy')", "the copy in the list")
    assert b.js("!!window.__row('cfg-web')")
    print("3 Duplicate: cfg-web copy, with cfg-web's address")

    # Export workspace…, without passwords and keys.
    have = glob.glob(os.path.join(downloads, "*"))
    b.menu(".ws-head", "Export workspace…")
    b.dialog("Export workspace “Lab”")
    b.save()
    plain = downloaded(have, "w15-plain.opnterm")
    b.wait("window.__top()?.querySelector('p.ok')?.innerText == 'Downloaded Lab.opnterm.'", "the download")
    b.save()
    b.wait("!window.__top()", "the dialog to close")
    with open(plain, "rb") as f:
        assert f.read(8) == b"OPNTERM\0"

    # With them: a passphrase, checked as in the app.
    have = glob.glob(os.path.join(downloads, "*"))
    b.menu(".ws-head", "Export workspace…")
    b.dialog("Export workspace “Lab”")
    b.js("document.querySelector('#include-secrets').click()")
    b.wait("!!document.querySelector('#export-passphrase')", "the passphrase fields")
    b.js("window.__set('Passphrase', 'too short'); window.__set('Repeat passphrase', 'too short')")
    b.save()
    b.wait("window.__top().querySelector('.err')?.innerText.includes('at least 12 characters')", "too short")
    b.js("window.__set('Passphrase', %s); window.__set('Repeat passphrase', %s)"
         % (json.dumps(PASSPHRASE), json.dumps(PASSPHRASE)))
    b.shot("w15-3-export.png")
    press(b, ".modal.export button[type=submit]")
    b.wait("!!window.__top()?.querySelector('p.ok, .err')", "the export", 60)
    assert b.js("!!window.__top().querySelector('p.ok')"), top_text(b)
    sealed = downloaded(have, "w15-sealed.opnterm")
    b.save()
    b.wait("!window.__top()", "the dialog to close")
    print("4 Export workspace: downloaded plain and sealed", os.path.basename(plain), os.path.basename(sealed))

    # The plain file back into Lab: every host is there already.
    hosts_now = 11
    import_file(b, plain)
    b.wait("!!window.__top().querySelector('.import-counts')", "the preview (no passphrase)")
    text = top_text(b)
    assert "%d hosts have the same name and address" % hosts_now in text, text
    assert "exported without its password or key" in text, text
    assert b.js("window.__segval('Hosts that already exist')") == "Keep both"
    b.js("window.__seg('Import into', 'A new workspace')")
    b.wait("!window.__top().innerText.includes('Hosts that already exist')", "no conflicts in a new workspace")
    b.cancel()
    b.wait("!window.__top()", "the dialog to close")
    print("5 the plain file into Lab: %d hosts already there, the app's choices; none in a new one" % hosts_now)

    # The sealed file into a new workspace.
    import_file(b, sealed)
    b.wait("!!document.querySelector('#import-passphrase')", "the passphrase step")
    b.js("window.__set('Passphrase', %s)" % json.dumps(PASSPHRASE))
    b.save()
    b.wait("!!window.__top().querySelector('.import-counts')", "the preview", 60)
    b.js("window.__seg('Import into', 'A new workspace')")
    b.wait("!!document.querySelector('#import-workspace-name')", "the workspace name")
    assert b.js("document.querySelector('#import-workspace-name').value") == os.path.basename(sealed)[:-len(".opnterm")]
    b.js("window.__set('Workspace name', 'Lab again')")
    b.save()
    b.wait("window.__top()?.querySelector('p.ok')?.innerText.startsWith('Imported %d hosts')" % hosts_now,
           "the import into a new workspace", 30)
    b.save()
    b.wait("!window.__top()", "the dialog to close")
    b.wait("[...document.querySelectorAll('.ws-head')].some(h => h.innerText.trim().toLowerCase()"
           ".startsWith('lab again'))", "the new workspace in the sidebar")
    # Its hosts, and Lab's: the drawer lists one workspace at a time.
    b.show_workspace("Lab again")
    b.wait("[...document.querySelectorAll('.host-row .name')].filter(x => x.innerText.trim() == 'cfg-web copy')"
           ".length == 1", "its hosts")
    b.shot("w15-4-new-workspace.png")
    b.show_workspace("Lab")
    b.wait("[...document.querySelectorAll('.host-row .name')].filter(x => x.innerText.trim() == 'cfg-web copy')"
           ".length == 1", "Lab's hosts")
    print("6 the sealed file into a new workspace, Lab again, with every host")

    # #89: a new host that is a machine already in the other workspace.
    b.js("document.querySelector('.side-foot .new-host').click()")
    b.dialog("New host")
    b.js("window.__set('Name', 'web-again')")
    b.js("window.__set('Address', '10.30.0.5')")
    b.js("window.__set('Port', '2200')")
    b.js("window.__seg('Sign in as', 'Just this host')")
    b.js("window.__seg('Signs in with', 'Ask each time')")
    b.js("window.__set('Username', 'deploy')")
    b.save()
    b.wait("!!window.__top()?.querySelector('.dup-note')", "the note that the host is in another workspace")
    note = b.js("window.__top().querySelector('.dup-note p').innerText")
    assert note.startswith("This host is already in ") and "cfg-web" in note, note
    b.shot("w15-5-already-there.png")
    b.click(".dup-note button", "Add anyway")
    b.wait("!window.__top()", "the host saved anyway")
    b.wait("!!window.__row('web-again')", "the new host")
    print("6b a new host already in another workspace:", note)

    # The SSH config again into the new workspace: its hosts are in Lab.
    b.menu(".ws-head", "Import SSH config…")
    b.dialog("Import SSH config into “Lab”")
    b.set_files("#ssh-config-file", [config_path])
    b.wait("document.querySelectorAll('#ssh-config-rows .config-row').length == 3", "the config's hosts")
    b.wait("[...document.querySelectorAll('#ssh-config-rows .pill.warn')].some(p => p.innerText == 'also in Lab again')",
           "the hosts marked as in Lab again")
    b.shot("w15-6-also-in.png")
    b.cancel()
    b.wait("!window.__top()", "the dialog to close")
    print("6c the SSH config marks hosts that are in another workspace")

    # Another app's file: Termix's export with its passwords.
    import_file(b, termix_path)
    b.wait("!!window.__top().querySelector('.import-counts')", "the preview of Termix's file")
    text = top_text(b)
    assert "2 hosts, 2 folders, 1 credential" in text, text
    assert "From Termix." in text and "RDP (1)" in text and "delete the file" in text, text
    assert "termix pw" not in text, text
    b.shot("w15-7-termix.png")
    b.save()
    b.wait("window.__top()?.querySelector('p.ok')?.innerText.startsWith('Imported 2 hosts, 2 folders')",
           "the import from Termix")
    b.save()
    b.wait("!window.__top()", "the dialog to close")
    b.wait("[...document.querySelectorAll('.folder-name')].some(f => f.innerText.trim() == 'Tx lab')",
           "Termix's folder")
    print("6d Termix's export: 2 hosts in nested folders with one login, the RDP one left out")

    b.sync_now()
    b.assert_clean("7", expected=("401",))
print("w15_import passed")
