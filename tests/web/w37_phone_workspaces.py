# SPDX-License-Identifier: GPL-3.0-or-later
"""One workspace at a time in the phone drawer (#99): the workspace button
shows the first workspace at first (there is no All workspaces); New host
goes into the workspace picked; picking one lists only its hosts, and the
choice outlasts a reload (an older "all" falls back to the one last used); a search
still finds hosts in every workspace; a wide window lists one workspace too."""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import Browser  # noqa: E402

DRAWER = "!document.querySelector('.sidebar').classList.contains('hidden')"
WS_NAMES = "[...document.querySelectorAll('.sidebar .ws-name')].map(n => n.textContent)"
HOSTS = "[...document.querySelectorAll('.sidebar .host-row')].map(r => r.innerText)"
LABEL = "document.querySelector('.ws-pick-name')?.textContent"


def has_host(b, name):
    return b.js(HOSTS + ".some(t => t.includes(%r))" % name)


def drawer(b):
    if not b.js(DRAWER):
        b.js("document.querySelector('.show-side').click()")
    b.wait(DRAWER + " && !!document.querySelector('.ws-pick')", "the drawer and its workspace button")


def pick(b, name):
    b.js("document.querySelector('.ws-pick').click()")
    b.wait("document.querySelectorAll('.ws-choice').length > 1", "the workspace list")
    b.js("[...document.querySelectorAll('.ws-choice')].find(c => c.innerText.trim().endsWith(%r)).click()" % name)
    b.wait(LABEL + " == %r" % name, "the workspace button showing " + name)


def search(b, text):
    b.js("(() => { const i = document.querySelector('#host-search'); i.value = %r;"
         " i.dispatchEvent(new Event('input', {bubbles: true})); })()" % text)


with Browser(390, 844, mobile=True, scale=3) as b:
    b.open()
    b.sign_in()
    drawer(b)
    assert b.js(LABEL) == "Lab", b.js(LABEL)
    assert b.js(WS_NAMES) == ["Lab"], b.js(WS_NAMES)
    print("1 the drawer shows the first workspace")

    # A second workspace, and a host made in it from the drawer's foot.
    b.js("document.querySelector('.ws-pick').click()")
    b.wait("!!document.querySelector('.ws-new')", "New workspace in the drawer's list")
    b.js("document.querySelector('.ws-new').click()")
    b.dialog("New workspace", "the new workspace dialog")
    b.js("window.__set('Name', 'Annex')")
    b.save()
    b.wait("!document.querySelector('.modal')", "the workspace made")
    drawer(b)
    b.wait(WS_NAMES + ".includes('Annex')", "the new workspace in the drawer")
    pick(b, "Annex")
    assert b.js(WS_NAMES) == ["Annex"], b.js(WS_NAMES)
    assert not has_host(b, "modern"), "Lab's hosts listed under Annex"
    choices = b.js("[...document.querySelectorAll('.ws-choice')].map(c => c.innerText.trim())")
    assert choices == [], choices
    b.js("document.querySelector('.side-foot .new-host').click()")
    b.dialog("New host", "the host editor")
    b.js("window.__set('Name', 'annex-box')")
    b.js("window.__set('Address', '127.0.0.1')")
    b.save()
    b.wait("!document.querySelector('.modal')", "the host saved")
    drawer(b)
    b.wait(HOSTS + ".some(t => t.includes('annex-box'))", "the new host under Annex")
    print("2 Annex picked: only its hosts; New host went into it")

    pick(b, "Lab")
    assert b.js(WS_NAMES) == ["Lab"], b.js(WS_NAMES)
    assert has_host(b, "modern") and not has_host(b, "annex-box"), b.js(HOSTS)
    print("3 Lab picked: Annex's host hidden")

    # A search looks across every workspace, saying where each host is.
    search(b, "annex")
    b.wait(HOSTS + ".some(t => t.includes('annex-box'))", "the search finding Annex's host")
    assert "Annex" in b.js(WS_NAMES), b.js(WS_NAMES)
    search(b, "")
    b.wait("!" + HOSTS + ".some(t => t.includes('annex-box'))", "Annex hidden again")
    print("4 a search finds hosts in every workspace")

    # The choice outlasts a reload.
    b.open()
    b.sign_in()
    drawer(b)
    b.wait(LABEL + " == 'Lab'", "Lab still chosen after a reload")
    b.wait(HOSTS + ".some(t => t.includes('modern'))", "Lab's hosts")
    assert b.js(WS_NAMES) == ["Lab"], b.js(WS_NAMES)
    assert not b.js("[...document.querySelectorAll('.ws-choice')].some(c => c.innerText.includes('All workspaces'))")
    print("5 the choice is kept after a reload")
    pick(b, "Annex")
    # A choice kept by an older version ("all") falls back to the first.
    b.js("localStorage.setItem('opnterm.drawer-workspace', 'all')")
    b.open()
    # The drawer falls back to the workspace last used (Annex, picked just
    # before), so it holds one host, not the six of Lab.
    b.sign_in(wait=False)
    b.wait("document.querySelectorAll('.host-row').length >= 1", "the host list", 60)
    b.wait("!document.querySelector('.signin-anim')", "the sign-in animation to end")
    drawer(b)
    b.wait(LABEL + " == 'Annex'", "the workspace last used after a kept 'all'")
    assert b.js(WS_NAMES) == ["Annex"], b.js(WS_NAMES)
    print("6 a kept 'all' falls back to the workspace last used")

    # A wide window lists one workspace too, and has no workspace button.
    b.call("Emulation.setDeviceMetricsOverride", width=1300, height=900, deviceScaleFactor=1, mobile=False)
    b.wait("!document.querySelector('.ws-pick') && " + WS_NAMES + ".length == 1", "one workspace on a wide window")
    assert b.js(WS_NAMES) == ["Annex"], b.js(WS_NAMES)
    print("7 a wide window lists the chosen workspace only")
    b.assert_clean("8")
