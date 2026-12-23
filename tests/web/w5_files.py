# SPDX-License-Identifier: GPL-3.0-or-later
"""Files over SFTP (phase W5): browse, hidden files, new folder, upload by
drop and by picker (hashes checked on the host), replace question, rename and
a refused name, streamed and in-memory downloads (hashes checked), cancel of
a large upload, tree and breadcrumbs, a dropped connection and Reconnect,
recursive delete, Compress and Extract, and no sftp-server left once the
tab is closed."""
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
const tick = () => new Promise(r => setTimeout(r, 50));
// A row's action, as a person does it: a double click opens (`text` is the
// row's name), the right-click menu does the rest.
window.__rowbtn = async (name, text) => {
  const tr = [...files().querySelectorAll('.ftable tbody tr')]
      .find(r => r.querySelector('.fname').innerText.trim().endsWith(name));
  if (!tr) throw new Error('no row ' + name);
  if (text === name) { tr.dispatchEvent(new MouseEvent('dblclick', {bubbles: true})); return; }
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
    path = lambda: b.js(F + ".querySelector('.files-nav').dataset.path")
    names = lambda: b.js("[...(" + F + "?.querySelectorAll('.ftable tbody .fname') || [])]"
                         ".map(x => { const c = x.cloneNode(true); c.querySelector('.ficon')?.remove(); return c.textContent.trim(); })")

    def rowbtn(name, text):
        b.js("window.__rowbtn(%s, %s)" % (json.dumps(name), json.dumps(text)), await_promise=True)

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
    # The path box fills in once the home folder is known (a slow runner
    # can show the table first).
    b.wait(F + "?.querySelector('.files-nav')?.dataset.path == '/home/opnterm'", "the home folder", 30)
    assert ".w5-hidden" not in names()
    b.js(F + ".querySelector('label.check input').click()")
    wait_row(".w5-hidden", "hidden files shown")
    print("2 Files only for SSH; host key asked; home listed; hidden files on request")

    b.js("window.__fbtn('New folder')")
    b.wait("!!" + F + ".querySelector('form.naming')", "the name form")
    b.js("window.__name('w5')")
    wait_row("w5", "the new folder")
    assert sh("test -d /home/opnterm/w5 && echo yes") == "yes"
    rowbtn('w5', 'w5')
    b.wait(F + ".querySelector('.files-nav').dataset.path == '/home/opnterm/w5'", "inside w5")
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

    rowbtn('hello.txt', 'Rename')
    b.wait("!!" + F + ".querySelector('form.naming')", "the rename form")
    b.js("window.__name('greeting.txt')")
    wait_row("greeting.txt", "renamed")
    assert "greeting.txt" in sh("ls /home/opnterm/w5")
    # The toolbar's Rename works on the selected row.
    assert b.js(F + ".querySelector('.files-tools button:nth-of-type(4)').disabled"), "Rename with nothing selected"
    b.js("[..." + F + ".querySelectorAll('.ftable tbody tr')].find(r => r.innerText.includes('greeting.txt')).click()")
    b.wait("[..." + F + ".querySelectorAll('.files-tools button')].find(x => x.innerText == 'Rename')?.disabled === false",
           "Rename for the selected row")
    b.js("window.__fbtn('Rename')")
    b.js("window.__name('a/b')")
    b.wait("!!" + F + ".querySelector('.err')", "the bad-name error")
    b.js("[..." + F + ".querySelectorAll('form.naming button')].find(x => x.innerText == 'Cancel').click()")
    print("6 renamed; a name with a slash refused")

    b.js("window.__fakePicker()")
    rowbtn('big.bin', 'Download')
    b.wait("window.__saved?.closed", "the streamed download", 60)
    got = b.js("""(async () => { const p = window.__saved.parts; let n = 0; for (const c of p) n += c.length;
        const all = new Uint8Array(n); let o = 0; for (const c of p) { all.set(c, o); o += c.length; }
        return await window.__sha(all); })()""", await_promise=True)
    assert got == sha, "the streamed download differs"
    b.js("delete window.showSaveFilePicker")
    rowbtn('small.bin', 'Download')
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

    b.js("[..." + F + ".querySelectorAll('.crumbs .crumb')].find(x => x.innerText == 'home').click()")
    b.wait(F + ".querySelector('.files-nav').dataset.path == '/home'", "the /home crumb")
    b.js(F + ".querySelector('.nav-back').click()")
    b.wait(F + ".querySelector('.files-nav').dataset.path == '/home/opnterm/w5'", "back")
    print("9 breadcrumbs and Back")

    # Compress and Extract (run with the host's zip, tar and unzip).
    def compress(item, name, fmt=None):
        rowbtn(item, 'Compress')
        b.wait("!!" + F + ".querySelector('form.naming select.archive-format')", "the compress form")
        if fmt is not None:
            b.js("(() => { const s = " + F + ".querySelector('select.archive-format'); s.value = '%d';"
                 " s.dispatchEvent(new Event('change', {bubbles: true})); })()" % fmt)
        b.js("window.__name(%s)" % json.dumps(name))

    rowbtn('greeting.txt', 'Compress')
    b.wait("!!" + F + ".querySelector('form.naming select.archive-format')", "the compress form")
    assert b.js(F + ".querySelector('form.naming input').value") == "greeting.txt.zip"
    b.js("(() => { const s = " + F + ".querySelector('select.archive-format'); s.value = '1';"
         " s.dispatchEvent(new Event('change', {bubbles: true})); })()")
    b.wait(F + ".querySelector('form.naming input').value == 'greeting.txt.tar.gz'", "the name follows the format")
    b.js("[..." + F + ".querySelectorAll('form.naming button')].find(x => x.innerText == 'Cancel').click()")
    compress('greeting.txt', 'pack.zip', 0)
    wait_row("pack.zip", "the zip archive")
    compress('greeting.txt', 'pack2.tar.gz', 1)
    wait_row("pack2.tar.gz", "the tar.gz archive")
    # Not overwritten.
    compress('greeting.txt', 'pack.zip', 0)
    b.wait("(" + F + ".querySelector('.err')?.innerText || '').includes('already there')", "already there")
    b.js("[..." + F + ".querySelectorAll('form.naming button')].find(x => x.innerText == 'Cancel').click()")
    rowbtn('pack.zip', 'Extract to \u201cpack\u201d')
    wait_row("pack", "the extracted zip")
    rowbtn('pack2.tar.gz', 'Extract to \u201cpack2\u201d')
    wait_row("pack2", "the extracted tar.gz")
    assert sh("cat /home/opnterm/w5/pack/greeting.txt") == "replaced"
    assert sh("cat /home/opnterm/w5/pack2/greeting.txt") == "replaced"
    assert b.js(F + ".querySelector('.ftable tbody tr.selected .fname')?.innerText.trim().endsWith('pack2')"), \
        "the extracted folder selected"
    # A format the host has no tool for says so.
    sh("echo x > /home/opnterm/w5/old.7z")
    b.js(F + ".querySelector('.nav-refresh').click()")
    wait_row("old.7z", "the .7z file")
    rowbtn('old.7z', 'Extract here')
    b.wait("(" + F + ".querySelector('.err')?.innerText || '').includes(\"doesn't have an archive tool for .7z\")",
           "no 7z on the host")
    print("9b compress to .zip and .tar.gz, extract both, never overwrite, a missing tool said plainly")

    # Several at once (#165): tick boxes, Shift and Ctrl clicks, one question,
    # one archive.
    sh("cd /home/opnterm/w5 && mkdir -p many/sub/empty && cd many && for i in 1 2 3 4; do echo file$i > f$i.txt; done"
       " && echo deep > sub/deep.txt && mkdir target && echo keep > target/keep.txt && ln -s target link && touch .secret"
       " && chown -R opnterm: /home/opnterm/w5/many")
    b.js(F + ".querySelector('.nav-refresh').click()")
    wait_row("many", "the folder of many")
    rowbtn('many', 'many')
    wait_row("f4.txt", "its files")
    b.js(F + ".querySelector('label.check input').click()")
    wait_row(".secret", "hidden files off", present=False)
    chosen = lambda: b.js("[..." + F + ".querySelectorAll('.ftable tr.selected .fname-text')].map(x => x.innerText.split(' ')[0])")
    status = lambda: b.js("(" + F + ".querySelector('.files-chosen')?.innerText || '').replace(/\\s+/g, ' ').trim()")

    def tick(name, **keys):
        b.js("[..." + F + ".querySelectorAll('.ftable tbody tr')].find(r => r.querySelector('.fname-text').innerText.split(' ')[0] == %s)"
             ".querySelector('.ftick input').dispatchEvent(new MouseEvent('click', {bubbles: true, cancelable: true, ...%s}))"
             % (json.dumps(name), json.dumps(keys)))
        time.sleep(0.1)

    def click_row(name, **keys):
        b.js("[..." + F + ".querySelectorAll('.ftable tbody tr')].find(r => r.querySelector('.fname-text').innerText.split(' ')[0] == %s)"
             ".dispatchEvent(new MouseEvent('click', {bubbles: true, cancelable: true, ...%s}))" % (json.dumps(name), json.dumps(keys)))
        time.sleep(0.1)

    assert chosen() == [] and status() == ""
    tick('f1.txt')
    assert chosen() == ['f1.txt'] and status().startswith("1 item selected"), (chosen(), status())
    tick('f3.txt')
    assert chosen() == ['f1.txt', 'f3.txt'], chosen()
    assert b.js("[..." + F + ".querySelectorAll('.ftick input')].filter(x => x.checked).length") == 2
    assert b.js(F + ".querySelector('thead .ftick input').indeterminate")
    click_row('f1.txt')
    click_row('f4.txt', shiftKey=True)
    assert chosen() == ['f1.txt', 'f2.txt', 'f3.txt', 'f4.txt'], chosen()
    click_row('f2.txt', ctrlKey=True)
    assert chosen() == ['f1.txt', 'f3.txt', 'f4.txt'] and status().startswith("3 items selected"), (chosen(), status())
    b.js(F + ".querySelector('.files-clear').click()")
    time.sleep(0.1)
    assert chosen() == [] and status() == ""
    b.js(F + ".querySelector('thead .ftick input').click()")
    time.sleep(0.1)
    assert len(chosen()) == 7 and b.js(F + ".querySelector('thead .ftick input').checked"), chosen()
    b.shot("w5-many.png")

    # Out of sight is not chosen: hidden files and what the search leaves out.
    b.js("(() => { const i = " + F + ".querySelector('.files-search'); i.value = 'f1'; i.dispatchEvent(new Event('input', {bubbles: true})); })()")
    time.sleep(0.2)
    assert status().startswith("1 item selected"), status()
    b.js("(() => { const i = " + F + ".querySelector('.files-search'); i.value = ''; i.dispatchEvent(new Event('input', {bubbles: true})); })()")
    time.sleep(0.2)

    # Everything but the link, as one archive.
    if 'link' in chosen():
        tick('link')
    b.js("window.__fbtn('Download')")
    zipped = os.path.join(downloads, "many.zip")
    for _ in range(100):
        if os.path.exists(zipped):
            break
        time.sleep(0.2)
    import zipfile
    with zipfile.ZipFile(zipped) as z:
        assert z.testzip() is None
        assert sorted(z.namelist()) == ['f1.txt', 'f2.txt', 'f3.txt', 'f4.txt', 'sub/', 'sub/deep.txt',
                                        'sub/empty/', 'target/', 'target/keep.txt'], z.namelist()
        assert z.read('sub/deep.txt') == b'deep\n'

    # One question for all, saying what goes; a link goes without its folder.
    click_row('f1.txt')
    for n in ('f2.txt', 'sub', 'link'):
        tick(n)
    b.js("window.__asked = []")
    b.js("window.__fbtn('Delete')")
    wait_row("f1.txt", "the chosen deleted", present=False)
    asked = b.js("window.__asked")
    assert len(asked) == 1 and "Delete 3 files and 1 folder?" in asked[0], asked
    b.wait("!" + F + ".querySelector('.archive-busy')", "done deleting")
    left = sh("ls -A /home/opnterm/w5/many").split()
    assert left == ['.secret', 'f3.txt', 'f4.txt', 'target'], left
    assert sh("cat /home/opnterm/w5/many/target/keep.txt") == "keep", "deleting a link emptied its folder"
    b.js(F + ".querySelector('label.check input').click()")
    b.js(F + ".querySelector('.nav-up').click()")
    b.wait(F + ".querySelector('.files-nav').dataset.path == '/home/opnterm/w5'", "back in w5")
    print("9c several at once: tick boxes, Shift, Ctrl, Clear; one .zip; one question; a link's folder kept")

    sh("pkill -u opnterm sftp-server; pkill -u opnterm sshd")
    time.sleep(1)
    b.js(F + ".querySelector('.nav-refresh').click()")
    b.wait("!!" + F + ".querySelector('.term-bar')", "the disconnected bar", 30)
    b.js("[..." + F + ".querySelectorAll('.term-bar button')].find(x => x.innerText == 'Reconnect').click()")
    b.wait("!" + F + ".querySelector('.term-bar') && " + F + ".querySelector('.files-nav')?.dataset.path == '/home/opnterm/w5'",
           "reconnected to the same folder", 30)
    print("10 a dropped connection; Reconnect returns to the folder")
    b.shot("w5-files.png")

    b.js(F + ".querySelector('.nav-up').click()")
    b.wait(F + ".querySelector('.files-nav').dataset.path == '/home/opnterm'", "up")
    b.js("window.__asked = []")
    rowbtn('w5', 'Delete')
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
