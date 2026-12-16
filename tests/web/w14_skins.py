# SPDX-License-Identifier: GPL-3.0-or-later
"""Skins as in the apps (0.4.1, part 6): the sign-in and lock screens in the
app's unlock-dialog look (a 440 px panel centred on the skin's background,
the actions in its footer); the skin's variants on the page (tab shape,
buttons, section headers, title, status dots, window and terminal frames)
as `data-*` attributes with their CSS; its fonts (served, and loaded only
for the skins that use them) and interface size; and its wording (Cursed
says "Summon host"), which Plain wording in Settings turns off."""
import json
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import PASSWORD, Browser  # noqa: E402

ROOT = "document.documentElement"
PANEL = "document.querySelector('.screen-panel')"


def attrs(b):
    return b.js("Object.fromEntries([...%s.attributes].filter(a => a.name.startsWith('data-'))"
                ".map(a => [a.name.slice(5), a.value]))" % ROOT)


def style(b, sel, prop, pseudo=None):
    p = json.dumps(pseudo) if pseudo else "null"
    return b.js("getComputedStyle(document.querySelector(%s), %s).getPropertyValue(%s)"
                % (json.dumps(sel), p, json.dumps(prop)))


def brand_style(b, prop, pseudo):
    """The skin's style for the app's name (`.brand`). A wide window has no
    app name on screen (the drawer's title is phone-only), so this asks for
    a probe element placed in the window, where the skin's rules reach it."""
    return b.js("""(() => { const e = document.createElement('span'); e.className = 'brand';
        document.querySelector('.window').appendChild(e);
        const v = getComputedStyle(e, %s).getPropertyValue(%s); e.remove(); return v; })()"""
                % (json.dumps(pseudo), json.dumps(prop)))


def font_ready(b, family):
    """Waits for a face of `family` to be loaded: the page asked for it."""
    b.wait("[...document.fonts].some(f => f.family.replace(/\"/g, '') == %s && f.status == 'loaded')"
           % json.dumps(family), "the font " + family)


def panel_look(b, what):
    # The panel grows as its fonts and footer settle: measure once the
    # footer's bottom has reached the panel's.
    b.wait("document.fonts.status == 'loaded' && (() => { const p = " + PANEL + ","
           " f = p?.querySelector('.screen-foot'); return !!f && Math.abs("
           "f.getBoundingClientRect().bottom - p.getBoundingClientRect().bottom) < 2; })()",
           what + ": the footer at the panel's bottom")
    r = b.js(PANEL + ".getBoundingClientRect().toJSON()")
    vw, vh = b.js("[innerWidth, innerHeight]")
    assert r["width"] == 440, (what, r)
    assert abs(r["x"] + r["width"] / 2 - vw / 2) < 2, (what, r)
    # Centred: the brand above and the note below share the rest.
    assert r["y"] > 60 and r["y"] + r["height"] < vh, (what, r)
    assert style(b, ".screen-panel", "border-radius") == "14px"
    foot = b.js("(() => { const f = document.querySelector('.screen-panel .screen-foot');"
                " return [getComputedStyle(f).borderTopStyle, f.querySelector('button[type=submit]')"
                "?.classList.contains('primary'), f.getBoundingClientRect().bottom]; })()")
    assert foot[0] == "solid" and foot[1], (what, foot)
    assert abs(foot[2] - (r["y"] + r["height"])) < 2, (what, foot, r)


