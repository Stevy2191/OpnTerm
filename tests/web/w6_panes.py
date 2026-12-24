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
    b.open_settings("Appearance")
    skins = b.js("[...document.querySelectorAll('.skin-choice')].map(o => o.innerText.trim())")
    assert {"Match system", "Default Dark", "Default Light", "Cursed"} <= set(skins), skins
    b.close_settings()
    skin = b.skin

    skin("default-dark")
    assert b.js("getComputedStyle(document.body).backgroundColor") == "rgb(28, 32, 38)"
    print("1 signed in; Default Dark applied")


    def connect(name):
        b.js("window.__row(%s).querySelector('.term-btn').click()" % json.dumps(name))

    # With a split every pane has its own tabs in its header, and the tab
    # row names the split (#135).
    TABS = "[...document.querySelectorAll('.pane-card.focused .pane-tabs .tab')]"
    ROW = "[...document.querySelectorAll('.tabstrip .tab:not(.page-tab)')].map(t => t.innerText.trim())"

    def focus_pane(i):
        b.js(VISIBLE + "[%d].dispatchEvent(new MouseEvent('mousedown', {bubbles: true}))" % i)
        time.sleep(0.2)

    device = lambda: b.js("document.querySelector('.statusbar .status-item.accent')?.innerText || ''")

    # Snippets are made from the snippets panel's +, in the snippet dialog.
    b.js("document.querySelector('.snippets-toggle').click()")
    b.wait("!!document.querySelector('aside.snippets .new-snippet')", "the snippets panel")
    for name, body, show in [("greet", "echo snip-{word}-$((1+1))", None),
                             ("ios version", "show version", "Cisco IOS"),
                             ("key only", "echo key-only", "host:modern-key")]:
        b.js("document.querySelector('aside.snippets .new-snippet').click()")
        b.dialog("New snippet", "the snippet editor")
        b.js("window.__set('Name', %s)" % json.dumps(name))
        b.js("window.__set('Commands', %s)" % json.dumps(body))
        if show and show.startswith("host:"):
            # For hosts (#103): only in that host's terminals.
            b.js("window.__pick('For hosts', %s)" % json.dumps(show[5:]))
            b.wait("[...document.querySelectorAll('.modal .chip')].some(c => c.innerText.startsWith(%s))"
                   % json.dumps(show[5:]), "the host chip")
        elif show:
            b.js("window.__pick('Show for', %s)" % json.dumps(show))
        b.save()
        b.wait("!document.querySelector('.modal')", "snippet " + name)
    # With the page shown, the panel lists every snippet of the workspace.
    b.wait("[...document.querySelectorAll('aside.snippets .snippet .name')].length == 3", "all three snippets")
    b.js("document.querySelector('.snippets-toggle').click()")
    print("2 three snippets, one for Cisco IOS only, one for modern-key only")

    b.row_menu("modern-key", "Edit\u2026")
    b.js("window.__tab('Terminal')")
    b.wait("!!window.__label('Device type')?.offsetParent", "the device type field")
    assert b.js("window.__options('Device type')") == ["Auto-detect", "Cisco IOS", "Junos", "Linux", "macOS", "UniFi EdgeSwitch", "Windows", "Use the app default"]
    b.js("window.__pick('Device type', 'Linux')")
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
    assert b.js(ROW) == ["modern \u00b7 2 panes"], b.js(ROW)
    b.menu(".pane-card.focused .pane-tabs .tab", "Split down")
    b.wait(VISIBLE + ".length == 3 && window.__screen(2).includes('$')", "the third pane", 60)
    r = b.js(VISIBLE + ".map(window.__rect)")
    assert r[0][0] < r[1][0] and r[1][0] == r[2][0] and r[1][1] < r[2][1], r
    assert not b.js("!!document.querySelector('.dialog')"), "asked about the host key again"
    print("5 three panes:", r)

    # The keyboard goes back to the focused pane's terminal after a click
    # with the mouse on a toolbar button, a pane header or the gap between
    # panes (#132). Real key presses: b.type() would focus a terminal.
    KEYS_IN = VISIBLE + ".findIndex(v => v.contains(document.activeElement))"

    def mouse(x, y):
        for t in ("mousePressed", "mouseReleased"):
            b.call("Input.dispatchMouseEvent", type=t, x=x, y=y, button="left", clickCount=1)

    def mouse_on(sel):
        x, y, w, h = b.js("window.__rect(document.querySelector(%s))" % json.dumps(sel))
        mouse(x + w / 2, y + h / 2)

    def keys_reach(pane, after):
        b.wait(KEYS_IN + " == %d" % pane, "the keyboard in pane %d after %s" % (pane, after), 5)
        word = "kbd" + "abcdefgh"[keys_reach.n]
        keys_reach.n += 1
        for c in word:
            b.key(c, c, ord(c.upper()))
        b.wait("window.__screen(%d).includes(%s)" % (pane, json.dumps(word)), "typing after " + after)
        b.key("Enter", "\r", 13)

    keys_reach.n = 0
    keys_reach(2, "the split")
    mouse_on(".shared-toggle")
    b.wait("!!document.querySelector('.shared-strip')", "the shared keyboard on")
    keys_reach(2, "Shared keyboard on")
    mouse_on(".shared-toggle")
    b.wait("!document.querySelector('.shared-strip')", "the shared keyboard off")
    keys_reach(2, "Shared keyboard off")
    mouse_on(".pane-card.focused .pane-tabs .tab-title")
    keys_reach(2, "a click on its own header")
    first = b.js("window.__rect(document.querySelector('.pane-card'))")
    mouse(first[0] + first[2] + 3, first[1] + first[3] / 2)
    keys_reach(2, "a click between panes")
    mouse_on(".snippets-toggle")
    b.wait("!!document.querySelector('aside.snippets')", "the snippets panel")
    keys_reach(2, "opening Snippets")
    b.js("document.querySelector('aside.snippets .snippet button.secondary').click()")
    b.wait("!!document.querySelector('aside.snippets form.vars input')", "the variables form")
    mouse_on("aside.snippets form.vars input")
    time.sleep(0.3)
    assert b.js("document.activeElement.tagName") == "INPUT", "a text field lost the keyboard"
    mouse_on(".snippets-toggle")
    b.wait("!document.querySelector('aside.snippets')", "the snippets panel closed")
    keys_reach(2, "closing Snippets from its field")
    print("5b the keyboard stays with the focused pane")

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
    b.click("aside.snippets .segment", "All")
    b.js("window.__asked = []")
    send("greet", "all")
    b.wait("[0,1,2].every(i => window.__screen(i).includes('snip-all-2'))", "sent to every tab")
    assert b.js("window.__asked.length") == 1 and note() == "Sent to 3 tabs"
    # The Shared keyboard button in the tab row (two or more terminal panes)
    # puts every pane in one group; Send to > Shared (n) sends to it.
    focus_pane(0)
    b.wait("!!document.querySelector('.shared-toggle')", "the Shared keyboard button")
    b.js("document.querySelector('.shared-toggle').click()")
    b.wait("[...document.querySelectorAll('aside.snippets .segment')].some(s => s.innerText == 'Shared (3)' && !s.disabled)",
           "the shared keyboard's three panes")
    assert b.js("!!document.querySelector('.shared-strip')"), "no strip over the panes"
    b.click("aside.snippets .segment", "Shared (3)")
    send("greet", "pick")
    b.wait("[0,1,2].every(i => window.__screen(i).includes('snip-pick-2'))", "sent to the shared panes")
    time.sleep(0.5)
    assert in_panes("snip-pick-2") == [True, True, True]
    b.js("document.querySelector('.shared-toggle').click()")
    b.wait("[...document.querySelectorAll('aside.snippets .segment')].some(s => s.innerText == 'Shared (0)' && s.disabled)",
           "the shared keyboard off")
    b.js("document.querySelector('aside.snippets .show-all').click()")
    assert cards() == ["greet", "ios version", "key only"], cards()
    print("6 snippets: this pane, all tabs (after asking), the shared keyboard's panes; Show all")

    # Drag the third pane's tab from its header onto the first pane.
    focus_pane(2)
    b.js("""(() => { window.__dt = new DataTransfer();
        document.querySelector('.pane-card.focused .pane-tabs .tab')
            .dispatchEvent(new DragEvent('dragstart', {dataTransfer: window.__dt, bubbles: true})); })()""")
    b.wait("document.querySelectorAll('.pane-drop').length == 3", "a drop zone on each pane")
    b.js("""(() => { const z = [...document.querySelectorAll('.pane-drop')]
            .sort((a, c) => a.getBoundingClientRect().left - c.getBoundingClientRect().left
                || a.getBoundingClientRect().top - c.getBoundingClientRect().top)[0];
        z.dispatchEvent(new DragEvent('dragover', {dataTransfer: window.__dt, bubbles: true, cancelable: true}));
        z.dispatchEvent(new DragEvent('drop', {dataTransfer: window.__dt, bubbles: true, cancelable: true})); })()""")
    b.wait(VISIBLE + ".length == 2 && !document.querySelector('.pane-drop')", "the panes merged")
    # Every pane's tabs are in sight, whichever pane is focused.
    heads = lambda: b.js("[...document.querySelectorAll('.pane-card')].map(p => p.querySelectorAll('.pane-tabs .tab').length)")
    for i in range(2):
        focus_pane(i)
        assert sorted(heads()) == [1, 2], heads()
    # A click on a tab of the pane that is not focused shows it there.
    two = "[...document.querySelectorAll('.pane-card')].find(p => p.querySelectorAll('.pane-tabs .tab').length == 2)"
    b.js("[...document.querySelectorAll('.pane-card')].find(p => p.querySelectorAll('.pane-tabs .tab').length == 1)"
         ".querySelector('.tab-name').click()")
    b.wait("!(%s).classList.contains('focused')" % two, "the other pane focused")
    b.js("(%s).querySelector('.tab:not(.current) .tab-name').click()" % two)
    b.wait("(%s).classList.contains('focused')" % two, "its pane focused by the tab")
    # A page goes over the split; the row's split tab goes back to it.
    b.js("document.querySelector('.tabstrip .page-tab').click()")
    b.wait(VISIBLE + ".length == 0", "the Dashboard over the split")
    b.js("document.querySelector('.tabstrip .split-tab .tab-name').click()")
    b.wait(VISIBLE + ".length == 2", "back to the split")
    print("7 a tab dragged to another pane; each pane has its own tabs")
    b.shot("w6-panes.png")

    term_bg = ("(() => { const v = " + VISIBLE + "[0]; return [...v.querySelectorAll('.xterm, .xterm *')]"
               ".map(e => getComputedStyle(e).backgroundColor)"
               ".find(c => c != 'rgba(0, 0, 0, 0)' && c != 'rgb(0, 0, 0)') || null; })()")
    before = b.js(term_bg)
    skin("cursed")
    time.sleep(0.5)
    after = b.js(term_bg)
    assert before != after, (before, after)
    print("8 a new skin restyles open terminals:", before, "->", after)

    connect("modern-key")
    b.wait("document.querySelector('.statusbar .status-item.accent')?.innerText == 'Linux'"
           " && document.querySelector('.pane-card.focused .tab.current')?.innerText.includes('modern-key')",
           "Linux from the host", 30)
    print("9 the host's device type applies at once")
    b.assert_clean("10")

    b.open()
    assert b.js("document.documentElement.style.getPropertyValue('--bg')") == "#0b0607"
    b.sign_in()
    b.open_settings("Appearance")
    assert b.js("document.querySelector('.skin-choice.current')?.dataset.skin") == "cursed"
    b.close_settings()
    print("11 the skin is kept after a reload")
