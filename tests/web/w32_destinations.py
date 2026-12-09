# SPDX-License-Identifier: GPL-3.0-or-later
"""Backup destinations on the page (#21): Settings, Backup destinations
lists the workspace's destinations; an SFTP destination on a host is made
in its editor (Test connects) and an SMB one from a pasted smb:// URL; a
Run saves a device script's file and a host script's output to the SFTP
destination, the second identical copy not saved again (only when it
changed); the SMB destination is offered but marked for the apps; and the
destinations are still there after a reload (in the vault), where one is
deleted."""
import json
import os
import shutil
import subprocess
import sys
import time
import uuid

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import OUT, Browser  # noqa: E402

files = os.path.join(OUT, "w32-files")
shutil.rmtree(files, ignore_errors=True)
os.makedirs(files)
WRITTEN = {
    "grab.rhai": b"let out = send(\"echo rhai-$((40+2))\");\nwrite_file(host.name + \".txt\", out);\n",
    "hello.sh": b"#!/bin/sh\necho \"hello from $(id -un)\"\n",
}
for name, data in WRITTEN.items():
    with open(os.path.join(files, name), "wb") as f:
        f.write(data)

FOLDER = "w32-" + uuid.uuid4().hex[:8]
CONTAINER = "opnterm-sshd-modern"


def on_host(cmd):
    return subprocess.run(["docker", "exec", CONTAINER, "sh", "-c", cmd],
                          capture_output=True, text=True).stdout.strip()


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


def trust_while(b, until, what, timeout=60):
    """Answers host key questions until `until` holds."""
    end = time.time() + timeout
    while time.time() < end:
        if b.js(until):
            return
        if b.js("(document.querySelector('.dialog')?.innerText || '').includes('Trust and connect')"):
            b.click(".dialog button", "Trust and connect")
        time.sleep(0.2)
    raise AssertionError("timed out: %s (%s)" % (what, b.js("document.body.innerText")))


def rows(b):
    return b.js("[...document.querySelectorAll('.dest-table tbody tr')].map(r => r.innerText.trim())")


def pick(b, select, text):
    b.js("""(() => { const s = document.querySelector(%s);
        const o = [...s.options].find(o => o.innerText.startsWith(%s));
        s.value = o.value; s.dispatchEvent(new Event('change', {bubbles: true})); })()"""
         % (json.dumps(select), json.dumps(text)))


def run(b, script, host, dest):
    b.js("document.querySelector('#run-new-button')?.click()")
    b.wait("!!document.querySelector('#run-new')", "the run form")
    pick(b, "#run-script", script)
    b.wait("!!document.querySelector('#run-hosts input[data-host=%s]')" % json.dumps(host), "the hosts")
    b.js("document.querySelector('#run-hosts input[data-host=%s]').click()" % json.dumps(host))
    pick(b, "#run-dest", dest)
    b.js("document.querySelector('#run-start').click()")
    trust_while(b, "['Done', 'Failed'].includes(document.querySelector('#run-outcome')?.innerText)",
                "the %s run" % script)
    return b.js("document.querySelector('#run-log').innerText")


