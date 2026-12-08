# SPDX-License-Identifier: GPL-3.0-or-later
"""The script library (#18): the Scripts page from the palette; a .sh, a
UTF-16 .ps1 with CRLF line ends and a .rhai imported at once; their
parameters listed and their text coloured; Export gives each file back
byte-for-byte; an edit is saved and exported with the file's own encoding
and line ends; Duplicate, Delete (asks first), a file that is not a
script refused; and the scripts are still there after signing in again
(they came back from the server)."""
import glob
import json
import os
import shutil
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import OUT, Browser  # noqa: E402

files = os.path.join(OUT, "w30-files")
downloads = os.path.join(OUT, "w30-downloads")
for d in (files, downloads):
    shutil.rmtree(d, ignore_errors=True)
    os.makedirs(d)

SH = (b"#!/bin/bash\n# @description Update the packages\n# @param pkg The package\n"
      b"set -e\napt-get install -y {pkg}\necho \"done ${HOME}\"\n")
PS1 = b"\xff\xfe" + ("<#\r\n@description Restart a service\r\n#>\r\n"
                     "Restart-Service -Name {service}\r\nWrite-Host \"ok\"\r\n").encode("utf-16-le")
RHAI = b"// @param host The switch\nlet out = capture(\"show run\");\n"
WRITTEN = {"update.sh": SH, "restart.ps1": PS1, "backup.rhai": RHAI, "notes.txt": b"hello\n"}
for name, data in WRITTEN.items():
    with open(os.path.join(files, name), "wb") as f:
        f.write(data)

MAIN = ".scripts-main"


def downloaded(before):
    """The bytes of the next finished download."""
    end = time.time() + 30
    while time.time() < end:
        new = [p for p in glob.glob(os.path.join(downloads, "*")) if p not in before
               and not p.endswith(".crdownload")]
        if new and os.path.getsize(new[0]) > 0:
            time.sleep(0.3)
            with open(new[0], "rb") as f:
                return f.read()
        time.sleep(0.1)
    raise AssertionError("no download")


def ctrl_k(b):
    for t in ("rawKeyDown", "keyUp"):
        b.call("Input.dispatchKeyEvent", type=t, modifiers=2, key="k", code="KeyK",
               windowsVirtualKeyCode=75)


def open_scripts(b):
    ctrl_k(b)
    b.wait("document.activeElement?.classList.contains('palette-input')", "the palette")
    b.js("""(() => { const i = document.querySelector('.palette-input');
        i.value = 'scripts'; i.dispatchEvent(new Event('input', {bubbles: true})); })()""")
    b.wait("document.querySelector('.palette-item.current .palette-title')?.innerText == 'Scripts'",
           "Scripts in the palette")
    b.js("document.querySelector('.palette-input').dispatchEvent("
         "new KeyboardEvent('keydown', {key: 'Enter', bubbles: true, cancelable: true}))")
    b.wait("!!document.querySelector('.scripts-page')", "the Scripts page")


def names(b):
    return b.js("[...document.querySelectorAll('.script-row .script-name')].map(n => n.innerText.trim())")


def pick(b, name):
    b.js("[...document.querySelectorAll('.script-row')].find(r => r.querySelector('.script-name')"
         ".innerText.trim() == %s).click()" % json.dumps(name))
    b.wait("document.querySelector('#script-name')?.value == %s" % json.dumps(name), "%s picked" % name)


def text_of(b, sel):
    return b.js("document.querySelector(%s)?.innerText || ''" % json.dumps(sel))


def export(b):
    before = glob.glob(os.path.join(downloads, "*"))
    b.js("document.querySelector('#script-export').click()")
    return downloaded(before)


def type_into(b, sel, value):
    b.js("(() => { const i = document.querySelector(%s); i.value = %s;"
         " i.dispatchEvent(new Event('input', {bubbles: true})); })()" % (json.dumps(sel), json.dumps(value)))


with Browser(1300, 860) as b:
    b.call("Browser.setDownloadBehavior", behavior="allowAndName", downloadPath=downloads)
    b.open()
    b.sign_in()
    print("1 signed in")

    open_scripts(b)
    assert "No scripts yet" in text_of(b, ".scripts-side"), text_of(b, ".scripts-side")
    print("2 the palette opens the empty Scripts page")

    b.set_files("#script-import", [os.path.join(files, n) for n in WRITTEN])
    b.wait("(document.querySelector('#script-note')?.innerText || '').includes('Imported')", "the import")
    note = text_of(b, "#script-note")
    assert "notes.txt:" in note, note
    assert names(b) == ["backup", "restart", "update"], names(b)
    print("3 three files imported, the .txt refused:", note)

    pick(b, "update")
    params = text_of(b, "#script-params")
    assert "{pkg} (The package)" in params, params
    toks = b.js("[...document.querySelectorAll('.code-colours span')].map(s => s.className + ':' + s.innerText)")
    assert "tok-param:{pkg}" in toks and "tok-variable:${HOME}" in toks, toks
    assert "rights of the user" in text_of(b, "#script-facts"), text_of(b, "#script-facts")
    b.shot("w30-1-editor.png")
    print("4 parameters listed, text coloured, the host warning shown")

    for name, file in (("update", "update.sh"), ("restart", "restart.ps1"), ("backup", "backup.rhai")):
        pick(b, name)
        got = export(b)
        assert got == WRITTEN[file], (file, got[:40])
    print("5 each exports byte-for-byte")

    pick(b, "restart")
    assert "{service}" in text_of(b, "#script-params"), text_of(b, "#script-params")
    body = b.js("document.querySelector('#script-body').value")
    assert "\r" not in body
    type_into(b, "#script-body", body + "Get-Date\n")
    b.wait("document.querySelector('#script-title').innerText.includes('•')", "the unsaved mark")
    b.js("document.querySelector('#script-save').click()")
    b.wait("(document.querySelector('#script-note')?.innerText || '').includes('Saved restart')", "saved")
    got = export(b)
    want = PS1 + "Get-Date\r\n".encode("utf-16-le")
    assert got == want, got
    print("6 an edit saves and exports as UTF-16 with CRLF")

    b.js("[...document.querySelectorAll('.script-head button')].find(x => x.innerText == 'Duplicate').click()")
    b.wait("document.querySelector('#script-name')?.value == 'restart copy'", "the copy")
    assert names(b) == ["backup", "restart", "restart copy", "update"], names(b)
    b.js("document.querySelector('#script-delete').click()")
    b.wait("window.__asked.some(a => a.startsWith('Delete restart copy?'))", "the delete question")
    b.wait("(document.querySelector('#script-note')?.innerText || '').includes('Deleted restart copy')",
           "deleted")
    assert names(b) == ["backup", "restart", "update"], names(b)
    print("7 Duplicate, then Delete asks first")

    b.assert_clean(8)
    b.sync_now()
    # Wait until the server has them: nothing left to push.
    b.wait("[...document.querySelectorAll('.statusbar .status-item')].some(x => x.innerText == 'Synced')",
           "the push", 20)

with Browser(1300, 860) as b:
    b.open()
    b.sign_in()
    open_scripts(b)
    b.wait("document.querySelectorAll('.script-row').length == 3", "the scripts from the server")
    pick(b, "restart")
    assert "Get-Date" in b.js("document.querySelector('#script-body').value")
    print("9 a new browser gets the scripts from the server")