with Browser(1300, 860) as b:
    b.open()
    b.wait(PANEL + "?.querySelector('h1')?.innerText == 'Sign in'", "the sign-in screen")
    panel_look(b, "sign in")
    assert b.js("[...document.querySelectorAll('.screen-foot button')].map(x => x.innerText.trim())")[0] \
        == "Forgot master password?"
    b.shot("w14-1-signin.png")
    print("1 sign in: the app's unlock-dialog panel, centred, the actions in the footer")

    b.sign_in()
    a = attrs(b)
    assert a["tab"] == "rect" and a["button"] == "flat" and a["section"] == "label", a
    # A plain skin asks for none of the decorated skins' fonts.
    loaded = b.js("[...document.fonts].filter(f => f.status == 'loaded').map(f => f.family.replace(/\"/g, ''))")
    assert not {"Cinzel", "Crimson Pro", "Grenze Gotisch"} & set(loaded), loaded
    print("2 the default skin: plain variants, no decorated fonts loaded", sorted(set(loaded)))

    # Steampunk.
    b.skin("steampunk")
    a = attrs(b)
    assert a == {"tab": "tag", "status": "instruments", "button": "pill", "section": "plaque",
                 "frame": "brass", "title": "nameplate", "dot": "bulb", "term-frame": "porthole",
                 "card": "index_card"}, a
    # The workspace names (Cinzel) are in the host drawer, which a wide
    # window keeps closed: a hidden element loads no font.
    b.open_drawer()
    font_ready(b, "Crimson Pro")
    font_ready(b, "Cinzel")
    assert style(b, "body", "font-family").replace('"', '').startswith("Crimson Pro")
    assert style(b, ".ws-name", "font-family").replace('"', '').startswith("Cinzel")
    assert "linear-gradient" in style(b, ".ws-name", "background-image")
    assert style(b, ".tabstrip .tab", "border-top-left-radius") == "9px"
    assert brand_style(b, "content", "::before") == '"⚙"'
    assert style(b, ".window", "border-top-width") == "3px"
    # The skin's own size (14 pt) is the default.
    z = float(b.js("%s.style.getPropertyValue('--z')" % ROOT))
    assert abs(z - 14 / 13) < 0.001, z
    b.open_settings("Appearance")
    first = b.js("document.querySelector('#ui-size option').innerText")
    assert first == "Default (14 pt)", first
    b.close_settings()
    b.shot("w14-2-steampunk.png")
    print("3 Steampunk: tag tabs, brass plaques and nameplate, Crimson Pro and Cinzel, 14 pt")

    # A terminal in its porthole, in Courier Prime.
    b.js("window.__row('modern').querySelector('.term-btn').click()")
    b.wait("document.querySelector('.dialog')?.innerText.includes('First connection')", "the host key")
    b.click(".dialog button", "Trust and connect")
    b.wait("window.__screen(0).includes('$')", "the prompt", 30)
    font_ready(b, "Courier Prime")
    assert style(b, ".tabview:not(.hidden) .term-wrap", "margin-top") == "10px"
    assert "linear-gradient" in style(b, ".tabview:not(.hidden) .term-wrap", "background-image")
    # The rows inside the frame (xterm.js sizes them from the terminal's
    # box); its screen reaches into the padding on the right for the
    # scrollbar, as on every skin.
    inside = "(() => { const t = document.querySelector('.tabview:not(.hidden) .term').getBoundingClientRect();" \
        " const w = document.querySelector('.tabview:not(.hidden) .term-wrap').getBoundingClientRect();" \
        " const x = document.querySelector('.tabview:not(.hidden) .xterm-screen').getBoundingClientRect();" \
        " return x.bottom <= t.bottom && x.right <= w.right; })()"
    b.wait(inside, "the terminal inside its frame")
    assert "linear-gradient" in style(b, ".tab.current .dot", "background-image")
    b.shot("w14-3-porthole.png")
    print("4 the terminal in a brass porthole; the tab's dot a bulb; Courier Prime loaded")

    # Cursed: its wording, and Plain wording.
    b.skin("cursed")
    a = attrs(b)
    assert (a["tab"], a["button"], a["section"], a["dot"], a["term-frame"]) == \
        ("arched", "seal", "blackletter", "candle", "mirror"), a
    b.open_drawer()
    font_ready(b, "Grenze Gotisch")
    assert style(b, ".tabstrip .tab", "border-top-left-radius") == "16px"
    assert style(b, ".ws-head", "font-family").replace('"', '').startswith("Grenze Gotisch")
    assert style(b, ".tab.current .dot", "height") == "11px"
    b.open_drawer()
    new_host = "document.querySelector('.side-foot .new-host').innerText.trim()"
    search = "document.querySelector('#host-search').placeholder"
    b.wait(new_host + " == '+ Summon host'", "Cursed's New host")
    assert b.js(search).startswith("Seek a host…"), b.js(search)
    b.shot("w14-4-cursed.png")
    b.open_settings("General")
    b.js("document.querySelector('#plain-wording').click()")
    b.wait(new_host + " == '+ New host'", "plain wording")
    assert b.js(search).startswith("Search hosts"), b.js(search)
    b.js("document.querySelector('#plain-wording').click()")
    b.wait(new_host + " == '+ Summon host'", "the skin's wording again")
    b.close_settings()
    print("5 Cursed: arched tabs, blackletter, candles; Summon host, Seek a host; Plain wording")

    # The lock screen, in the skin.
    b.settings("Lock")
    b.wait(PANEL + "?.querySelector('h1')?.innerText == 'Locked'", "the locked screen")
    panel_look(b, "locked")
    words = b.js("document.querySelector('.locked-words').innerText")
    assert words.startswith("Sealed in wax"), words
    assert b.js("document.querySelector('.screen-panel button[type=submit]').innerText.trim()") == "Unlock"
    assert "linear-gradient" in style(b, ".screen-panel button[type=submit]", "background-image")
    assert style(b, ".screen-panel button[type=submit]", "border-top-left-radius") == "999px"
    b.shot("w14-5-locked.png")
    b.js("document.querySelector('input[type=password]').value = %s;"
         " document.querySelector('form button[type=submit]').click()" % json.dumps(PASSWORD))
    b.wait("document.querySelectorAll('.host-row').length >= 6", "the hosts after unlocking", 60)
    b.wait("!document.querySelector('.signin-anim')", "the animation to end")
    print("6 locked: the panel on Cursed's background, its words and wax-seal Unlock")

    # Copper: the connector finger and the silkscreened title.
    b.skin("copper")
    assert attrs(b)["tab"] == "connector"
    assert "linear-gradient" in style(b, ".tab.current", "background-image")
    after = brand_style(b, "content", "::after")
    assert "COPPER" in after, after
    b.shot("w14-6-copper.png")
    print("7 Copper: a gold connector tab, the silkscreened title", after)

    # The lock closed the terminal: open one again for the default skin's frame.
    b.js("window.__row('modern').querySelector('.term-btn').click()")
    b.wait("window.__screen(0).includes('$')", "the prompt again", 30)
    b.skin("default-dark")
    assert attrs(b)["tab"] == "rect"
    assert style(b, ".tabview:not(.hidden) .term-wrap", "margin-top") == "0px"
    b.assert_clean("8")
print("w14_skins passed")
