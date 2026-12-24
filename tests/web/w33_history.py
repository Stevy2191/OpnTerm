# SPDX-License-Identifier: GPL-3.0-or-later
"""Run history (#108) on the web page: two script runs (one fails) show in
Run history, marked as this browser's; search and "Failed only" narrow the
list and say what they search; Run again opens the run form with the
script and its host checked; a deleted run stays deleted after a reload
(gone from this browser and the server); Clear run history asks first and
empties it for good; and an admin's "Keep run history for" days are saved
(kept within 1 to 365)."""
import json
import os
import shutil
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import OUT, Browser  # noqa: E402

files = os.path.join(OUT, "w33-files")
shutil.rmtree(files, ignore_errors=True)
os.makedirs(files)
WRITTEN = {
    "hello.sh": b"#!/bin/sh\necho hello from history\n",
    "broken.sh": b"#!/bin/sh\necho broken-output\nexit 3\n",
}
for name, data in WRITTEN.items():
    with open(os.path.join(files, name), "wb") as f:
        f.write(data)

ROWS = "document.querySelectorAll('#run-list .run-row').length"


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
    raise AssertionError("timed out: %s (%s)" % (what, b.js("document.querySelector('.scripts-main')?.innerText")))


def run(b, script, host, outcome):
    b.js("document.querySelector('#run-new-button').click()")
    b.wait("!!document.querySelector('#run-new')", "the run form")
    b.js("""(() => { const s = document.querySelector('#run-script');
        const o = [...s.options].find(o => o.innerText.startsWith(%s));
        s.value = o.value; s.dispatchEvent(new Event('change', {bubbles: true})); })()""" % json.dumps(script))
    b.wait("!!document.querySelector('#run-hosts input[data-host=%s]')" % json.dumps(host), "the hosts")
    b.js("document.querySelector('#run-hosts input[data-host=%s]').click()" % json.dumps(host))
    b.js("document.querySelector('#run-start').click()")
    trust_while(b, "document.querySelector('#run-outcome')?.innerText == %s" % json.dumps(outcome),
                "%s %s" % (script, outcome))


def search(b, text):
    b.js("""(() => { const i = document.querySelector('#run-search'); i.value = %s;
        i.dispatchEvent(new Event('input', {bubbles: true})); })()""" % json.dumps(text))


def titles(b):
    return b.js("[...document.querySelectorAll('#run-list .script-name')].map(n => n.innerText)")


def history_page(b):
    b.open()
    b.sign_in()
    palette(b, "Runs", "!!document.querySelector('.runs-page')")


with Browser(1300, 900) as b:
    b.open()
    b.sign_in()
    print("1 signed in")

    palette(b, "Scripts", "!!document.querySelector('.scripts-page')")
    b.set_files("#script-import", [os.path.join(files, n) for n in WRITTEN])
    b.wait("(document.querySelector('#script-note')?.innerText || '').includes('Imported')", "the import")
    palette(b, "Runs", "!!document.querySelector('.runs-page')")
    assert b.js("document.querySelector('.runs-page h1').innerText") == "Run history"
    run(b, "hello", "modern", "Done")
    run(b, "broken", "modern", "Failed")
    b.wait(f"{ROWS} == 2", "two runs listed")
    caption = b.js("document.querySelector('#run-list .run-row .caption').innerText")
    assert "Web (this browser)" in caption and "Script" in caption, caption
    print("2 two runs in Run history:", titles(b))

    search(b, "broken-output")
    b.wait(f"{ROWS} == 1", "the search to find the failed run's output")
    assert titles(b)[0].startswith("broken"), titles(b)
    said = b.js("document.querySelector('#run-searching').innerText")
    assert said.startswith("Searching"), said
    search(b, "")
    b.wait(f"{ROWS} == 2", "both runs again")
    b.js("document.querySelector('#run-filter-failed').click()")
    b.wait(f"{ROWS} == 1", "Failed only")
    assert titles(b)[0].startswith("broken"), titles(b)
    b.js("document.querySelector('#run-filter-failed').click()")
    b.wait(f"{ROWS} == 2", "every run again")
    b.shot("w33-1-history.png")
    print("3 search and Failed only narrow the list:", said)

    b.js("[...document.querySelectorAll('#run-list .run-row')].find(r => r.innerText.startsWith('hello')).click()")
    b.wait("document.querySelector('#run-title')?.innerText.startsWith('hello')", "the hello run")
    b.js("document.querySelector('#run-again').click()")
    b.wait("!!document.querySelector('#run-new') && document.querySelector('#run-script').selectedOptions[0]"
           "?.innerText.startsWith('hello')"
           " && document.querySelector('#run-hosts input[data-host=\"modern\"]')?.checked",
           "the run form filled in")
    print("4 Run again opened the form with hello and modern checked")

    b.js("[...document.querySelectorAll('#run-list .run-row')].find(r => r.innerText.startsWith('broken')).click()")
    b.wait("document.querySelector('#run-title')?.innerText.startsWith('broken')", "the broken run")
    b.js("document.querySelector('#run-delete').click()")
    b.wait(f"{ROWS} == 1", "the run deleted")
    # Give the page a moment to send the delete.
    time.sleep(2)
    history_page(b)
    b.wait(f"{ROWS} >= 1", "the runs after a reload")
    time.sleep(2)
    assert titles(b) and all(t.startswith("hello") for t in titles(b)), titles(b)
    print("5 a deleted run stays deleted after a reload")

    # The page's questions are answered yes (cdp.py) and noted.
    b.js("document.querySelector('#runs-clear').click()")
    b.wait(f"{ROWS} == 0", "the history cleared")
    asked = b.js("window.__asked")
    assert any(q.startswith("Clear run history?") for q in asked), asked
    time.sleep(2)
    history_page(b)
    time.sleep(3)
    assert b.js(ROWS) == 0, titles(b)
    print("6 Clear run history asked first and emptied it for good")

    b.admin("Activity & limits")
    b.wait("document.querySelector('#history-days') && !document.querySelector('#history-days').disabled",
           "the run history days field")
    for typed, saved in (("30", "30"), ("999", "365")):
        b.js("""(() => { const e = document.querySelector('#history-days');
            e.value = %s; e.dispatchEvent(new Event('change', {bubbles: true})); })()""" % json.dumps(typed))
        b.wait("document.querySelector('#history-days').value == %s"
               " && !document.querySelector('#history-days').disabled" % json.dumps(saved),
               "%s days saved" % saved, 30)
    b.close_settings()
    print("7 the admin's run history days are saved, at most 365")

    b.assert_clean(8)
