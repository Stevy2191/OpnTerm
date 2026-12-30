# SPDX-License-Identifier: GPL-3.0-or-later
"""The window as in the apps (0.4.1): the app's fonts, a sidebar with the
host tree, the title bar with the tabs, a status bar, right-click menus for
hosts, the workspace, tabs and the account, Ctrl+Shift+K and the palette,
the host drawer over the window (closed at first, opened from the menu), and
the drawer on a phone."""
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import ACCOUNT_BUTTON, CREDENTIALS_BUTTON, Browser  # noqa: E402

TABS = "[...document.querySelectorAll('.tabstrip .tab:not(.page-tab)')]"
STATUS = "[...document.querySelectorAll('.statusbar .status-item')].map(x => x.innerText)"


def rect(b, sel):
    return b.js("(() => { const r = document.querySelector(%s).getBoundingClientRect();"
                " return [Math.round(r.width), Math.round(r.height)]; })()" % json.dumps(sel))


def menu(b, js_el):
    b.js("window.__context(%s)" % js_el)
    items = b.wait("[...document.querySelectorAll('.menu .menu-item')].map(x => x.innerText)", "the menu")
    return items


def close_menu(b):
    b.js("document.querySelector('.menu-backdrop').click()")
    b.wait("!document.querySelector('.menu')", "the menu closed")


with Browser(1400, 860) as b:
    b.open()
    b.shot("w11-0-signin.png")
    b.sign_in()
    b.js("document.fonts.ready", await_promise=True)
    assert b.js("document.fonts.check('13px Inter')"), "Inter not loaded"
    assert "Inter" in b.js("getComputedStyle(document.body).fontFamily")
    # The drawer starts closed; the menu, title bar and tab row have their sizes.
    assert b.js("document.querySelector('.sidebar').classList.contains('hidden')"), "the drawer open at the start"
    assert rect(b, ".rail")[0] == 168, rect(b, ".rail")
    assert rect(b, ".appbar")[1] == 40, rect(b, ".appbar")
    assert rect(b, ".tabrow")[1] == 36, rect(b, ".tabrow")
    b.open_drawer()
    assert rect(b, ".sidebar")[0] == 280, rect(b, ".sidebar")
    assert b.js("document.documentElement.scrollHeight") <= 860, "the page scrolls"
    assert b.js("document.querySelector('.page-tab')?.innerText.includes('Dashboard')")
    assert b.js(STATUS)[0] == "Dashboard", b.js(STATUS)
    assert b.js("document.querySelector('.ws-head')?.innerText.trim().toUpperCase().startsWith('LAB')"), \
        b.js("document.querySelector('.ws-head')?.innerText")
    # A card's second line: the address, then the protocol.
    proto = b.js("window.__row('telnet-direct').querySelector('.addr')?.innerText")
    assert proto.endswith("Telnet"), proto
    print("1 the app's fonts and sizes; Dashboard in the title bar and the status bar; the host tree")
    b.shot("w11-1-window.png")

    # Menus: the host's, the workspace's and Settings; Esc closes one.
    host = menu(b, "window.__row('modern')")
    assert host[:5] == ["Open terminal", "Open files", "tmux sessions", "Save config", "Open metrics"] and host[-2:] == ["Rename…", "Delete…"], host
    close_menu(b)
    ws = menu(b, "document.querySelector('.ws-head')")
    assert ws == ["New host", "New folder", "Workspace settings…", "Members…", "Host defaults…", "Import…", "Export workspace…",
                  "Import SSH config…", "Scan network…", "Add workspace…"], ws
    b.call("Input.dispatchKeyEvent", type="keyDown", key="Escape", code="Escape", windowsVirtualKeyCode=27)
    b.wait("!document.querySelector('.menu')", "Esc to close the menu")
    b.js(ACCOUNT_BUTTON + ".click()")
    account = b.wait("[...document.querySelectorAll('.menu .menu-item')].map(x => x.innerText)", "the account menu")
    assert account == ["Security…", "Users & invites…", "Server & updates…", "Lock", "Sign out"], account
    b.shot("w11-2-account-menu.png")
    close_menu(b)
    print("2 menus for a host, the workspace and the account")

    # Ctrl+Shift+K, then the search: Enter opens the first match.
    b.call("Input.dispatchKeyEvent", type="keyDown", key="K", code="KeyK", windowsVirtualKeyCode=75, modifiers=10)
    b.call("Input.dispatchKeyEvent", type="keyUp", key="K", code="KeyK", windowsVirtualKeyCode=75, modifiers=10)
    b.wait("document.activeElement?.classList.contains('palette-input')", "Ctrl+Shift+K to open the palette")
    b.call("Input.insertText", text="moder")
    b.wait("document.querySelector('.palette-item.current .palette-title')?.innerText == 'modern'", "the match")
    b.call("Input.dispatchKeyEvent", type="keyDown", key="Enter", code="Enter", windowsVirtualKeyCode=13)
    b.wait("!!document.querySelector('.dialog') || window.__screen(0).includes('$')", "a terminal for the first match", 30)
    if b.js("!!document.querySelector('.dialog')"):
        b.click(".dialog button", "Trust and connect")
    b.wait("window.__screen(0).includes('$')", "a prompt", 30)
    assert b.js(TABS + ".map(t => t.innerText.trim())")[0].startswith("modern"), b.js(TABS + ".map(t => t.innerText)")
    b.wait(STATUS + ".join(' ').includes('SSH · 127.0.0.1') && " + STATUS + ".includes('UTF-8')"
           " && " + STATUS + ".some(s => /^\\d+×\\d+$/.test(s))", "the terminal in the status bar")
    print("3 Ctrl+Shift+K, the palette and Enter opened a terminal; the status bar:", b.js(STATUS))
    b.shot("w11-3-terminal.png")

    # The page tab: the Dashboard and back; the tab's menu closes it.
    b.js("document.querySelector('.page-tab').click()")
    b.wait("!!document.querySelector('.dashboard-page') && document.querySelector('.sessions').classList.contains('hidden')",
           "the Dashboard")
    b.js(TABS + "[0].querySelector('.tab-name').click()")
    b.wait("!document.querySelector('.sessions').classList.contains('hidden')", "the terminal again")
    tab = menu(b, TABS + "[0]")
    assert tab == ["Rename\u2026", "Open again in a new tab", "Reconnect", "Split right", "Split down", "Close", "Close and end session", "Close, keep running"], tab
    b.js("window.__item('Close')")
    b.wait(TABS + ".length == 0", "the tab closed")
    print("4 the page tab and the tab's menu")

    # The drawer: the rail's Hosts button opens and closes it (over the
    # window, so the main area keeps its width); a click in the main area, or
    # opening a tab, closes it.
    hosts_btn = "document.querySelector('.rail-btn[aria-label^=\"Hosts\"]')"
    shown = "!document.querySelector('.sidebar').classList.contains('hidden')"
    main_w = rect(b, ".main")[0]
    b.js(hosts_btn + ".click()")
    b.wait(shown, "the drawer opened from the rail")
    assert rect(b, ".main")[0] == main_w, (main_w, rect(b, ".main"))
    b.js(hosts_btn + ".click()")
    b.wait("!(" + shown + ")", "the drawer closed from the rail")
    b.open_drawer()
    b.js("document.querySelector('.tabrow').dispatchEvent(new MouseEvent('mousedown', {bubbles: true}))")
    b.wait("!(" + shown + ")", "the drawer closed by a click in the main area")
    b.row_menu("modern", "Open terminal")
    b.wait("window.__screen(0).includes('$')", "a prompt", 30)
    assert b.js("document.querySelector('.sidebar').classList.contains('hidden')"), "the drawer open over the new tab"
    print("5 the drawer opens from the rail and closes on a click in the main area or a new tab")

    # A dark skin.
    b.skin("default-dark")
    b.wait("window.__screen(0).includes('$')", "a prompt", 30)
    time.sleep(0.5)
    b.shot("w11-4-dark.png")
    b.assert_clean("6")

