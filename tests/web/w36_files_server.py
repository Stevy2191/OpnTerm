# SPDX-License-Identifier: GPL-3.0-or-later
"""Compress and Extract in a Files tab that runs on the server (server
sessions): the command runs in the background on the host and the page asks
about it until it ends; a name already there is refused and the name form
stays open; the extracted folder is selected."""
import json
import os
import subprocess
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import Browser  # noqa: E402

F = "document.querySelector('.tabview:not(.hidden) .files-wrap')"
JS = r"""
const files = () => document.querySelector('.tabview:not(.hidden) .files-wrap');
const tick = () => new Promise(r => setTimeout(r, 50));
window.__rowbtn = async (name, text) => {
  const tr = [...files().querySelectorAll('.ftable tbody tr')]
      .find(r => r.querySelector('.fname').innerText.trim().endsWith(name));
  if (!tr) throw new Error('no row ' + name);
  const r = tr.getBoundingClientRect();
  tr.dispatchEvent(new MouseEvent('contextmenu',
      {bubbles: true, cancelable: true, clientX: r.left + 20, clientY: r.top + 10}));
  for (let i = 0; i < 40 && !document.querySelector('.file-menu'); i++) await tick();
  const item = [...document.querySelectorAll('.file-menu .menu-item')]
      .find(x => x.innerText.trim().replace('…', '') === text);
  if (!item) throw new Error('no menu item ' + text);
  item.click();
};
window.__name = (value) => {
  const i = files().querySelector('form.naming input');
  i.value = value; i.dispatchEvent(new Event('input', {bubbles: true}));
  files().querySelector('form.naming').requestSubmit();
};
"""


def sh(cmd):
    """A command on the SSH fixture (its container)."""
    return subprocess.run(["docker", "exec", "opnterm-sshd-modern", "sh", "-c", cmd],
                          capture_output=True, text=True, check=False).stdout.strip()


with Browser(1300, 900) as b:
    b.call("Page.addScriptToEvaluateOnNewDocument", source=JS)
    b.open()
    b.sign_in()
    sh("rm -rf /home/opnterm/w36; mkdir -p /home/opnterm/w36/docs && echo one > /home/opnterm/w36/docs/a.txt && chown -R opnterm /home/opnterm/w36")
    print("1 signed in")

    b.js("window.__row('modern').querySelector('.files-btn').click()")
    b.wait("document.querySelector('.dialog')?.innerText.includes('First connection') || !!" + F
           + "?.querySelector('.ftable')", "the host key or the listing", 45)
    if b.js("!!document.querySelector('.dialog')"):
        b.click(".dialog button", "Trust and connect")
    b.wait(F + "?.querySelector('.files-nav')?.dataset.path == '/home/opnterm'", "the home folder", 45)
    # The title bar's Server button counts it.
    b.wait("document.querySelector('.server-toggle .server-count')?.innerText.trim() == '1'",
           "the Files session on the server", 45)
    b.js("[..." + F + ".querySelectorAll('.ftable tbody tr')].find(r => r.innerText.includes('w36'))"
         ".dispatchEvent(new MouseEvent('dblclick', {bubbles: true}))")
    b.wait(F + ".querySelector('.files-nav').dataset.path == '/home/opnterm/w36'", "inside w36")
    print("2 Files runs on the server")

    names = lambda: b.js("[..." + F + ".querySelectorAll('.ftable tbody .fname')].map(x => x.innerText.trim())")

    def wait_row(name, what):
        b.wait("[..." + F + ".querySelectorAll('.ftable tbody .fname')].some(x => x.innerText.trim().endsWith(%s))"
               % json.dumps(name), what, 30)

    def rowbtn(name, text):
        b.js("window.__rowbtn(%s, %s)" % (json.dumps(name), json.dumps(text)), await_promise=True)

    rowbtn("docs", "Compress")
    b.wait("!!" + F + ".querySelector('form.naming select.archive-format')", "the compress form")
    assert b.js(F + ".querySelector('form.naming input').value") == "docs.zip"
    b.js("(() => { const s = " + F + ".querySelector('select.archive-format'); s.value = '1';"
         " s.dispatchEvent(new Event('change', {bubbles: true})); })()")
    b.js("window.__name('docs.tar.gz')")
    wait_row("docs.tar.gz", "the archive")
    assert "docs/a.txt" in sh("tar -tzf /home/opnterm/w36/docs.tar.gz")
    print("3 compressed on the server")

    rowbtn("docs", "Compress")
    b.wait("!!" + F + ".querySelector('form.naming select.archive-format')", "the compress form again")
    b.js("window.__name('docs.tar.gz')")
    b.wait("(" + F + ".querySelector('.err')?.innerText || '').includes('already there')", "already there", 30)
    assert b.js("!!" + F + ".querySelector('form.naming')"), "the name form closed"
    b.js("[..." + F + ".querySelectorAll('form.naming button')].find(x => x.innerText == 'Cancel').click()")
    print("4 a name already there is refused")

    sh("mv /home/opnterm/w36/docs /home/opnterm/w36/orig")
    b.js(F + ".querySelector('.nav-refresh').click()")
    b.wait("!" + "[..." + F + ".querySelectorAll('.ftable tbody .fname')].some(x => x.innerText.trim() == 'docs')",
           "docs moved away")
    rowbtn("docs.tar.gz", "Extract to “docs”")
    wait_row("docs", "the extracted folder")
    assert sh("cat /home/opnterm/w36/docs/docs/a.txt") == "one", sh("find /home/opnterm/w36")
    assert b.js(F + ".querySelector('.ftable tbody tr.selected .fname')?.innerText.trim().endsWith('docs')"), \
        "the extracted folder selected"
    sh("echo x > /home/opnterm/w36/old.rar")
    b.js(F + ".querySelector('.nav-refresh').click()")
    wait_row("old.rar", "the .rar file")
    rowbtn("old.rar", "Extract here")
    b.wait("(" + F + ".querySelector('.err')?.innerText || '').includes(\"doesn't have unrar\")", "no unrar", 30)
    print("5 extracted on the server; the folder selected; a missing tool said plainly")
    b.shot("w36-files-server.png")
    sh("rm -rf /home/opnterm/w36")

    # A change that does not reach the server: it would connect with the old
    # address, so the tab connects from here and says why.
    b.js("window.__fetch = window.fetch; window.fetch = (r, ...x) => String(r.url || r).includes('/v1/sync/items')"
         " && (r.method || x[0]?.method) == 'POST' ? Promise.reject(new TypeError('cut off')) : window.__fetch(r, ...x)")
    b.row_menu("modern", "Edit\u2026")
    b.dialog("modern", "the host editor")
    b.js("window.__set('Name', 'modern-b')")
    b.save()
    b.wait("!document.querySelector('.modal')", "the host saved")
    b.js("window.__row('modern-b').querySelector('.term-btn').click()")
    screen = "(document.querySelector('.tabview:not(.hidden) .xterm-rows')?.innerText || '').replace(/\\s+/g, ' ')"
    b.wait(screen + ".includes('$')", "a prompt", 60)
    assert "latest changes yet" in b.js(screen), b.js(screen)
    b.js("window.fetch = window.__fetch")
    print("6 a change the server does not have: connected from the page, and said so")
    b.assert_clean("7")
