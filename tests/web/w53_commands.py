# SPDX-License-Identifier: GPL-3.0-or-later
"""The tabs and the Commands panel, as the app's (#151, #123): names, colors,
order, closing and opening again; the Split control and the layout buttons;
one search over snippets, scripts and history, pins, and the panel out of the
way in a split and over the terminal."""
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import VISIBLE, Browser  # noqa: E402

TABS = "[...document.querySelectorAll('.tabstrip .session-tab')]"
NAMES = TABS + ".map(t => t.querySelector('.tab-title').innerText.trim())"
PANEL = "document.querySelector('aside.snippets')"
CARDS = "[...document.querySelectorAll('aside.snippets .snippet .name')].map(n => n.innerText.trim())"
MENU = "[...document.querySelectorAll('.menu .menu-item')].map(i => i.innerText.trim())"
FOUND = "[...document.querySelectorAll('aside.snippets .panel-tabs .segment')].map(s => s.innerText)"
GRID = "document.querySelector('.layout-picker [aria-label=Grid]')"


def tab_menu(b, i, item=None):
    b.js("window.__context(%s[%d])" % (TABS, i))
    b.wait("!!document.querySelector('.menu')", "the tab's menu")
    if item:
        b.js("window.__item(%s)" % json.dumps(item))


def rename(b, i, name):
    tab_menu(b, i, "Rename\u2026")
    b.dialog("Rename tab", "the name dialog")
    b.js("window.__set('Name', %s)" % json.dumps(name))
    b.save()
    b.wait("!document.querySelector('.modal')", "the tab renamed")


def drag(b, i, onto):
    b.js("""(() => { const dt = new DataTransfer(), t = %s;
        const go = (e, k) => e.dispatchEvent(new DragEvent(k, {dataTransfer: dt, bubbles: true, cancelable: true}));
        go(t[%d], 'dragstart'); go(t[%d], 'dragover'); go(t[%d], 'drop'); })()""" % (TABS, i, onto, onto))


def search(b, text):
    b.js("""(() => { const i = document.querySelector('aside.snippets .commands-search');
        i.value = %s; i.dispatchEvent(new Event('input', {bubbles: true})); })()""" % json.dumps(text))


def pick(b, name):
    b.wait("[...document.querySelectorAll('.palette-item')].some(p => p.querySelector('.palette-title').innerText == %s)"
           % json.dumps(name), name + " in the list")
    b.js("[...document.querySelectorAll('.palette-item')].find(p => p.querySelector('.palette-title').innerText == %s).click()"
         % json.dumps(name))