with Browser(1300, 900) as b:
    b.open()
    b.sign_in()
    b.open_settings("Backup destinations")
    b.wait("document.querySelector('.modal.settings')?.innerText.includes('No backup destinations')",
           "no destinations yet")
    print("1 Settings, Backup destinations is empty")

    # An SFTP destination on a host, tested and saved.
    b.click(".modal.settings button", "New destination…")
    b.dialog("New destination")
    b.js("window.__set('Name', 'Lab SFTP')")
    b.js("window.__seg('Saves to', 'SFTP on a host')")
    b.wait("!!document.querySelector('#dest-host')", "the host field")
    b.js("window.__pick('Host', 'modern')")
    b.js("window.__set('Folder', %s)" % json.dumps(FOLDER))
    b.js("window.__seg('Keeps', 'The last N')")
    b.js("window.__set('N', '2')")
    b.js("document.querySelector('#dest-only-changed').click()")
    preview = b.js("window.__top().innerText")
    assert "For example:" in preview, preview
    b.js("document.querySelector('#dest-test').click()")
    trust_while(b, "(document.querySelector('.dest-test .caption')?.innerText || '') != ''", "the test")
    note = b.js("document.querySelector('.dest-test .caption').innerText")
    assert note == "Connected.", note
    b.shot("w32-1-sftp-editor.png")
    b.save()
    b.wait("!document.querySelector('.destination-editor')", "the editor to close")
    b.wait("document.querySelectorAll('.dest-table tbody tr').length == 1", "the SFTP destination listed")
    r = rows(b)
    assert "Lab SFTP" in r[0] and ("modern:" + FOLDER) in r[0] and "Keep the last 2" in r[0], r
    print("2 an SFTP destination made and tested:", r[0].replace("\t", " | "))

    # An SMB destination from a pasted URL.
    b.click(".modal.settings button", "New destination…")
    b.dialog("New destination")
    b.js("window.__set('Name', 'NAS')")
    b.js("""(() => { const i = document.querySelector('#dest-server');
        i.value = 'smb://nas.example.com/backups/network';
        i.dispatchEvent(new Event('input', {bubbles: true}));
        i.dispatchEvent(new Event('change', {bubbles: true})); })()""")
    b.wait("document.querySelector('#dest-share')?.value == 'backups'", "the URL split")
    assert b.js("document.querySelector('#dest-server').value") == "nas.example.com"
    assert b.js("document.querySelector('#dest-smb-path').value") == "network"
    b.js("document.querySelector('#dest-test').click()")
    b.wait("(document.querySelector('.dest-test .caption')?.innerText || '').includes('SMB')", "the SMB note")
    b.save()
    b.wait("document.querySelectorAll('.dest-table tbody tr').length == 2", "both listed")
    r = rows(b)
    assert any("SMB · nas.example.com/backups/network" in x for x in r), r
    b.shot("w32-2-list.png")
    b.close_settings()
    print("3 an SMB destination from a pasted URL")

    # Runs save to the SFTP destination.
    palette(b, "Scripts", "!!document.querySelector('.scripts-page')")
    b.set_files("#script-import", [os.path.join(files, n) for n in WRITTEN])
    b.wait("(document.querySelector('#script-note')?.innerText || '').includes('Imported')", "the import")
    palette(b, "Runs", "!!document.querySelector('.runs-page')")
    b.js("document.querySelector('#run-new-button')?.click()")
    b.wait("!!document.querySelector('#run-dest')", "the run form")
    opts = b.js("[...document.querySelector('#run-dest').options].map(o => [o.innerText, o.disabled])")
    assert ["NAS (apps only)", True] in opts and ["Lab SFTP", False] in opts, opts
    log = run(b, "grab", "modern", "Lab SFTP")
    assert b.js("document.querySelector('#run-outcome').innerText") == "Done", log
    assert "modern.txt: saved" in log, log
    saved = on_host("find /home/opnterm/%s -type f" % FOLDER).splitlines()
    assert len(saved) == 1 and saved[0].startswith("/home/opnterm/%s/grab/modern/" % FOLDER) \
        and saved[0].endswith("-modern.txt"), saved
    assert "rhai-42" in on_host("cat '%s'" % saved[0]), saved
    print("4 a device script's file saved over SFTP:", saved[0])

    time.sleep(1.1)  # another {time}
    log = run(b, "grab", "modern", "Lab SFTP")
    assert "not saved again" in log, log
    assert len(on_host("find /home/opnterm/%s -type f" % FOLDER).splitlines()) == 1
    print("5 the same file again is not saved again (only when it changed)")

    log = run(b, "hello", "modern", "Lab SFTP")
    assert b.js("document.querySelector('#run-outcome').innerText") == "Done", log
    out = on_host("find /home/opnterm/%s/hello -type f -name '*-output.txt' -exec cat {} +" % FOLDER)
    assert "hello from opnterm" in out, out
    print("6 a host script's output saved as output.txt")

    # Kept in the vault: still there after a reload; delete one.
    b.open()
    b.sign_in()
    b.open_settings("Backup destinations")
    b.wait("document.querySelectorAll('.dest-table tbody tr').length == 2", "both after a reload")
    b.js("[...document.querySelectorAll('.dest-table tbody tr')].find(r => r.innerText.includes('NAS')).click()")
    b.dialog("Edit destination")
    b.click(".modal-foot button", "Delete…")
    b.wait("window.__asked && window.__asked.length > 0", "the question")
    b.wait("document.querySelectorAll('.dest-table tbody tr').length == 1", "NAS deleted")
    assert "Lab SFTP" in rows(b)[0]
    b.close_settings()
    print("7 kept after a reload; one deleted")

    on_host("rm -rf /home/opnterm/%s" % FOLDER)
    b.assert_clean(8)
