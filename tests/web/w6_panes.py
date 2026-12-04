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
    b.js("document.querySelector('.side-foot .settings').click()")
    skins = b.wait("[...document.querySelectorAll('.menu select.skin option')].map(o => o.text)", "the skin picker")
    assert {"Match system", "Default Dark", "Default Light", "Steampunk"} <= set(skins), skins
    b.js("document.querySelector('.menu-backdrop').click()")

    def skin(key):
        # The skin picker is in the Settings button's menu.
        b.js("document.querySelector('.side-foot .settings').click()")
        b.wait("!!document.querySelector('.menu select.skin')", "the skin picker")
        b.js("(() => { const s = document.querySelector('.menu select.skin'); s.value = %s;"
             " s.dispatchEvent(new Event('change', {bubbles: true})); })()" % json.dumps(key))
        b.js("document.querySelector('.menu-backdrop').click()")

    skin("default-dark")
    assert b.js("getComputedStyle(document.body).backgroundColor") == "rgb(28, 32, 38)"
    print("1 signed in; Default Dark applied")


    def connect(name):
        b.js("window.__row(%s).querySelector('.term-btn').click()" % json.dumps(name))

    # The focused pane's tabs, in the title bar.
    TABS = "[...document.querySelectorAll('.tabstrip .tab:not(.page-tab)')]"

    def focus_pane(i):
        b.js(VISIBLE + "[%d].dispatchEvent(new MouseEvent('mousedown', {bubbles: true}))" % i)
        time.sleep(0.2)

    device = lambda: b.js("document.querySelector('.statusbar .status-item.accent')?.innerText || ''")

    # Snippets are made from the snippets panel's +, in the snippet dialog.
    b.js("document.querySelector('.snippets-toggle').click()")
    b.wait("!!document.querySelector('aside.snippets .new-snippet')", "the snippets panel")
    for name, body, show in [("greet", "echo snip-{word}-$((1+1))", None),
                             ("ios version", "show version", "Cisco IOS")]:
        b.js("document.querySelector('aside.snippets .new-snippet').click()")
        b.dialog("New snippet", "the snippet editor")
        b.js("window.__set('Name', %s)" % json.dumps(name))
        b.js("window.__set('Commands', %s)" % json.dumps(body))
        if show:
            b.js("window.__pick('Show for', %s)" % json.dumps(show))
        b.save()
        b.wait("!document.querySelector('.modal')", "snippet " + name)
    # With the page shown, the panel lists every snippet of the workspace.
    b.wait("[...document.querySelectorAll('aside.snippets .snippet .name')].length == 2", "both snippets")
    b.js("document.querySelector('.snippets-toggle').click()")
    print("2 two snippets, one for Cisco IOS only")

    b.row_menu("modern-key", "Edit\u2026")
    b.wait("!!window.__label('Device type (highlighting)')", "the device type field")
    assert b.js("window.__options('Device type (highlighting)')")[1:] == ["Auto-detect", "Cisco IOS", "Junos", "Linux"]
    b.js("window.__pick('Device type (highlighting)', 'Linux')")
    b.save()
    b.wait("!document.querySelector('.modal')", "the host saved")
    print("3 modern-key set to Linux")

    connect("modern")
    b.wait("document.querySelector('.dialog')?.innerText.includes('First connection')", "the host key")
    b.click(".dialog button", "Trust and connect")
    b.wait("window.__screen(0).includes('$')", "the prompt", 30)
    assert device() == "", device()
    b.type("uname -a")
    b.wait("document.querySelector('.statusbar .status-item.accent')?.innerText.includes('Linux')",
           "Linux detected, in the status bar", 20)
    b.type("echo 'eth0 is UP at 10.1.2.3, error: none'")
    b.wait("window.__screen(0).includes('error: none')", "the output")
    time.sleep(0.5)
    colors = {w: b.js("window.__colorOf(0, %s)" % json.dumps(w)) for w in ["10.1.2.3", "eth0", "error", " at "]}
    plain = colors[" at "]
    assert all(colors[w] and colors[w] != plain for w in ["10.1.2.3", "eth0", "error"]), colors
    print("4 Linux detected from uname -a:", device(), "| colours:", colors)

    # Splits are in the tab's right-click menu, as in the app.
    b.menu(".tabstrip .tab:not(.page-tab)", "Split right")
    b.wait(VISIBLE + ".length == 2 && window.__screen(1).includes('$')", "the second pane", 60)
    b.wait(TABS + ".length == 1 && " + VISIBLE + "[1].classList.contains('focused')", "the new pane focused")
    b.menu(".tabstrip .tab:not(.page-tab)", "Split down")
    b.wait(VISIBLE + ".length == 3 && window.__screen(2).includes('$')", "the third pane", 60)
    r = b.js(VISIBLE + ".map(window.__rect)")
    assert r[0][0] < r[1][0] and r[1][0] == r[2][0] and r[1][1] < r[2][1], r
    assert not b.js("!!document.querySelector('.dialog')"), "asked about the host key again"
    print("5 three panes:", r)

    b.js("document.querySelector('.snippets-toggle').click()")
    b.wait("!!document.querySelector('aside.snippets')", "the snippets panel")
    cards = lambda: b.js("[...document.querySelectorAll('aside.snippets .snippet .name')].map(x => x.innerText)")
    assert cards() == ["greet"], cards()
    note = lambda: b.js("document.querySelector('aside.snippets .note')?.innerText || ''")

    def send(name, word):
        b.js("[...document.querySelectorAll('aside.snippets .snippet')].find(c => c.querySelector('.name').innerText == %s)"
             ".querySelector('button.secondary').click()" % json.dumps(name))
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
    focus_pane(0)
    b.js("document.querySelector('.tabstrip .tab:not(.page-tab) .tab-name')"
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

    # Drag the third pane's tab from the title bar onto the first pane.
    focus_pane(2)
    b.js("""(() => { window.__dt = new DataTransfer();
        document.querySelector('.tabstrip .tab:not(.page-tab)')
            .dispatchEvent(new DragEvent('dragstart', {dataTransfer: window.__dt, bubbles: true})); })()""")
    b.wait("document.querySelectorAll('.pane-drop').length == 3", "a drop zone on each pane")
    b.js("""(() => { const z = [...document.querySelectorAll('.pane-drop')]
            .sort((a, c) => a.getBoundingClientRect().left - c.getBoundingClientRect().left
                || a.getBoundingClientRect().top - c.getBoundingClientRect().top)[0];
        z.dispatchEvent(new DragEvent('dragover', {dataTransfer: window.__dt, bubbles: true, cancelable: true}));
        z.dispatchEvent(new DragEvent('drop', {dataTransfer: window.__dt, bubbles: true, cancelable: true})); })()""")
    b.wait(VISIBLE + ".length == 2 && !document.querySelector('.pane-drop')", "the panes merged")
    counts = []
    for i in range(2):
        focus_pane(i)
        counts.append(b.js(TABS + ".length"))
    assert sorted(counts) == [1, 2], counts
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

    connect("modern-key")
    b.wait("document.querySelector('.statusbar .status-item.accent')?.innerText == 'Linux'"
           " && document.querySelector('.tabstrip .tab.current')?.innerText.includes('modern-key')",
           "Linux from the host", 30)
    print("9 the host's device type applies at once")
    b.assert_clean("10")

    b.open()
    assert b.js("document.documentElement.style.getPropertyValue('--bg')") == "#1a110a"
    b.sign_in()
    b.js("document.querySelector('.side-foot .settings').click()")
    assert b.wait("document.querySelector('.menu select.skin')?.value", "the skin picker") == "steampunk"
    print("11 the skin is kept after a reload")
