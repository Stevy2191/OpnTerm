# SPDX-License-Identifier: GPL-3.0-or-later
"""Phones and the installable app (phase W7): the manifest with nothing
stopping installation, no sideways scrolling, the extra-keys row (a one-shot
Ctrl, a held Ctrl, arrows, symbols) with the keyboard kept on the terminal,
one terminal at a time with every tab in the strip, the snippets sheet, and
the row gone again on a wide window."""
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import VISIBLE, Browser  # noqa: E402

PHONE_JS = r"""
// Taps a key of the visible terminal's extra-keys row.
window.__key = (label) => {
  const v = [...document.querySelectorAll('.tabview:not(.hidden)')][0];
  const b = [...v.querySelectorAll('.extra-keys .key')].find(k => k.innerText === label);
  if (!b) throw new Error('no key ' + label);
  b.dispatchEvent(new PointerEvent('pointerdown', {bubbles: true, cancelable: true}));
  b.click();
};
"""
ROW = VISIBLE + "[0].querySelector('.extra-keys')"
SPLITS = "[...document.querySelectorAll('.strip .split')].filter(x => x.offsetParent).length"

with Browser(390, 844, mobile=True, scale=3) as b:
    b.call("Page.addScriptToEvaluateOnNewDocument", source=PHONE_JS)
    b.open()
    time.sleep(0.5)
    manifest = b.call("Page.getAppManifest")
    assert not manifest.get("errors"), manifest.get("errors")
    blockers = [e["errorId"] for e in b.call("Page.getInstallabilityErrors")["installabilityErrors"]]
    assert not blockers, blockers
    theme = b.js("document.querySelector('meta[name=theme-color]').content")
    print("1 the app can be installed; theme colour", theme)

    b.sign_in()
    assert b.js("document.documentElement.scrollWidth") <= 390
    print("2 signed in; nothing wider than the phone")

    def connect(name):
        if b.js("!!document.querySelector('nav.tabs')"):
            b.click("nav.tabs .tab", "Hosts")
        b.wait("!!document.querySelector('.row.host')", "the hosts")
        b.js("[...document.querySelectorAll('.row.host')].find(r => r.querySelector('.name').innerText == %s).click()"
             % json.dumps(name))
        b.wait("!!document.querySelector('.actions button')", "the host's details")
        b.click(".actions button", "Connect")

    def focus_type(text):
        b.js(VISIBLE + "[0].querySelector('textarea').focus()")
        b.call("Input.insertText", text=text)

    lit = lambda cls: b.js(ROW + "?.querySelector('.key.%s')?.innerText || ''" % cls)

    connect("modern")
    b.wait("document.querySelector('.dialog')?.innerText.includes('First connection')", "the host key")
    b.click(".dialog button", "Trust and connect")
    b.wait("window.__screen(0).includes('$')", "the prompt", 30)
    labels = b.js("[..." + ROW + ".querySelectorAll('.key')].map(k => k.innerText)")
    assert labels[:4] == ["Esc", "Ctrl", "Alt", "Tab"] and "PgDn" in labels, labels
    assert b.js(SPLITS) == 0, "split buttons shown on a phone"
    print("3 extra keys:", " ".join(labels))

    b.type("sleep 30; echo slept-through")
    time.sleep(0.5)
    b.js("window.__key('Ctrl')")
    assert lit("on") == "Ctrl"
    focus_type("c")
    b.wait("window.__screen(0).includes('^C')", "Ctrl-C", 10)
    assert lit("on") == "", "Ctrl stayed on after one key"
    assert b.js("document.activeElement?.classList.contains('xterm-helper-textarea')"), "the keyboard left the terminal"
    print("4 a one-shot Ctrl: Ctrl-C interrupted sleep, then Ctrl went off")

    b.type("echo first-$((2+3))")
    b.wait("window.__screen(0).includes('first-5')", "the first command")
    b.js("window.__key('↑')")
    time.sleep(0.4)
    b.js("window.__key('Ctrl')")
    focus_type("a")
    b.type(": ; ")
    b.wait("window.__screen(0).includes('$ : ; echo first') && window.__screen(0).split('first-5').length >= 3",
           "the recalled command", 10)
    print("5 the up arrow recalled the last command; Ctrl-a went to its start")

    b.js("window.__key('Ctrl')")
    b.js("window.__key('Ctrl')")
    assert lit("held") == "Ctrl"
    b.js("window.__key('Ctrl')")
    assert lit("on") == "" and lit("held") == ""
    print("6 Ctrl held by a second tap, off with a third")

    b.type("echo ab", enter=False)
    for k in ["|", "~", "/", "-", ":"]:
        b.js("window.__key(%s)" % json.dumps(k))
    b.type("")
    b.wait("window.__screen(0).includes('ab|~/-:')", "the symbols", 10)
    print("7 symbol keys typed")

    connect("modern-key")
    b.wait("document.querySelectorAll('.strip .tab').length == 2 && window.__screen(0).includes('$')",
           "the second session", 30)
    assert b.js("document.querySelectorAll('.strip').length") == 1
    assert b.js(VISIBLE + ".length") == 1
    assert b.js("document.documentElement.scrollWidth") <= 390
    print("8 two sessions: one strip lists both, one terminal shows")
    b.shot("w7-phone.png")

    b.click("nav.tabs .tab", "Snippets")
    b.wait("!!document.querySelector('aside.snippets')", "the snippets sheet")
    r = b.js("document.querySelector('aside.snippets').getBoundingClientRect().toJSON()")
    assert r["left"] <= 8 and r["width"] >= 370 and r["bottom"] > 800, r
    b.click("nav.tabs .tab", "Snippets")
    print("9 snippets open as a sheet across the screen")

    b.call("Emulation.setDeviceMetricsOverride", width=1200, height=844, deviceScaleFactor=1, mobile=False)
    b.wait("document.querySelectorAll('.extra-keys').length == 0", "the row gone")
    assert b.js(SPLITS) > 0
    print("10 a wide window: no extra keys, split buttons back")

    b.call("Emulation.setDeviceMetricsOverride", width=390, height=844, deviceScaleFactor=3, mobile=True)
    b.click("nav.tabs .tab", "Hosts")
    time.sleep(0.4)
    assert b.js("document.documentElement.scrollWidth") <= 390
    b.shot("w7-hosts.png")
    print("11 the host list fits the phone")
    b.assert_clean("12")
