# SPDX-License-Identifier: GPL-3.0-or-later
"""Sharing with someone else on the server (#131): one host, which the friend
finds under "Shared with me" and opens through the server without its login;
then the whole workspace, with what a User may not do left out, and its end
when the Owner removes them."""
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import cdp  # noqa: E402
from cdp import Browser  # noqa: E402

FRIEND = "friend@example.com"
GUEST = "Shared with me"
MENU = "[...document.querySelectorAll('.menu .menu-item')].map(x => x.innerText.trim())"
ROWS = "[...document.querySelectorAll('.host-row .name')].map(x => x.innerText.trim())"
MODAL = "(window.__top()?.innerText || '')"


def menu_of(p, expr):
    """The entries of the menu of what `expr` finds."""
    p.open_drawer()
    p.js(f"window.__context({expr})")
    p.wait("!!document.querySelector('.menu')", "the menu")
    items = p.js(MENU)
    p.js("document.querySelector('.menu-backdrop').click()")
    p.wait("!document.querySelector('.menu')", "the menu closed")
    return items


def fill(p, selector, value):
    p.js("""(() => { const i = window.__top().querySelector(%s);
        i.value = %s; i.dispatchEvent(new Event('input', {bubbles: true})); })()"""
         % (json.dumps(selector), json.dumps(value)))


def close(p):
    p.js("[...window.__top().querySelectorAll('button')].find(b => ['Done', 'Close', 'Cancel']"
         ".includes(b.innerText.trim()) || b.getAttribute('aria-label') == 'Close').click()")
    p.wait("!document.querySelector('.modal')", "the dialog closed")


def accept(p, title, shot):
    """Answers the invitation `title` with Accept, once a sync brings it."""
    p.sync_now()
    p.dialog(title, "the invitation")
    p.shot(shot)
    p.js("window.__top().querySelector('.confirm-yes').click()")


def arrives(p, name):
    """Waits for the workspace `name`, and shows it."""
    end = time.time() + 30
    while name not in p.workspaces():
        assert time.time() < end, name + " did not arrive"
        time.sleep(0.5)
    p.show_workspace(name)


