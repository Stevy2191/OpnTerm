# SPDX-License-Identifier: GPL-3.0-or-later
"""Running scripts on hosts (#19): Run on… from the Scripts page; a host
script run on three SSH hosts at once with a parameter, each host's output
shown live and each Done with exit 0; a Rhai device script that types a
command into a terminal session and writes a file, offered as a download;
Cancel stops a long script (its host ends Cancelled and the script's file
is removed from the host); and the runs are still listed after a reload
(kept in this browser, sealed)."""
import glob
import json
import os
import shutil
import subprocess
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import OUT, Browser  # noqa: E402

files = os.path.join(OUT, "w31-files")
downloads = os.path.join(OUT, "w31-downloads")
for d in (files, downloads):
    shutil.rmtree(d, ignore_errors=True)
    os.makedirs(d)

WRITTEN = {
    "hello.sh": b"#!/bin/sh\n# @param who Who to greet\necho \"hello {who} from $(id -un)\"\n",
    "wait.sh": b"#!/bin/sh\necho started\nsleep 60\necho never\n",
    "grab.rhai": b"let out = send(\"echo rhai-$((40+2))\");\nwrite_file(host.name + \".txt\", out);\n",
}
for name, data in WRITTEN.items():
    with open(os.path.join(files, name), "wb") as f:
        f.write(data)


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


def pick_script(b, name):
    b.js("[...document.querySelectorAll('.script-row')].find(r => r.querySelector('.script-name')"
         ".innerText.trim() == %s).click()" % json.dumps(name))
    b.wait("document.querySelector('#script-name')?.value == %s" % json.dumps(name), "%s picked" % name)


def check_hosts(b, names):
    for n in names:
        b.js("document.querySelector('#run-hosts input[data-host=%s]').click()" % json.dumps(n))
    b.wait("document.querySelector('#run-hosts legend').innerText.includes('(%d checked)')" % len(names),
           "%d hosts checked" % len(names))


def trust_while(b, until, what, timeout=60):
    """Answers host key questions until `until` holds."""
    end = time.time() + timeout
    while time.time() < end:
        if b.js(until):
            return
        if b.js("(document.querySelector('.dialog')?.innerText || '').includes('Trust and connect')"):
            b.click(".dialog button", "Trust and connect")
        time.sleep(0.2)
    raise AssertionError("timed out: %s (%s)" % (what, b.js("document.querySelector('.scripts-main')?.innerText")))


def targets(b):
    return b.js("[...document.querySelectorAll('#run-targets .run-target')].map(t => t.innerText.trim())")


def log_of(b, i):
    b.js("document.querySelectorAll('#run-targets .run-target')[%d].click()" % i)
    time.sleep(0.2)
    return b.js("document.querySelector('#run-log').innerText")