with Browser(390, 844, mobile=True, scale=2) as b:
    b.open()
    b.sign_in()
    assert b.js("document.querySelector('.sidebar').classList.contains('hidden')"), "the drawer open after signing in"
    assert b.js("document.querySelector('#host-search').placeholder") == "Search hosts"
    b.shot("w11-5-phone.png")
    b.js("document.querySelector('.show-side').click()")
    b.wait("!!document.querySelector('.side-backdrop')", "the drawer")
    w = rect(b, ".sidebar")[0]
    assert w < 390, w
    b.shot("w11-6-phone-drawer.png")
    b.js(CREDENTIALS_BUTTON + ".click()")
    b.wait("!document.querySelector('.side-backdrop') && !!document.querySelector('.cred-page')",
           "Credentials, the drawer closed")
    assert b.js("document.documentElement.scrollWidth") <= 390
    assert rect(b, ".cred-page")[0] <= 390, rect(b, ".cred-page")
    # A phone shows the list, then the detail with a back arrow.
    assert b.js("getComputedStyle(document.querySelector('.cred-main')).display") == "none"
    b.js("document.querySelector('.cred-item').click()")
    b.wait("getComputedStyle(document.querySelector('.cred-side')).display == 'none'", "the detail")
    b.js("document.querySelector('.cred-back').click()")
    b.wait("getComputedStyle(document.querySelector('.cred-main')).display == 'none'", "the list again")
    print("7 a phone: the sidebar is a drawer that closes on its own")
    b.assert_clean("8")
