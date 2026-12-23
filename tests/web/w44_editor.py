# SPDX-License-Identifier: GPL-3.0-or-later
"""One editor for a host, a folder and several hosts: a folder's sudo
password is used by the hosts inside (one with its own can be made to
follow), and hosts chosen together get only what was changed."""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import Browser  # noqa: E402

SUDO = "Sudo password"
TMUX = "Start in tmux"
SCROLLBACK = "Scrollback"


def row(b, label):
    return b.js("window.__hrow(%r).querySelector('.he-ctl').innerText" % label)


def press(b, label, text):
    b.js("[...window.__hrow(%r).querySelectorAll('button')].find(x => x.innerText.trim() == %r).click()"
         % (label, text))


def saved(b, what):
    b.save()
    b.wait("!document.querySelector('.modal')", what)


def edit(b, host):
    b.row_menu(host, "Edit…")
    b.dialog(host, "the host editor")


def click(b, host, keys):
    b.js("window.__row(%r).dispatchEvent(new MouseEvent('click', {bubbles: true, %s}))" % (host, keys))


def choose(b, *hosts):
    for i, h in enumerate(hosts):
        click(b, h, "ctrlKey: true" if i else "")


def edit_chosen(b, n):
    b.click(".chosen-bar button", "Edit…")
    b.dialog("Edit %d hosts" % n, "the editor of several hosts")


with Browser(1400, 900) as b:
    b.open()
    b.sign_in()

    # A folder with two hosts in it.
    b.js("document.querySelector('.ws-head .plus').click()")
    b.dialog("New folder", "the folder editor")
    b.js("window.__set('Name', 'Racks')")
    saved(b, "the folder made")
    for h in ("modern", "modern-key"):
        edit(b, h)
        b.js("window.__pick('Folder', 'Lab › Racks')")
        saved(b, h + " moved into it")

    # A host with a sudo password of its own.
    edit(b, "modern")
    b.js("window.__set(%r, 'mine')" % SUDO)
    assert "Set on this host" in row(b, SUDO), row(b, SUDO)
    saved(b, "the host saved")

    # The folder: the same rows, and it says one host inside has its own.
    b.row_menu("Racks", "Folder settings…")
    b.dialog("Racks", "the folder editor")
    tabs = b.js("[...window.__top().querySelectorAll('.modal-tab')].map(t => t.innerText)")
    assert tabs[0] == "Basics" and "Terminal" in tabs, tabs
    assert "1 host inside has its own." in row(b, SUDO), row(b, SUDO)
    b.js("window.__set(%r, 'folders')" % SUDO)
    b.js("window.__hrow(%r).querySelector('.he-inside input').click()" % SUDO)
    b.shot("w44-1-folder.png")
    saved(b, "the folder saved")
    edit(b, "modern")
    assert "From folder Racks" in row(b, SUDO), row(b, SUDO)
    assert b.js("window.__switch(%r).checked" % SUDO) is True, "not offered without a second switch"
    b.shot("w44-2-host.png")
    b.cancel()
    print("1 the folder's sudo password reaches the hosts inside, and one with its own can follow")

    # Two hosts together: only tmux is changed, on both.
    edit(b, "modern-key")
    b.js("window.__tab('Terminal')")
    b.js("window.__set(%r, '1234')" % SCROLLBACK)
    saved(b, "a scrollback of its own")
    choose(b, "modern", "modern-key")
    b.wait("document.querySelector('.chosen-bar')?.innerText.includes('2 selected')", "the bar")
    b.shot("w44-3-chosen.png")
    # The names stay readable beside the tick boxes, and nothing scrolls sideways.
    lost = b.js("[...document.querySelectorAll('.host-row .name')].filter(n => n.getBoundingClientRect().width < 20)"
                ".map(n => n.innerText)")
    assert lost == [], "names hidden while choosing: %s" % lost
    assert b.js("[...document.querySelectorAll('.host-tick')].every(t => t.getBoundingClientRect().width < 30)")
    edit_chosen(b, 2)
    assert "Not changed." in row(b, SUDO), row(b, SUDO)
    b.js("window.__tab('Terminal')")
    b.js("window.__flip(%r)" % TMUX)
    assert "Will be changed." in row(b, TMUX), row(b, TMUX)
    assert "Not changed." in row(b, SCROLLBACK), row(b, SCROLLBACK)
    b.shot("w44-4-many.png")
    saved(b, "both saved")
    for h in ("modern", "modern-key"):
        edit(b, h)
        assert b.js("window.__switch(%r).checked" % TMUX) is True, h
        assert "Set on this host" in row(b, TMUX), row(b, TMUX)
        kept = b.js("window.__label(%r).querySelector('input').value" % SCROLLBACK)
        assert kept == ("1234" if h == "modern-key" else ""), (h, kept)
        b.cancel()
    print("2 two hosts edited together: only the changed setting, on both")

    # A change taken back changes nothing; "Use the folder's" does.
    choose(b, "modern", "modern-key")
    edit_chosen(b, 2)
    b.js("window.__set(%r, 'x')" % SUDO)
    assert "Will be changed." in row(b, SUDO), row(b, SUDO)
    press(b, SUDO, "Leave as it is")
    assert "Not changed." in row(b, SUDO), row(b, SUDO)
    press(b, TMUX, "Use the folder’s")
    assert "Each host will use its folder" in row(b, TMUX), row(b, TMUX)
    saved(b, "both saved again")
    for h in ("modern", "modern-key"):
        edit(b, h)
        assert "Set on this host" not in row(b, TMUX), row(b, TMUX)
        assert "From folder Racks" in row(b, SUDO), row(b, SUDO)
        b.cancel()
    print("3 a row can be left alone again, or put back to the folder's, on every chosen host")

    # Shift-click takes everything between; the tick boxes add and remove.
    order = b.js("[...document.querySelectorAll('.host-row .name')].map(n => n.innerText)")
    b.click(".chosen-bar button", "Clear")
    click(b, order[0], "")
    click(b, order[2], "shiftKey: true")
    assert "3 selected" in b.js("document.querySelector('.chosen-bar').innerText")
    b.js("window.__row(%r).querySelector('.host-tick').click()" % order[1])
    b.wait("document.querySelector('.chosen-bar').innerText.includes('2 selected')", "one unticked")
    click(b, order[0], "")
    b.wait("!document.querySelector('.chosen-bar')", "a plain click to end choosing")
    print("4 Shift-click, tick boxes, and a plain click ends it")
    b.assert_clean(5)
