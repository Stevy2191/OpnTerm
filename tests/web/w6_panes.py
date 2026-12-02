# SPDX-License-Identifier: GPL-3.0-or-later
"""Parity extras (phase W6): skins (and the choice kept after a reload),
snippets with "Show for", the device type setting, highlighting detected from
`uname -a`, three split panes, the snippets panel (this tab, picked tabs, all
tabs after a question), dragging a tab to another pane, and a new skin while
terminals are open."""
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import VISIBLE, Browser  # noqa: E402

PANES_JS = r"""
window.__rect = (el) => { const r = el.getBoundingClientRect();
  return [Math.round(r.left), Math.round(r.top), Math.round(r.width), Math.round(r.height)]; };
// The colour a word is drawn in, in visible terminal i (xterm.js draws each
// decorated character in a span of its own).
window.__colorOf = (i, word) => {
  const v = [...document.querySelectorAll('.tabview:not(.hidden)')][i];
  const row = [...v.querySelectorAll('.xterm-rows > div')]
      .find(d => d.textContent.includes(word) && !d.textContent.includes('echo '));
  if (!row) return null;
  const at = row.textContent.indexOf(word); let n = 0;
  for (const s of row.children) {
    if (n + s.textContent.length > at) return getComputedStyle(s).color;
    n += s.textContent.length;
  }
  return null;
};
"""

