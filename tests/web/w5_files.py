# SPDX-License-Identifier: GPL-3.0-or-later
"""Files over SFTP (phase W5): browse, hidden files, new folder, upload by
drop and by picker (hashes checked on the host), replace question, rename and
a refused name, streamed and in-memory downloads (hashes checked), cancel of
a large upload, tree and breadcrumbs, a dropped connection and Reconnect,
recursive delete, and no sftp-server left once the tab is closed."""
import json
import os
import subprocess
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import OUT, Browser  # noqa: E402

F = "document.querySelector('.tabview:not(.hidden) .files-wrap')"
LIVE = "[...document.querySelectorAll('.tabview:not(.hidden) .files-wrap .transfer-rows li')]"
FILES_JS = r"""
// Deterministic bytes, and their SHA-256 in hex.
window.__bytes = (n, seed) => {
  const a = new Uint8Array(n); let x = seed >>> 0;
  for (let i = 0; i < n; i++) { x = (x * 1664525 + 1013904223) >>> 0; a[i] = x >>> 24; }
  return a;
};
window.__sha = async (buf) => [...new Uint8Array(await crypto.subtle.digest('SHA-256', buf))]
    .map(b => b.toString(16).padStart(2, '0')).join('');
const files = () => document.querySelector('.tabview:not(.hidden) .files-wrap');
window.__fbtn = (text) => {
  const b = [...files().querySelectorAll('button')].find(x => x.innerText.trim() === text);
  if (!b) throw new Error('no button ' + text);
  b.click();
};
window.__rowbtn = (name, text) => {
  const tr = [...files().querySelectorAll('.ftable tbody tr')]
      .find(r => r.querySelector('.fname').innerText.trim().endsWith(name));
  if (!tr) throw new Error('no row ' + name);
  const bs = [...tr.querySelectorAll('button')];
  const b = bs.find(x => x.innerText.trim() === text) || bs.find(x => x.innerText.trim().endsWith(name));
  if (!b) throw new Error('no ' + text + ' on ' + name);
  b.click();
};
window.__name = (value) => {
  const i = files().querySelector('form.naming input');
  i.value = value; i.dispatchEvent(new Event('input', {bubbles: true}));
  files().querySelector('form.naming').requestSubmit();
};
window.__drop = (list) => {
  const dt = new DataTransfer();
  for (const f of list) dt.items.add(f);
  const el = files().querySelector('.listing');
  el.dispatchEvent(new DragEvent('dragover', {dataTransfer: dt, bubbles: true, cancelable: true}));
  el.dispatchEvent(new DragEvent('drop', {dataTransfer: dt, bubbles: true, cancelable: true}));
};
window.__pickFiles = (list) => {
  const dt = new DataTransfer();
  for (const f of list) dt.items.add(f);
  const i = files().querySelector('input[type=file]');
  i.files = dt.files; i.dispatchEvent(new Event('change', {bubbles: true}));
};
// A save picker that keeps what is written (headless Chrome cannot answer one).
window.__saved = null;
window.__fakePicker = () => {
  window.showSaveFilePicker = async (opts) => {
    const parts = []; window.__saved = {name: opts.suggestedName, parts, closed: false};
    return { createWritable: async () => ({
      write: async (c) => { parts.push(new Uint8Array(c)); },
      close: async () => { window.__saved.closed = true; },
      abort: async () => {},
    }) };
  };
};
"""


def sh(cmd):
    """A command on the SSH fixture (its container)."""
    return subprocess.run(["docker", "exec", "opnterm-sshd-modern", "sh", "-c", cmd],
                          capture_output=True, text=True, check=False).stdout.strip()


def host_sha(path):
    return sh(f"sha256sum {path} | cut -d' ' -f1")


downloads = os.path.join(OUT, "downloads")
os.makedirs(downloads, exist_ok=True)

