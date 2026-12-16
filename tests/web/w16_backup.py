# SPDX-License-Identifier: GPL-3.0-or-later
"""Back up and restore in the browser (0.4.2, part 2), with the app's
code: Back up… in Settings > General downloads an .opnbackup of
the account's workspaces; Restore… reads one made by the app
(checked at once: an export file is refused), lists its workspaces all
ticked, with " (restored)" on a taken name and what the page leaves out,
restores the ticked ones as new workspaces, and a host from it connects.
The browser's own backup restores too."""
import glob
import json
import os
import shutil
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import OUT, Browser  # noqa: E402

HERE = os.path.dirname(os.path.abspath(__file__))
APP_BACKUP = os.path.join(HERE, "fixtures", "app-backup.opnbackup")
APP_EXPORT = os.path.join(HERE, "fixtures", "app-workspace.opnterm")
APP_PASSPHRASE = "app backup passphrase"
PASSPHRASE = "web backup passphrase"

downloads = os.path.join(OUT, "w16-downloads")
shutil.rmtree(downloads, ignore_errors=True)
os.makedirs(downloads)


def downloaded(before, name):
    """Waits for a new, finished download; copies it to `name`."""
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


def ok_text(b):
    return b.js("window.__top()?.querySelector('p.ok')?.innerText || ''")


def open_restore(b):
    b.open_settings("General")
    b.js("document.querySelector('.settings-page .restore').click()")
    b.dialog("Restore from a backup")


def heads(b):
    return b.js("[...document.querySelectorAll('.ws-head')].map(h => h.innerText.trim().split('\\n')[0])")


