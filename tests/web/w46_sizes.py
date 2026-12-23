# SPDX-License-Identifier: GPL-3.0-or-later
"""What fits: terminal lines as high as the desktop's at every font size
(#149), and Files in half a window, where the names stay (#148)."""
import json
import os
import subprocess
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import VISIBLE, Browser  # noqa: E402

FILES = "[...document.querySelectorAll('.tabview:not(.hidden) .files-wrap')]"
# The list's columns that show, and how wide each is.
COLS = ("Object.fromEntries([...(%s)[0].querySelectorAll('.ftable th')].map("
        "h => [h.innerText.trim() || 'tick', Math.round(h.getBoundingClientRect().width)])"
        ".filter(c => c[1] > 0))") % FILES
SIDE = "(" + FILES + ")[0].querySelector('.local-pane')?.offsetWidth > 0"
TREE = "(" + FILES + ")[0].querySelector('.tree')?.offsetWidth > 0"
LINE = "((" + VISIBLE + ")[0]?.querySelector('.xterm-rows > div')?.getBoundingClientRect().height ?? 0)"



def on_host(cmd):
    subprocess.run(["docker", "exec", "-u", "opnterm", "opnterm-sshd-modern", "sh", "-c",
                    "cd /home/opnterm; " + cmd], check=True)


with Browser(1280, 800) as b:
    b.open()
    b.sign_in()
    b.js("window.__row('modern').querySelector('.term-btn').click()")
    b.wait("document.querySelector('.dialog')?.innerText.includes('First connection')", "the host key question", 45)
    b.click(".dialog button", "Trust and connect")
    b.wait("window.__screen(0).includes('$')", "the prompt", 45)
    seen = {}
    for size in ("", "10", "11", "15", "18", "24"):
        b.open_settings("Appearance")
        offered = b.js("[...document.querySelector('#terminal-size').options].map(o => o.value)")
        if size not in offered:
            b.close_settings()
            continue
        b.js("(() => { const s = document.querySelector('#terminal-size'); s.value = '%s';"
             " s.dispatchEvent(new Event('change', {bubbles: true})); })()" % size)
        b.close_settings()
        b.js("document.querySelector('.tab:not(.page-tab) .tab-name').click()")
        want = int(float(size or 13) * 1.65 + 0.5)  # as the apps round
        b.wait("Math.abs(%s - %d) < 0.6" % (LINE, want), "lines of %d px at size %s" % (want, size or 13), 10)
        seen[size or "13"] = b.js(LINE)
    assert len(seen) >= 3, seen
    b.open_settings("Appearance")
    b.js("(() => { const s = document.querySelector('#terminal-size'); s.value = '';"
         " s.dispatchEvent(new Event('change', {bubbles: true})); })()")
    b.close_settings()
    print("1 terminal lines as high as the desktop's:", seen)

    # The host's home folder is empty on a fresh fixture: one file to list.
    on_host("echo listed > w46-listed.txt")
    # Files in the whole window: both sides, the tree, every column.
    b.row_menu("modern", "Open files")
    b.wait("(%s).length == 1 && !!(%s)[0].querySelector('.ftable tbody tr')" % (FILES, FILES), "the listing", 45)
    assert b.js(SIDE) and b.js(TREE), "the wide window lost a side"
    # Half of it.
    b.call("Input.dispatchKeyEvent", type="keyDown", key="D", code="KeyD", windowsVirtualKeyCode=68, modifiers=10)
    b.call("Input.dispatchKeyEvent", type="keyUp", key="D", code="KeyD", windowsVirtualKeyCode=68, modifiers=10)
    b.wait("(%s).length == 2 && (%s).every(f => f.querySelector('.ftable tbody tr'))" % (FILES, FILES),
           "Files in both halves", 45)
    b.wait("!(%s) && !(%s)" % (SIDE, TREE), "Server only, the tree closed")
    cols = b.js(COLS)
    assert cols.get("Name", 0) >= 140, cols
    fill = b.js("(() => { const f = (%s)[0]; return [f.offsetWidth, f.parentElement.clientWidth]; })()" % FILES)
    assert fill[0] >= fill[1] - 2, "Files does not fill its pane: %s of %s px" % tuple(fill)
    path = b.js("(%s)[0].querySelector('.crumbs').offsetWidth" % FILES)
    assert path >= 200, "the path is squeezed to %s px" % path
    b.shot("w46-files-half.png")
    # The tree opens when asked for, and the names still show.
    b.js("(%s)[0].querySelector('.tree-toggle').click()" % FILES)
    b.wait(TREE, "the tree")
    cols = b.js(COLS)
    assert cols.get("Name", 0) >= 120 and "Modified" not in cols, cols
    b.shot("w46-files-half-tree.png")
    b.js("(%s)[0].querySelector('.tree-toggle').click()" % FILES)
    print("2 Files in half a window:", cols)

    # The other half closed: everything is back, the choice was kept.
    b.js("[...document.querySelectorAll('.pane-card .tab-close')].pop().click()")
    b.wait("(%s).length == 1" % FILES, "one half")
    b.wait("(%s) && (%s)" % (SIDE, TREE), "both sides again")
    cols = b.js(COLS)
    assert set(cols) >= {"Name", "Size", "Modified"}, cols
    print("3 the whole window again:", cols)
    on_host("rm -f w46-listed.txt")
    b.assert_clean("4")