with Browser(1300, 850) as b:
    b.open()
    b.sign_in()

    b.js("window.__row('modern').querySelector('.term-btn').click()")
    b.wait("document.querySelector('.dialog')?.innerText.includes('First connection')", "the host key", 45)
    b.click(".dialog button", "Trust and connect")
    b.wait("window.__screen(0).includes('$')", "the prompt", 45)
    assert not b.js("document.querySelector('.layout-picker:not(.split-picker)')"), "layouts with one pane"

    # A second terminal of a host is numbered.
    tab_menu(b, 0, "Open again in a new tab")
    b.wait(NAMES + ".length == 2 && window.__screen(0).includes('$')", "a second terminal", 45)
    assert b.js(NAMES) == ["modern", "modern (2)"], b.js(NAMES)
    # + lists the hosts, the one opened last first.
    b.js("document.querySelector('.tab-new').click()")
    b.wait("!!document.querySelector('.palette-item')", "the hosts")
    first = b.js("[...document.querySelectorAll('.palette-item .palette-title')].map(p => p.innerText)")
    assert first[0] == "modern" and "Dashboard" not in first, first
    b.js("document.querySelector('.palette-item').click()")
    b.wait(NAMES + ".length == 3", "a third terminal", 45)
    assert b.js(NAMES)[2] == "modern (3)", b.js(NAMES)
    b.wait(TABS + ".every(t => t.querySelector('.dot').classList.contains('ok'))", "all connected", 45)
    print("1 a second terminal is numbered; + lists the hosts, the last one first")

    rename(b, 1, "logs")
    tab_menu(b, 1)
    b.js("document.querySelector('.menu .color-pick[aria-label=Blue]').click()")
    b.wait(TABS + "[1].classList.contains('mark-blue')", "the tab marked")
    assert b.js("getComputedStyle(%s[1], '::after').backgroundColor" % TABS) not in ("", "rgba(0, 0, 0, 0)")
    drag(b, 1, 0)
    b.wait(NAMES + "[0] == 'logs'", "the tab moved first")
    drag(b, 0, 2)
    b.wait(NAMES + "[2] == 'logs'", "and last")
    assert b.js(NAMES) == ["modern", "modern (3)", "logs"], b.js(NAMES)
    b.shot("w53-1-tabs.png")
    print("2 a tab is named, colored and dragged into place:", b.js(NAMES))

    # Closed and opened again: with its name and color.
    b.js(TABS + "[2].querySelector('.tab-close').click()")
    b.wait(NAMES + ".length == 2", "closed")
    tab_menu(b, 0, "Reopen closed tab")
    b.wait(NAMES + ".includes('logs') && " + TABS + "[2].classList.contains('mark-blue')", "opened again", 45)
    b.wait("window.__screen(0).includes('$')", "its prompt", 45)
    # Reconnect, while connected: back to its session on the server, and what
    # the old connection still says does not close the new one.
    b.type("echo old-$((1+1))")
    b.wait("window.__screen(0).includes('old-2')", "typed")
    tab_menu(b, 2, "Reconnect")
    time.sleep(2)
    b.wait(TABS + "[2].querySelector('.dot').classList.contains('ok')", "connected again", 45)
    b.type("echo new-$((1+2))")
    b.wait("window.__screen(0).includes('new-3')", "the terminal works after Reconnect", 15)
    tab_menu(b, 1, "Close other tabs")
    b.wait(NAMES + ".length == 1", "the others closed")
    print("3 reopened with its name and color, reconnected, and the others closed")

    # Many tabs: the row scrolls and lists them.
    for n in range(2, 9):
        tab_menu(b, 0, "Open again in a new tab")
        b.wait(NAMES + ".length == %d" % n, "tab %d" % n, 45)
        b.wait("document.querySelector('.session-tab.current .dot').classList.contains('ok')", "connected", 45)
    b.wait("!!document.querySelector('.all-tabs')", "the button for the tabs out of view")
    b.shot("w53-2-many.png")
    b.js("document.querySelector('.all-tabs').click()")
    b.wait("%s.length == 8" % MENU, "every tab in the list")
    b.js("document.querySelectorAll('.menu .menu-item')[0].click()")
    b.wait(TABS + "[0].classList.contains('current')", "the first tab shown")
    tab_menu(b, 0, "Close tabs to the right")
    b.wait(NAMES + ".length == 1", "those to the right closed")
    b.wait("!document.querySelector('.all-tabs')", "no list needed")
    print("4 many tabs: the row lists those out of view")

    # Snippets, one search, pins.
    b.js("document.querySelector('.snippets-toggle').click()")
    b.wait("!!" + PANEL, "the panel")
    assert not b.js("document.querySelector('aside.snippets .send-to')"), "Send to with one terminal"
    for name, body in (("uptime", "uptime"), ("disk", "df -h\nlsblk"), ("vms", "echo vm-$((40+2))")):
        b.js("document.querySelector('aside.snippets .new-snippet').click()")
        b.dialog("New snippet", "the snippet editor")
        b.js("window.__set('Name', %s)" % json.dumps(name))
        b.js("window.__set('Commands', %s)" % json.dumps(body))
        b.save()
        b.wait("!document.querySelector('.modal')", "snippet " + name)
    row = "[...document.querySelectorAll('aside.snippets .snippet')].find(c => c.querySelector('.name').innerText.trim().endsWith(%s))"
    b.js("window.__context(%s)" % (row % json.dumps("vms")))
    b.js("window.__item('Pin to the top')")
    b.wait(CARDS + "[0].endsWith('vms')", "pinned on top")
    search(b, "df")
    b.wait(FOUND + "[0] == 'Snippets 1'", "the search counts")
    assert b.js(CARDS) == ["disk"], b.js(CARDS)
    assert b.js(FOUND)[1] == "Scripts 0", b.js(FOUND)
    b.js("document.querySelector('aside.snippets .commands-search').focus()")
    b.key("Escape", "\x1b", 27)
    b.wait(CARDS + ".length == 3", "Escape clears the search")
    b.js((row % json.dumps("vms")) + ".querySelector('.snippet-send').click()")
    b.wait("window.__screen(0).includes('vm-42')", "the snippet sent")
    b.shot("w53-3-panel.png")
    b.js("document.querySelector('#panel-scripts').click()")
    b.wait("!!document.querySelector('#snippets-open-scripts')", "the scripts")
    b.js("document.querySelector('#panel-snippets').click()")
    print("5 one search over the lists, a pinned snippet on top, Escape clears it")

    # Over the terminal: it keeps its size; Escape and a click beside close.
    width = "document.querySelector('.tabview:not(.hidden)').getBoundingClientRect().width"
    beside = b.js(width)
    b.js("document.querySelector('.commands-pin').click()")
    b.wait(width + " > %f" % (beside + 200), "the terminal wide again")
    assert b.js("!!" + PANEL)
    b.shot("w53-4-over.png")
    b.js("document.querySelector('.tabview:not(.hidden) .xterm-helper-textarea').focus()")
    b.key("Escape", "\x1b", 27)
    b.wait("!" + PANEL, "closed with Escape")
    b.js("document.querySelector('.snippets-toggle').click()")
    b.wait("!!" + PANEL, "open again")
    for t in ("mousePressed", "mouseReleased"):
        b.call("Input.dispatchMouseEvent", type=t, x=300, y=400, button="left", clickCount=1)
    b.wait("!" + PANEL, "closed by a click beside it")
    b.js("document.querySelector('.snippets-toggle').click()")
    b.wait("!!" + PANEL, "open once more")
    b.js("document.querySelector('.commands-pin').click()")
    print("6 over the terminal: nothing resizes, Escape and a click beside it close it")

    # The Split control asks what goes in the new pane.
    b.js("document.querySelector('.split-picker [aria-label=\"Split right\"]').click()")
    b.wait("document.querySelector('.palette')?.getAttribute('aria-label') == 'New pane'", "the question")
    assert b.js("document.querySelector('.palette-item .palette-detail').innerText") == "The same host again"
    b.shot("w53-5-split.png")
    b.js("document.querySelector('.palette-item').click()")
    b.wait(VISIBLE + ".length == 2 && window.__screen(1).includes('$')", "two panes", 45)
    b.wait("!" + PANEL, "the panel out of the way in a split")
    b.js("document.querySelector('.snippets-toggle').click()")
    b.wait("!!document.querySelector('aside.snippets .send-to')", "opened by hand, with Send to")
    b.js("document.querySelector('.snippets-toggle').click()")
    # Grid needs three panes.
    assert b.js(GRID + ".getAttribute('aria-disabled')") == "true"
    assert b.js(GRID + ".title") == "Grid needs three panes or more"
    b.js("document.querySelector('.tabstrip .page-tab').click()")
    b.wait("!document.querySelector('.layout-picker') && !document.querySelector('.shared-toggle')",
           "no pane buttons over a page")
    b.js("document.querySelector('.tabstrip .split-tab .tab-name').click()")
    b.wait("!!" + GRID, "back with the split")
    # A tab of the pane moved into a third one.
    b.menu(".pane-card.focused .session-tab", "Open again in a new tab")
    b.wait("document.querySelectorAll('.pane-card.focused .session-tab').length == 2", "a tab beside it", 45)
    name = b.js("document.querySelector('.pane-card.focused .session-tab.current .tab-title').innerText")
    b.js("document.querySelector('.split-picker [aria-label=\"Split down\"]').click()")
    pick(b, name)
    b.wait(VISIBLE + ".length == 3", "three panes")
    assert b.js(GRID + ".getAttribute('aria-disabled')") == "false"
    b.shot("w53-6-panes.png")
    print("7 Split asks what goes in the new pane; Grid from three panes; none over a page")

    # Names and colors come back after a refresh; the pins too.
    b.js("window.__context(document.querySelector('.pane-card.focused .session-tab'))")
    b.js("window.__item('Rename\u2026')")
    b.dialog("Rename tab", "the name dialog")
    b.js("window.__set('Name', 'kept')")
    b.save()
    b.js("window.__context(document.querySelector('.pane-card.focused .session-tab'))")
    b.js("document.querySelector('.menu .color-pick[aria-label=Red]').click()")
    time.sleep(1)
    b.open()
    b.sign_in()
    b.wait("document.querySelector('.banner.reopen')?.innerText.includes('kept')", "the offer, by its name")
    b.click(".banner.reopen button", "Open again")
    b.wait("[...document.querySelectorAll('.session-tab.mark-red .tab-title')].some(t => t.innerText == 'kept')",
           "its name and color", 60)
    print("8 names and colors come back after a refresh")
    b.assert_clean("9")
print("w53_commands passed")