with Browser(1500, 950) as b:
    b.call("Page.addScriptToEvaluateOnNewDocument", source=PANES_JS)
    b.open()
    b.sign_in()
    skins = b.js("[...document.querySelectorAll('select.skin option')].map(o => o.text)")
    assert {"Match system", "Default Dark", "Default Light", "Steampunk"} <= set(skins), skins

    def skin(key):
        b.js("(() => { const s = document.querySelector('select.skin'); s.value = %s;"
             " s.dispatchEvent(new Event('change', {bubbles: true})); })()" % json.dumps(key))

    skin("default-dark")
    assert b.js("getComputedStyle(document.body).backgroundColor") == "rgb(28, 32, 38)"
    print("1 signed in; Default Dark applied")

    def submit():
        b.js("document.querySelector('.details form.editor').requestSubmit()")

    def host(name):
        b.js("[...document.querySelectorAll('.row.host')].find(r => r.querySelector('.name').innerText == %s).click()"
             % json.dumps(name))
        b.wait("!!document.querySelector('.actions button')", "the host's details")

    b.click(".seg", "Snippets")
    for name, body, show in [("greet", "echo snip-{word}-$((1+1))", None),
                             ("ios version", "show version", "Cisco IOS")]:
        b.click(".toolbar button", "New snippet")
        b.wait("document.querySelector('.details h2')?.innerText == 'New snippet'", "the snippet editor")
        b.js("window.__set('Name', %s)" % json.dumps(name))
        b.js("window.__set('Command', %s)" % json.dumps(body))
        if show:
            b.js("window.__pick('Show for', %s)" % json.dumps(show))
        submit()
        b.wait("document.querySelector('.details h2')?.innerText == 'Edit snippet'", "snippet " + name)
    print("2 two snippets, one for Cisco IOS only")

    b.click(".seg", "Hosts")
    host("modern-key")
    b.click(".actions button", "Edit")
    b.wait("!!window.__label('Device type (highlighting)')", "the device type field")
    assert b.js("window.__options('Device type (highlighting)')")[1:] == ["Auto-detect", "Cisco IOS", "Junos", "Linux"]
    b.js("window.__pick('Device type (highlighting)', 'Linux')")
    submit()
    b.wait("!document.querySelector('.details form.editor')", "the host saved")
    print("3 modern-key set to Linux")

    host("modern")
    b.click(".actions button", "Connect")
    b.wait("document.querySelector('.dialog')?.innerText.includes('First connection')", "the host key")
    b.click(".dialog button", "Trust and connect")
    b.wait("window.__screen(0).includes('$')", "the prompt", 30)
    status = lambda i: b.js(VISIBLE + "[%d]?.querySelector('.term-status')?.innerText || ''" % i)
    assert status(0) == ""
    b.type("uname -a")
    b.wait(VISIBLE + "[0]?.querySelector('.term-status')?.innerText.includes('Linux')", "Linux detected", 20)
    b.type("echo 'eth0 is UP at 10.1.2.3, error: none'")
    b.wait("window.__screen(0).includes('error: none')", "the output")
    time.sleep(0.5)
    colors = {w: b.js("window.__colorOf(0, %s)" % json.dumps(w)) for w in ["10.1.2.3", "eth0", "error", " at "]}
    plain = colors[" at "]
    assert all(colors[w] and colors[w] != plain for w in ["10.1.2.3", "eth0", "error"]), colors
    print("4 Linux detected from uname -a:", status(0), "| colours:", colors)

    b.js("document.querySelector('.strip button[aria-label=\"Split right\"]').click()")
    b.wait(VISIBLE + ".length == 2 && window.__screen(1).includes('$')", "the second pane", 60)
    b.js("[...document.querySelectorAll('.strip')][1].querySelector('button[aria-label=\"Split down\"]').click()")
    b.wait(VISIBLE + ".length == 3 && window.__screen(2).includes('$')", "the third pane", 60)
    r = b.js(VISIBLE + ".map(window.__rect)")
    assert r[0][0] < r[1][0] and r[1][0] == r[2][0] and r[1][1] < r[2][1], r
    assert not b.js("!!document.querySelector('.dialog')"), "asked about the host key again"
    print("5 three panes:", r)

    b.click("nav.tabs .tab", "Snippets")
    b.wait("!!document.querySelector('aside.snippets')", "the snippets panel")
    cards = lambda: b.js("[...document.querySelectorAll('aside.snippets .snippet .name')].map(x => x.innerText)")
    assert cards() == ["greet"], cards()
    note = lambda: b.js("document.querySelector('aside.snippets .note')?.innerText || ''")

    def send(name, word):
        b.js("[...document.querySelectorAll('aside.snippets .snippet')].find(c => c.querySelector('.name').innerText == %s)"
             ".querySelector('button').click()" % json.dumps(name))
        b.wait("!!document.querySelector('aside.snippets form.vars')", "the variables form")
        b.js("(() => { const i = document.querySelector('aside.snippets form.vars input'); i.value = %s;"
             " i.dispatchEvent(new Event('input', {bubbles: true}));"
             " document.querySelector('aside.snippets form.vars').requestSubmit(); })()" % json.dumps(word))

    in_panes = lambda text: [b.js("window.__screen(%d).includes(%s)" % (i, json.dumps(text))) for i in range(3)]
    send("greet", "one")
    b.wait("window.__screen(2).includes('snip-one-2')", "sent to this tab")
    time.sleep(0.3)
    assert in_panes("snip-one-2") == [False, False, True] and note() == "Sent to 1 tab"
    b.click("aside.snippets .seg", "All tabs")
    b.js("window.__asked = []")
    send("greet", "all")
    b.wait("[0,1,2].every(i => window.__screen(i).includes('snip-all-2'))", "sent to every tab")
    assert b.js("window.__asked.length") == 1 and note() == "Sent to 3 tabs"
    b.js("[...document.querySelectorAll('.strip')][0].querySelector('.tab-name')"
         ".dispatchEvent(new MouseEvent('click', {bubbles: true, ctrlKey: true}))")
    b.wait("[...document.querySelectorAll('aside.snippets .seg')].some(s => s.innerText == 'Picked (1)' && !s.disabled)",
           "one tab picked")
    b.click("aside.snippets .seg", "Picked (1)")
    send("greet", "pick")
    b.wait("window.__screen(0).includes('snip-pick-2')", "sent to the picked tab")
    time.sleep(0.5)
    assert in_panes("snip-pick-2") == [True, False, False]
    b.js("document.querySelector('aside.snippets label.check input').click()")
    assert cards() == ["greet", "ios version"], cards()
    print("6 snippets: this tab, all tabs (after asking), a picked tab; Show all")

    b.js("""(() => { const strips = [...document.querySelectorAll('.strip')];
        const tab = strips[2].querySelector('.tab'); const dt = new DataTransfer();
        tab.dispatchEvent(new DragEvent('dragstart', {dataTransfer: dt, bubbles: true}));
        strips[0].dispatchEvent(new DragEvent('dragover', {dataTransfer: dt, bubbles: true, cancelable: true}));
        strips[0].dispatchEvent(new DragEvent('drop', {dataTransfer: dt, bubbles: true, cancelable: true})); })()""")
    b.wait("document.querySelectorAll('.strip').length == 2", "the panes merged")
    assert b.js("document.querySelectorAll('.strip')[0].querySelectorAll('.tab').length") == 2
    print("7 a tab dragged to another pane")
    b.shot("w6-panes.png")

    term_bg = ("(() => { const v = " + VISIBLE + "[0]; return [...v.querySelectorAll('.xterm, .xterm *')]"
               ".map(e => getComputedStyle(e).backgroundColor)"
               ".find(c => c != 'rgba(0, 0, 0, 0)' && c != 'rgb(0, 0, 0)') || null; })()")
    before = b.js(term_bg)
    skin("steampunk")
    time.sleep(0.5)
    after = b.js(term_bg)
    assert before != after, (before, after)
    print("8 a new skin restyles open terminals:", before, "->", after)

    b.click("nav.tabs .tab", "Hosts")
    host("modern-key")
    b.click(".actions button", "Connect")
    b.wait("[...document.querySelectorAll('.tabview:not(.hidden)')]"
           ".some(v => v.querySelector('.term-status')?.innerText == 'Highlighting: Linux')", "Linux from the host", 30)
    print("9 the host's device type applies at once")
    b.assert_clean("10")

    b.open()
    assert b.js("document.querySelector('select.skin').value") == "steampunk"
    assert b.js("document.documentElement.style.getPropertyValue('--bg')") == "#1a110a"
    print("11 the skin is kept after a reload")
