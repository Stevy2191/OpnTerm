# SPDX-License-Identifier: GPL-3.0-or-later
"""The page's menu: a name on every item, each page with one click, icons
only when asked for (kept in the browser), the account menu, the host drawer
pinned beside the page, and the same pages as tiles on a phone."""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import ACCOUNT_BUTTON, Browser  # noqa: E402

SHOWN = "!document.querySelector('.sidebar').classList.contains('hidden')"
# Server only shows where the server offers something.
PAGES = {"dashboard": "Dashboard", "scripts": "Scripts", "runs": "Runs", "discovery": "Discovery",
         "credentials": "Credentials", "settings": "Settings"}


def nav(b, key):
    b.js("document.querySelector('[data-nav=%s]').click()" % key)


def width(b, sel):
    return b.js("Math.round(document.querySelector('%s').getBoundingClientRect().width)" % sel)


def visit_all(b):
    for key, title in PAGES.items():
        nav(b, key)
        b.wait("document.querySelector('.statusbar .status-item')?.innerText == '%s'" % title, title)
        assert b.js("!document.querySelector('.menu')"), key + " opened a menu"
        current = b.js("[...document.querySelectorAll('[data-nav].current')].map(x => x.dataset.nav)")
        assert current == [key], (key, current)


with Browser(1400, 860) as b:
    b.open()
    b.sign_in()
    names = b.js("[...document.querySelectorAll('.rail .rail-label')].map(x => x.innerText)")
    assert [n for n in names if n != "Server"] == [
        "Hosts", "Dashboard", "Scripts", "Runs", "Discovery", "Credentials", "Settings", "Collapse"], names
    visit_all(b)
    print("1 a name on every item; each page opens with one click and is marked")

    # Icons only, kept over a reload.
    b.js("document.querySelector('.rail-names').click()")
    b.wait("Math.round(document.querySelector('.rail').getBoundingClientRect().width) == 52", "icons only")
    assert b.js("getComputedStyle(document.querySelector('.rail-label')).display") == "none"
    assert b.js("document.querySelector('[data-nav=scripts]').getAttribute('aria-label')") == "Scripts"
    b.shot("w52-1-icons.png")
    b.open()
    b.sign_in()
    assert width(b, ".rail") == 52, width(b, ".rail")
    b.js("document.querySelector('.rail-names').click()")
    b.wait("Math.round(document.querySelector('.rail').getBoundingClientRect().width) == 168", "the names again")
    print("2 icons only, and back; kept over a reload")

    # Pinned: beside the page, and open after a page, a click and a reload.
    main = width(b, ".main")
    b.open_drawer()
    b.js("document.querySelector('.drawer-pin').click()")
    b.wait("Math.round(document.querySelector('.main').getBoundingClientRect().width) == %d" % (main - 280),
           "the page beside the drawer")
    visit_all(b)
    b.js("document.querySelector('.tabrow').dispatchEvent(new MouseEvent('mousedown', {bubbles: true}))")
    assert b.js(SHOWN), "a pinned drawer closed by a click"
    b.shot("w52-2-pinned.png")
    b.open()
    b.sign_in()
    b.wait(SHOWN, "the pinned drawer after a reload")
    b.js("document.querySelector('.drawer-close').click()")
    b.wait("!(" + SHOWN + ")", "the drawer's close button")
    b.open_drawer()
    b.js("document.querySelector('.drawer-pin').click()")
    assert b.js(SHOWN), "unpinning closed the drawer"
    nav(b, "dashboard")
    b.wait("!(" + SHOWN + ")", "an unpinned drawer to close")
    print("3 the pinned drawer")

    # The account menu says who is signed in and leads to an admin's pages.
    b.js(ACCOUNT_BUTTON + ".click()")
    b.wait("document.querySelector('.menu .menu-head')?.innerText.length > 0", "who is signed in")
    b.shot("w52-3-account.png")
    b.js("window.__item('Users & invites\u2026')")
    b.wait("document.querySelector('.settings-heading')?.innerText.trim() == 'Users & invites'", "Users & invites")
    b.assert_clean("4 the account menu")

with Browser(390, 844, mobile=True, scale=2) as b:
    b.open()
    b.sign_in()
    b.open_drawer()
    b.shot("w52-4-phone.png")
    for key, title in PAGES.items():
        b.open_drawer()
        nav(b, key)
        b.wait("!(" + SHOWN + ")", "the drawer to close")
        b.wait("document.querySelector('.statusbar .status-item')?.innerText == '%s'" % title, title)
    b.assert_clean("5 a phone's tiles")