with Browser(1300, 900) as b, Browser(1300, 900) as f:
    b.open()
    b.sign_in()
    # The server knows the host's key once its owner has connected.
    b.js("window.__row('modern').querySelector('.term-btn').click()")
    b.wait("document.querySelector('.dialog')?.innerText.includes('First connection')", "the host key", 45)
    b.click(".dialog button", "Trust and connect")
    b.wait("window.__screen(0).includes('$')", "the owner's prompt", 45)

    cdp.EMAIL = FRIEND
    f.open()
    f.sign_in(wait=False)
    f.wait("!!document.querySelector('.ws-switch') && !document.querySelector('.signin-anim')", "the friend's page", 60)
    # A new account is asked once, before any invitation.
    f.wait("window.__asked.some(q => q.startsWith('Hand your server workspaces'))", "the hand-over question", 45)
    f.wait("!document.querySelector('.modal')", "the hand-over", 30)
    f.js("window.__autoconfirm = false")
    print("1 both signed in")

    b.row_menu("kbd-only", "Share host…")
    b.dialog("Share host")
    b.wait(MODAL + ".includes('Only a host the server can connect to by itself')", "why it can't be shared")
    assert not b.js("!!window.__top().querySelector('#share-host-name')")
    close(b)
    b.row_menu("modern", "Share host…")
    b.dialog("Share host")
    b.wait(MODAL + ".includes('Not shared with anyone yet.')", "an empty list")
    fill(b, "#share-host-name", FRIEND)
    b.save()
    b.wait(MODAL + ".includes('no answer yet')", "the invitation listed", 30)
    b.shot("w51-1-share-host.png")
    close(b)
    print("2 one host shared")

    accept(f, "admin shares “modern” with you", "w51-2-invitation.png")
    arrives(f, GUEST)
    f.open_drawer()
    f.wait(ROWS + ".includes('modern')", "the host", 30)
    assert f.js(ROWS) == ["modern"], f.js(ROWS)
    items = menu_of(f, "window.__row('modern')")
    print("3 the friend's menu:", items)
    assert "Remove from Shared with me…" in items and "Open terminal" in items, items
    for gone in ("Edit…", "Delete…", "Copy password", "Share host…", "Rename…", "Duplicate…", "Save config"):
        assert gone not in items, items
    assert not f.js("!!document.querySelector('.new-host')"), "New host in someone else's"
    f.shot("w51-3-shared-with-me.png")

    f.js("window.__row('modern').querySelector('.term-btn').click()")
    f.wait("window.__screen(0).includes('$')", "the friend's prompt", 45)
    f.type("echo from-$((40+2))")
    f.wait("window.__screen(0).includes('from-42')", "the output")
    f.shot("w51-4-terminal.png")
    f.row_menu("modern", "tmux sessions")
    f.wait("!!document.querySelector('.tabview:not(.hidden) .tmux, .tabview:not(.hidden) .tmux-view')"
           " || document.querySelector('.tabview:not(.hidden)')?.innerText.toLowerCase().includes('tmux')",
           "the tmux tab", 45)
    f.wait("!document.querySelector('.tabview:not(.hidden)').innerText.includes('Connecting')", "the tmux list", 45)
    assert "The tmux sessions running on modern" in f.js("document.querySelector('.tabview:not(.hidden)').innerText")
    f.shot("w51-5-tmux.png")
    print("4 a terminal and tmux through the server")

    b.row_menu("modern", "Share host…")
    b.wait(MODAL + ".includes('Can use it')", "the accepted share", 30)
    b.js("[...window.__top().querySelectorAll('.member button')].find(x => x.innerText.trim() == 'Stop').click()")
    b.wait(MODAL + ".includes('Not shared with anyone yet.')", "the share ended", 30)
    assert "Stop sharing modern with" in b.js("window.__asked.join(' ')")
    close(b)
    f.sync_now()
    f.wait("!document.querySelector('.modal') && !%s.includes('modern')" % ROWS, "the host gone", 60)
    f.shot("w51-6-ended.png")
    print("5 the share ended")

    b.new_workspace()
    b.dialog("New workspace")
    b.js("window.__set('Name', 'Private')")
    b.save()
    b.wait("!document.querySelector('.modal')", "a workspace to keep private")
    b.show_workspace("Lab")
    b.open_drawer()
    b.js("window.__asked.length = 0")
    b.open_settings("Workspaces")
    b.wait("!!document.querySelector('#workspace-members')", "Members…")
    b.js("document.querySelector('#workspace-members').click()")
    b.wait("!!window.__top()?.querySelector('.invite-member input')", "the invitation form", 30)
    fill(b, ".invite-member input", FRIEND)
    b.save()
    b.wait(MODAL + ".includes('no answer yet')", "the invitation listed", 45)
    asked = b.js("window.__asked.join(' ')")
    assert "Share Lab?" in asked and "2 saved logins" in asked, asked
    b.shot("w51-7-members.png")
    close(b)
    print("6 the workspace shared:", asked)

    accept(f, "admin invites you to “Lab” as User", "w51-8-invitation.png")
    arrives(f, "Lab")
    f.open_drawer()
    f.wait(ROWS + ".length >= 6", "the hosts", 30)
    items = menu_of(f, "window.__row('modern')")
    print("7 a User's menu:", items)
    assert "Copy password" in items and "Open terminal" in items, items
    for gone in ("Edit…", "Delete…", "Share host…", "Rename…"):
        assert gone not in items, items
    f.shot("w51-9-lab.png")

    b.js("document.querySelector('#workspace-members').click()")
    b.wait("[...document.querySelectorAll('.member button')].some(x => x.innerText.trim() == 'Remove')", "the member", 30)
    b.js("[...document.querySelectorAll('.member button')].find(x => x.innerText.trim() == 'Remove').click()")
    b.wait("(document.querySelector('.members-note')?.innerText || '').includes('Fixture')", "the logins to change", 30)
    b.shot("w51-10-removed.png")
    print("8 removed:", b.js("document.querySelector('.members-note').innerText"))
    f.sync_now()
    f.wait("!document.body.innerText.includes('kbd-only')", "the workspace gone", 60)
    f.shot("w51-11-gone.png")
    print("9 gone for the friend:", f.js("document.querySelector('.banner')?.innerText"))
    # A workspace nobody shares yet has no members to read.
    b.assert_clean("10", expected=["/members"])
    # Before it handed anything over, and as its access ends.
    f.assert_clean("11", expected=["403", "404"])