with Browser(1300, 900) as b:
    b.call("Browser.setDownloadBehavior", behavior="allowAndName", downloadPath=downloads)
    b.open()
    b.sign_in()
    print("1 signed in")

    palette(b, "Scripts", "!!document.querySelector('.scripts-page')")
    b.set_files("#script-import", [os.path.join(files, n) for n in WRITTEN])
    b.wait("(document.querySelector('#script-note')?.innerText || '').includes('Imported')", "the import")
    print("2 three scripts imported")

    # A host script on three hosts at once, with a parameter.
    pick_script(b, "hello")
    b.js("document.querySelector('#script-run').click()")
    b.wait("!!document.querySelector('#run-new') && document.querySelector('#run-script').selectedOptions[0]"
           "?.innerText.startsWith('hello')", "the run form with hello picked")
    assert b.js("!!document.querySelector('#run-hosts input[data-host=\"modern\"]')")
    assert not b.js("!!document.querySelector('#run-hosts input[data-host=\"telnet-direct\"]')"), \
        "a host script offered a Telnet host"
    b.js("""(() => { const i = document.querySelector('input[data-param="who"]'); i.value = 'web';
        i.dispatchEvent(new Event('input', {bubbles: true})); })()""")
    check_hosts(b, ["modern", "modern-key", "tmux-box"])
    b.shot("w31-1-new-run.png")
    b.js("document.querySelector('#run-start').click()")
    trust_while(b, "document.querySelector('#run-outcome')?.innerText == 'Done'", "the hello run done")
    t = targets(b)
    assert len(t) == 3 and all("exit 0" in x for x in t), t
    for i in range(3):
        log = log_of(b, i)
        assert "hello web from opnterm" in log, log
        assert "@@opnterm-pid" not in log, log
    b.shot("w31-2-done.png")
    print("3 a host script ran on three hosts with its parameter:", t)

    # A device script: types a command, writes a file, offered as a download.
    b.js("document.querySelector('#run-new-button').click()")
    b.wait("!!document.querySelector('#run-new')", "the run form")
    b.js("""(() => { const s = document.querySelector('#run-script');
        const o = [...s.options].find(o => o.innerText.startsWith('grab'));
        s.value = o.value; s.dispatchEvent(new Event('change', {bubbles: true})); })()""")
    b.wait("!!document.querySelector('#run-hosts input[data-host=\"telnet-direct\"]')",
           "Telnet hosts offered for a device script")
    check_hosts(b, ["modern"])
    b.js("document.querySelector('#run-start').click()")
    trust_while(b, "document.querySelector('#run-outcome')?.innerText == 'Done'", "the device run done")
    before = glob.glob(os.path.join(downloads, "*"))
    b.click("#run-targets button.run-file", "Download modern.txt")
    end = time.time() + 20
    got = None
    while time.time() < end and got is None:
        new = [p for p in glob.glob(os.path.join(downloads, "*")) if p not in before
               and not p.endswith(".crdownload")]
        if new and os.path.getsize(new[0]) > 0:
            time.sleep(0.3)
            with open(new[0], "rb") as f:
                got = f.read()
        time.sleep(0.1)
    assert got is not None, "no download"
    assert b"rhai-42" in got, got
    print("4 a device script wrote modern.txt:", got.strip()[:60])

    # Cancel: the host ends Cancelled and the script file is gone.
    b.js("document.querySelector('#run-new-button').click()")
    b.wait("!!document.querySelector('#run-new')", "the run form")
    b.js("""(() => { const s = document.querySelector('#run-script');
        const o = [...s.options].find(o => o.innerText.startsWith('wait'));
        s.value = o.value; s.dispatchEvent(new Event('change', {bubbles: true})); })()""")
    check_hosts(b, ["modern"])
    b.js("document.querySelector('#run-start').click()")
    trust_while(b, "(document.querySelector('#run-log')?.innerText || '').includes('started')",
                "the long script started")
    b.js("document.querySelector('#run-cancel').click()")
    b.wait("document.querySelector('#run-outcome')?.innerText == 'Cancelled'", "cancelled", 40)
    left = subprocess.run(["docker", "exec", "opnterm-sshd-modern", "sh", "-c",
                           "ls -a /home/opnterm | grep opnterm-run || true; ps -ef | grep 'sleep 60' | grep -v grep || true"],
                          capture_output=True, text=True).stdout.strip()
    assert left == "", left
    print("5 Cancel stopped the script and removed its file")

    titles = b.js("[...document.querySelectorAll('#run-list .script-name')].map(n => n.innerText)")
    b.open()
    b.sign_in()
    palette(b, "Runs", "!!document.querySelector('.runs-page')")
    b.wait("document.querySelectorAll('#run-list .run-row').length == 3", "the three runs after a reload")
    again = b.js("[...document.querySelectorAll('#run-list .script-name')].map(n => n.innerText)")
    assert again == titles, (again, titles)
    print("6 the runs are kept in this browser:", again)

    b.assert_clean(7)
