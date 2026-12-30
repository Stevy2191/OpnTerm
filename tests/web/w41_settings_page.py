# SPDX-License-Identifier: GPL-3.0-or-later
"""The Settings page (page 5): search finds a row on any page, opens its page
and scrolls to it (and says "No settings match" otherwise); About's links open
in a new tab, and Report a problem and Suggest a feature carry exactly the
keys template, version, platform and app; the admin pages are searchable for
an admin."""
import json
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import Browser  # noqa: E402


def search(b, text):
    b.js("(() => { const i = document.querySelector('#settings-search'); i.value = %s;"
         " i.dispatchEvent(new Event('input', {bubbles: true})); })()" % json.dumps(text))


with Browser(1300, 900) as b:
    b.open()
    b.sign_in()
    b.open_settings("General")

    # Search: a row of another page; the hit opens its page and scrolls to the row.
    search(b, "scrollback")
    b.wait("!!document.querySelector('.settings-hit')", "a hit for scrollback")
    hits = b.js("[...document.querySelectorAll('.settings-hit .hit-label')].map(x => x.innerText)")
    assert "Scrollback" in hits, hits
    b.js("[...document.querySelectorAll('.settings-hit')]"
         ".find(h => h.querySelector('.hit-label').innerText == 'Scrollback').click()")
    b.wait("document.querySelector('.settings-heading')?.innerText == 'Terminal'", "the hit's page")
    b.wait("document.querySelector('[data-flash]')?.innerText.includes('Scrollback')", "the row scrolled to")
    assert b.js("document.querySelector('#settings-search').value") == "", "the search is cleared"
    assert b.js("!!document.querySelector('.settings-item.current')"), "the menu is back"

    # A Host defaults row opens its section.
    search(b, "tmux")
    b.wait("!!document.querySelector('.settings-hit')", "a hit for tmux")
    b.js("[...document.querySelectorAll('.settings-hit')]"
         ".find(h => h.dataset.rowKey.startsWith('host-defaults.')).click()")
    b.wait("document.querySelector('.settings-heading')?.innerText == 'Host defaults'", "Host defaults")
    b.wait("!!document.querySelector('.he-row[data-flash]')", "the Host defaults row scrolled to")

    # Defaults for one device type: saved on their own, and what they leave out
    # comes from every host's. A host gets them once it has the type.
    b.js("window.__set('Scrollback', '5000')")
    b.js("window.__pick('Defaults for', 'Linux')")
    b.wait("document.querySelector('.defaults-for .caption')?.innerText.includes('Device type is Linux')", "Linux's defaults")
    b.js("window.__tab('Terminal')")
    b.wait("window.__label('Scrollback').querySelector('input').value == ''", "no scrollback of its own")
    b.wait("window.__hrow('Scrollback').innerText.includes('From Host defaults')", "every host's scrollback")
    b.js("window.__set('Scrollback', '7000')")
    b.shot("w41-defaults-linux.png")
    b.js("window.__pick('Defaults for', 'Every host')")
    b.wait("window.__label('Scrollback').querySelector('input').value == '5000'", "every host's own, saved on leaving")
    b.js("window.__pick('Defaults for', 'Linux')")
    b.wait("window.__label('Scrollback').querySelector('input').value == '7000'", "Linux's own, saved on leaving")
    b.row_menu("modern-key", "Edit\u2026")
    b.wait("!!window.__label('Device type')?.offsetParent", "Device type on the first page")
    b.js("window.__pick('Device type', 'Linux')")
    b.wait("window.__hrow('Scrollback').innerText.includes('From device type defaults')", "the host follows its type")
    b.shot("w41-host-linux.png")
    b.cancel()
    b.wait("!document.querySelector('.modal')", "the editor closed")
    print("1b defaults for one device type")
    b.open_settings("General")

    # An admin finds the server's pages; no match says so.
    search(b, "invite")
    b.wait("[...document.querySelectorAll('.settings-hit')].some(h => h.innerText.includes('Users & invites'))",
           "Users & invites by search")
    search(b, "zzzz-nothing")
    b.wait("document.querySelector('.settings-nomatch')?.innerText == 'No settings match'", "no match")
    b.js("document.querySelector('#settings-search').dispatchEvent("
         "new KeyboardEvent('keydown', {key: 'Escape', bubbles: true, cancelable: true}))")
    b.wait("!!document.querySelector('.settings-item')", "Esc clears the search")
    print("1 search: a hit opens its page and scrolls to the row; Host defaults rows; admin pages; no match")

    # About: the links open in a new tab; the issue URL has exactly four keys.
    b.open_settings("About")
    b.wait("!!document.querySelector('#report a')", "About's cards")
    for card in ("star", "report", "feature"):
        link = b.js("(() => { const a = document.querySelector('#%s a');"
                    " return [a.href, a.target, a.rel]; })()" % card)
        assert link[1] == "_blank" and "noopener" in link[2], link
    u = b.js("(() => { const u = new URL(document.querySelector('#report a').href);"
             " return [u.origin + u.pathname, [...u.searchParams.keys()],"
             " u.searchParams.get('template'), u.searchParams.get('app'),"
             " u.searchParams.get('platform'), u.searchParams.get('version')]; })()")
    assert u[0] == "https://github.com/Stevy2191/OpnTerm/issues/new", u
    assert u[1] == ["template", "version", "platform", "app"], u
    assert u[2] == "bug.yml" and u[3] == "Web" and u[4] and u[5], u
    f = b.js("(() => { const u = new URL(document.querySelector('#feature a').href);"
             " return [[...u.searchParams.keys()], u.searchParams.get('template')]; })()")
    assert f == [["template", "version", "platform", "app"], "feature.yml"], f
    hrefs = b.js("[...document.querySelectorAll('.about-links a')].map(a => [a.target, a.rel])")
    assert hrefs and all(t == "_blank" and "noopener" in r for t, r in hrefs), hrefs
    assert b.js("document.querySelector('.about-logo').naturalWidth > 0"), "the logo"
    b.shot("w41-about.png")
    print("2 About: links in a new tab; Report a problem and Suggest a feature carry template, version, platform, app")
    b.assert_clean("3")