with Browser(1300, 900) as b:
    b.call("Browser.setDownloadBehavior", behavior="allow", downloadPath=downloads)
    b.call("Page.addScriptToEvaluateOnNewDocument", source=FILES_JS)
    b.open()
    b.sign_in()
    sh("rm -rf /home/opnterm/w5 /home/opnterm/.w5-hidden; touch /home/opnterm/.w5-hidden")
    print("1 signed in")

    def menu_items(name):
        b.js("window.__context(window.__row(%s))" % json.dumps(name))
        items = b.wait("[...document.querySelectorAll('.menu .menu-item')].map(x => x.innerText)", "the menu")
        b.js("document.querySelector('.menu-backdrop').click()")
        return items
    path = lambda: b.js(F + ".querySelector('.path input').value")
    names = lambda: b.js("[...(" + F + "?.querySelectorAll('.ftable tbody .fname') || [])]"
                         ".map(x => { const c = x.cloneNode(true); c.querySelector('.ficon')?.remove(); return c.textContent.trim(); })")

    def wait_row(name, what, present=True):
        cond = "[..." + F + ".querySelectorAll('.ftable tbody .fname')].some(x => x.innerText.trim().endsWith(%s))" % json.dumps(name)
        b.wait(cond if present else "!(" + cond + ")", what, 20)

    def transfers_done(what, timeout=60):
        b.wait("(() => { const r = " + LIVE + "; return r.length > 0 && r.every(l => !l.querySelector('button')); })()",
               what, timeout)

    assert "Open files" not in menu_items("telnet-direct"), "Files offered for a Telnet host"
    assert not b.js("!!window.__row('telnet-direct').querySelector('.files-btn')"), "a files button on a Telnet host"
    assert "Open files" in menu_items("modern")
    b.js("window.__row('modern').querySelector('.files-btn').click()")
    b.wait("document.querySelector('.dialog')?.innerText.includes('First connection')", "the host key question")
    b.click(".dialog button", "Trust and connect")
    b.wait("!!" + F + "?.querySelector('.ftable')", "the listing", 30)
    assert path() == "/home/opnterm", path()
    assert ".w5-hidden" not in names()
    b.js(F + ".querySelector('label.check input').click()")
    wait_row(".w5-hidden", "hidden files shown")
    print("2 Files only for SSH; host key asked; home listed; hidden files on request")

    b.js("window.__fbtn('New folder')")
    b.wait("!!" + F + ".querySelector('form.naming')", "the name form")
    b.js("window.__name('w5')")
    wait_row("w5", "the new folder")
    assert sh("test -d /home/opnterm/w5 && echo yes") == "yes"
    b.js("window.__rowbtn('w5', 'w5')")
    b.wait(F + ".querySelector('.path input').value == '/home/opnterm/w5'", "inside w5")
    print("3 new folder made and opened")

    b.js("window.__drop([new File(['hello from the browser\\n'], 'hello.txt'), new File([window.__bytes(1000, 7)], 'small.bin')])")
    transfers_done("the dropped uploads")
    wait_row("small.bin", "the dropped files")
    assert sh("cat /home/opnterm/w5/hello.txt") == "hello from the browser"
    sha = b.js("window.__sha(window.__bytes(3 * 1024 * 1024 + 17, 42))", await_promise=True)
    b.js("window.__pickFiles([new File([window.__bytes(3 * 1024 * 1024 + 17, 42)], 'big.bin')])")
    transfers_done("the picked upload", 120)
    assert host_sha("/home/opnterm/w5/big.bin") == sha, "the uploaded file differs"
    print("4 uploads by drop and by picker; the 3 MiB file matches on the host")

    b.js("window.__asked = []; window.__drop([new File(['replaced\\n'], 'hello.txt')])")
    transfers_done("the replacing upload")
    time.sleep(0.5)
    assert b.js("window.__asked.length") == 1 and sh("cat /home/opnterm/w5/hello.txt") == "replaced"
    print("5 asked before replacing a file")

    b.js("window.__rowbtn('hello.txt', 'Rename')")
    b.wait("!!" + F + ".querySelector('form.naming')", "the rename form")
    b.js("window.__name('greeting.txt')")
    wait_row("greeting.txt", "renamed")
    assert "greeting.txt" in sh("ls /home/opnterm/w5")
    b.js("window.__rowbtn('greeting.txt', 'Rename')")
    b.js("window.__name('a/b')")
    b.wait("!!" + F + ".querySelector('.err')", "the bad-name error")
    b.js("[..." + F + ".querySelectorAll('form.naming button')].find(x => x.innerText == 'Cancel').click()")
    print("6 renamed; a name with a slash refused")

    b.js("window.__fakePicker()")
    b.js("window.__rowbtn('big.bin', 'Download')")
    b.wait("window.__saved?.closed", "the streamed download", 60)
    got = b.js("""(async () => { const p = window.__saved.parts; let n = 0; for (const c of p) n += c.length;
        const all = new Uint8Array(n); let o = 0; for (const c of p) { all.set(c, o); o += c.length; }
        return await window.__sha(all); })()""", await_promise=True)
    assert got == sha, "the streamed download differs"
    b.js("delete window.showSaveFilePicker")
    b.js("window.__rowbtn('small.bin', 'Download')")
    saved = os.path.join(downloads, "small.bin")
    for _ in range(100):
        if os.path.exists(saved) and os.path.getsize(saved) == 1000:
            break
        time.sleep(0.2)
    local = subprocess.run(["sha256sum", saved], capture_output=True, text=True, check=True).stdout.split()[0]
    assert local == host_sha("/home/opnterm/w5/small.bin"), "the in-memory download differs"
    print("7 downloads, streamed and in memory, match the host")

    b.js("window.__pickFiles([new File([window.__bytes(48 * 1024 * 1024, 9)], 'huge.bin')])")
    b.wait(LIVE + ".some(l => l.innerText.includes('huge.bin') && /MB of/.test(l.innerText))", "the large upload running", 30)
    b.js(LIVE + ".find(l => l.innerText.includes('huge.bin')).querySelector('button').click()")
    b.wait(LIVE + ".some(l => l.innerText.includes('huge.bin') && l.innerText.includes('Cancelled'))", "cancelled", 30)
    time.sleep(0.5)
    assert "huge.bin" not in sh("ls /home/opnterm/w5"), "the partial upload was left"
    b.js("window.__fbtn('Clear finished')")
    print("8 a cancelled upload leaves nothing behind")

    b.js("[..." + F + ".querySelectorAll('.crumbs button')].find(x => x.innerText == 'home').click()")
    b.wait(F + ".querySelector('.path input').value == '/home'", "the /home crumb")
    b.js("window.__fbtn('←')")
    b.wait(F + ".querySelector('.path input').value == '/home/opnterm/w5'", "back")
    print("9 breadcrumbs and Back")

    sh("pkill -u opnterm sftp-server; pkill -u opnterm sshd")
    time.sleep(1)
    b.js("window.__fbtn('Refresh')")
    b.wait("!!" + F + ".querySelector('.term-bar')", "the disconnected bar", 30)
    b.js("[..." + F + ".querySelectorAll('.term-bar button')].find(x => x.innerText == 'Reconnect').click()")
    b.wait("!" + F + ".querySelector('.term-bar') && " + F + ".querySelector('.path input')?.value == '/home/opnterm/w5'",
           "reconnected to the same folder", 30)
    print("10 a dropped connection; Reconnect returns to the folder")
    b.shot("w5-files.png")

    b.js("window.__fbtn('↑')")
    b.wait(F + ".querySelector('.path input').value == '/home/opnterm'", "up")
    b.js("window.__asked = []; window.__rowbtn('w5', 'Delete')")
    wait_row("w5", "deleted", present=False)
    assert b.js("window.__asked.length") == 1 and sh("test -e /home/opnterm/w5 || echo gone") == "gone"
    print("11 deleted the folder and everything in it, after asking")

    b.js("document.querySelector('.page-tab').click()")
    b.wait("document.querySelector('.sessions').classList.contains('hidden')", "the page")
    b.js("document.querySelector('.tab-close').click()")
    time.sleep(1)
    assert sh("pgrep -u opnterm sftp-server | wc -l") == "0", "sftp-server still running"
    print("12 closing the tab ends the SFTP session")
    b.assert_clean("13")