with Browser(1300, 900) as b:
    b.call("Browser.setDownloadBehavior", behavior="allowAndName", downloadPath=downloads)
    b.open()
    b.sign_in()

    # Back up OpnTerm….
    b.open_settings("General")
    b.js("document.querySelector('.settings-page .back-up').click()")
    b.dialog("Back up OpnTerm")
    listed = b.js("document.querySelector('.backup-list').innerText")
    assert listed == "1 workspace with its passwords and keys: Lab", listed
    b.js("window.__set('Passphrase', 'too short'); window.__set('Repeat passphrase', 'too short')")
    b.save()
    b.wait("window.__top().querySelector('.err')?.innerText.includes('at least 12 characters')", "too short")
    b.js("window.__set('Passphrase', %s); window.__set('Repeat passphrase', %s)"
         % (json.dumps(PASSPHRASE), json.dumps(PASSPHRASE)))
    have = glob.glob(os.path.join(downloads, "*"))
    b.shot("w16-1-backup.png")
    b.save()
    mine = downloaded(have, "w16-browser.opnbackup")
    b.wait("window.__top()?.querySelector('p.ok')?.innerText.startsWith('Downloaded OpnTerm-backup-')",
           "the backup", 60)
    assert ok_text(b).endswith(".opnbackup."), ok_text(b)
    with open(mine, "rb") as f:
        assert f.read(8) == b"OPNBKUP\0"
    b.save()
    b.wait("!document.querySelector('.modal') && !!document.querySelector('.settings-page')", "back to Settings")
    print("1 Back up OpnTerm: Lab, with a passphrase checked as in the app, downloaded")

    # Restore the app's backup: an export file is refused first.
    b.js("document.querySelector('.settings-page .restore').click()")
    b.dialog("Restore from a backup")
    b.set_files("#restore-file", [APP_EXPORT])
    b.wait("window.__top().querySelector('.err')?.innerText.startsWith('This is a workspace export')",
           "an export refused")
    b.set_files("#restore-file", [APP_BACKUP])
    b.wait("!!document.querySelector('#restore-passphrase')", "the passphrase step")
    b.js("window.__set('Passphrase', 'not the passphrase')")
    b.save()
    b.wait("window.__top().querySelector('.err')?.innerText.startsWith('Wrong passphrase')",
           "the wrong passphrase", 60)
    b.js("window.__set('Passphrase', %s)" % json.dumps(APP_PASSPHRASE))
    b.save()
    b.wait("!!document.querySelector('#restore-rows')", "the backup's workspaces", 60)
    rows = b.js("[...document.querySelectorAll('#restore-rows .config-row')].map(r => r.innerText)")
    assert rows[0].startswith("Lab (restored)\n1 host, 1 credential") and rows[1].startswith("Field kit"), rows
    ticks = b.js("[...document.querySelectorAll('#restore-rows input')].map(i => i.checked)")
    assert ticks == [True, True], ticks
    notes = b.js("[...document.querySelectorAll('.restore-note')].map(n => n.innerText)")
    assert notes[0].startswith("A workspace called “Lab” is already here"), notes
    assert any(n.startswith("1 highlighting profile or skin in the backup is left out") for n in notes), notes
    assert any("settings are the app" in n for n in notes), notes
    assert notes[-1].startswith("Host keys in the backup are trusted"), notes
    b.shot("w16-2-restore.png")
    # Field kit left out.
    b.js("document.querySelectorAll('#restore-rows input')[1].click()")
    b.wait("window.__top().querySelector('button[type=submit]').innerText == 'Restore'", "Restore")
    b.save()
    b.wait("window.__top()?.querySelector('p.ok')?.innerText == '1 workspace restored.'", "the restore", 30)
    assert "Workspaces: Lab (restored)" in b.js("window.__top().innerText")
    b.save()
    b.wait("!document.querySelector('.modal') && !!document.querySelector('.settings-page')", "back to Settings")
    b.close_settings()
    names = b.workspaces()
    assert "Lab (restored)" in names, names
    assert not any(n.lower().startswith("field kit") for n in names), names
    b.show_workspace("Lab (restored)")
    b.wait("JSON.stringify([...document.querySelectorAll('.ws-head')].map(h => h.innerText.trim()"
           ".split('\\n')[0].toLowerCase()))"
           ".includes('lab (restored)')", "the restored workspace in the sidebar")
    print("2 the app's backup: an export refused, the wrong passphrase, Lab (restored) only, notes")

    # A host from it connects, with its saved credential.
    b.js("window.__row('backup-modern').querySelector('.term-btn').click()")
    b.wait("document.querySelector('.dialog')?.innerText.includes('First connection') "
           "|| window.__screen(0).includes('$')", "the host key or the prompt", 30)
    if b.js("!!document.querySelector('.dialog')"):
        b.click(".dialog button", "Trust and connect")
    b.wait("window.__screen(0).includes('$')", "the prompt", 30)
    b.shot("w16-3-connected.png")
    print("3 backup-modern, restored from the app's backup, connects")

    # The browser's own backup, back into the account.
    open_restore(b)
    b.set_files("#restore-file", [mine])
    b.wait("!!document.querySelector('#restore-passphrase')", "the passphrase step")
    b.js("window.__set('Passphrase', %s)" % json.dumps(PASSPHRASE))
    b.save()
    b.wait("!!document.querySelector('#restore-rows')", "its workspaces", 60)
    rows = b.js("[...document.querySelectorAll('#restore-rows .config-row')].map(r => r.innerText)")
    assert len(rows) == 1 and rows[0].startswith("Lab (restored 2)\n6 hosts"), rows
    b.save()
    b.wait("window.__top()?.querySelector('p.ok')?.innerText == '1 workspace restored.'", "the restore", 30)
    b.save()
    b.close_settings()
    assert "Lab (restored 2)" in b.workspaces(), b.workspaces()
    b.show_workspace("Lab (restored 2)")
    b.wait("JSON.stringify([...document.querySelectorAll('.ws-head')].map(h => h.innerText.trim()"
           ".split('\\n')[0].toLowerCase())).includes('lab (restored 2)')", "the second restore")
    b.wait("[...document.querySelectorAll('.host-row .name')].filter(x => x.innerText.trim() == 'tmux-box')"
           ".length == 1", "its hosts")
    print("4 the browser's backup restores as Lab (restored 2), with its 6 hosts")

    b.sync_now()
    b.assert_clean("5")
print("w16_backup passed")
