# SPDX-License-Identifier: GPL-3.0-or-later
"""The file editor's tab (#157): a file opens from Files, typing, indenting,
undo and find work with the drawn lines in step with the text area, Ctrl+S
writes the file and keeps its line ends and permissions, a change made on the
host meanwhile is asked about, closing asks about unsaved changes, a file
only root may write says so (and saves with the host's sudo password where
the host has sudo), a dropped connection keeps the text, and a refreshed page
offers the file again."""
import json
import os
import subprocess
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import Browser  # noqa: E402

HOME = "/home/opnterm/w50"
F = "document.querySelector('.tabview:not(.hidden) .files-wrap')"
E = "document.querySelector('.tabview:not(.hidden) .ed-wrap')"
CTRL, SHIFT = 2, 8


def sh(cmd):
    """A command on the SSH fixture (its container), as root."""
    return subprocess.run(["docker", "exec", "opnterm-sshd-modern", "sh", "-c", cmd],
                          capture_output=True, text=True, check=False).stdout


def cat(name):
    return sh("cat %s/%s" % (HOME, name))


CONF = "# a comment\nserver {\n    listen 80;\n    root \"/srv\";\n}\n"
LONG = "".join("line %d = value %d\n" % (n, n * n) for n in range(1, 20001))

with Browser(1300, 900) as b:
    sh("rm -rf {0}; mkdir -p {0}; cd {0}; printf 'one\\r\\ntwo\\r\\nthree\\r\\n' > dos.txt; "
       "printf 'a\\0b' > data.bin; echo secret > rooted.conf; chmod 644 rooted.conf; "
       "seq 1 20000 | awk '{{print \"line \" $1 \" = value \" $1*$1}}' > long.txt; "
       "chown -R opnterm:opnterm {0}; chown root:root rooted.conf".format(HOME))
    sh("cat > %s/app.conf <<'X'\n%sX\nchmod 640 %s/app.conf; chown opnterm:opnterm %s/app.conf"
       % (HOME, CONF, HOME, HOME))
    has_sudo = bool(sh("command -v sudo").strip())

    def key(name, code, mods=0, text=""):
        for t in ("rawKeyDown" if not text else "keyDown", "keyUp"):
            extra = {"text": text} if t == "keyDown" else {}
            b.call("Input.dispatchKeyEvent", type=t, key=name, code=name, modifiers=mods,
                   windowsVirtualKeyCode=code, nativeVirtualKeyCode=code, **extra)

    def ctrl(letter, more=0):
        b.call("Input.dispatchKeyEvent", type="rawKeyDown", key=letter, code="Key" + letter.upper(),
               modifiers=CTRL | more, windowsVirtualKeyCode=ord(letter.upper()))
        b.call("Input.dispatchKeyEvent", type="keyUp", key=letter, code="Key" + letter.upper(),
               modifiers=CTRL | more, windowsVirtualKeyCode=ord(letter.upper()))

    def typed(text):
        b.call("Input.insertText", text=text)

    def area(what="value"):
        return b.js(E + ".querySelector('.ed-area')." + what)

    def drawn():
        return b.js("[...%s.querySelectorAll('.ed-line')].map(l => l.querySelector('.ed-code').textContent)" % E)

    def in_step(what):
        """The lines drawn are the text area's, at its places."""
        time.sleep(0.15)
        first = b.js("Number(%s.querySelector('.ed-num').textContent)" % E)
        text = area().split("\n")
        rows = drawn()
        assert rows == text[first - 1:first - 1 + len(rows)], (what, rows[:5], text[first - 1:first + 4])
        page = b.js("(() => { const a = %s.querySelector('.ed-area'); return [a.scrollWidth <= a.clientWidth,"
                    " a.scrollHeight <= a.clientHeight, a.scrollLeft, a.scrollTop]; })()" % E)
        assert page == [True, True, 0, 0], (what, "the text area scrolls by itself", page)

    def state():
        return b.js(E + ".querySelector('.ed-state').textContent")

    def foot():
        return b.js(E + ".querySelector('.ed-foot').innerText").replace("\n", " ")

    def wait_state(start, what=None):
        b.wait(E + "?.querySelector('.ed-state')?.textContent.startsWith(%s)" % json.dumps(start), what or start, 30)

    def caret(offset, end=None):
        b.js("(() => { const a = %s.querySelector('.ed-area'); a.focus(); a.setSelectionRange(%d, %d); })()"
             % (E, offset, offset if end is None else end))
        time.sleep(0.1)

    def open_file(name, wait=True):
        b.wait("[...document.querySelectorAll('.ftable tbody .fname')].some(x => x.innerText.trim().endsWith(%s))"
               % json.dumps(name), name + " in the list", 20)
        b.js("[...document.querySelectorAll('.ftable tbody tr')].find(r => r.querySelector('.fname').innerText.trim()"
             ".endsWith(%s)).dispatchEvent(new MouseEvent('dblclick', {bubbles: true}))" % json.dumps(name))
        if wait:
            b.wait("%s?.querySelector('.ed-path b')?.textContent == %s && !!%s.querySelector('.ed-area')"
                   % (E, json.dumps(name), E), name + " in the editor", 20)
            time.sleep(0.2)

    def tab(text):
        b.js("[...document.querySelectorAll('.tabstrip .tab .tab-name')].find(t => t.innerText.includes(%s)).click()"
             % json.dumps(text))

    def close_tab(text):
        b.js("[...document.querySelectorAll('.tabstrip .tab')].find(t => t.innerText.includes(%s))"
             ".querySelector('.tab-close').click()" % json.dumps(text))

    def question(title):
        b.wait("document.querySelector('.modal')?.innerText.includes(%s)" % json.dumps(title), title, 20)

    def answer(text):
        b.js("[...document.querySelectorAll('.modal button')].find(x => x.innerText.trim() == %s).click()"
             % json.dumps(text))
        b.wait("!document.querySelector('.modal')", "the question gone")

    b.open()
    b.sign_in()
    b.js("window.__autoconfirm = false")
    b.js("window.__row('modern').querySelector('.files-btn').click()")
    b.wait("document.querySelector('.dialog')?.innerText.includes('First connection')", "the host key question")
    b.click(".dialog button", "Trust and connect")
    b.wait(F + "?.querySelector('.files-nav')?.dataset.path == '/home/opnterm'", "the home folder", 30)
    b.js("[...document.querySelectorAll('.ftable tbody tr')].find(r => r.innerText.includes('w50'))"
         ".dispatchEvent(new MouseEvent('dblclick', {bubbles: true}))")
    b.wait(F + ".querySelector('.files-nav').dataset.path == '%s'" % HOME, "inside w50")

    open_file("app.conf")
    assert area() == CONF
    in_step("opened")
    assert "UTF-8" in foot() and "LF" in foot() and "rw-r-----" in foot(), foot()
    assert b.js(E + ".querySelector('.tok-comment')?.textContent") == "# a comment"
    assert b.js("document.querySelector('.tabstrip .tab.current').innerText").startswith("\u2261"), "the tab's mark"
    b.shot("w50-1-open.png")
    print("1 a double click opens the file in its own tab, in colour")

    at = CONF.index("80;") + 3
    caret(at)
    key("Enter", 13, text="\r")
    typed("server_name x;")
    want = CONF[:at] + "\n    server_name x;" + CONF[at:]
    assert area() == want, area()
    in_step("a new line keeps the indent")
    assert state() == "Not saved" and "Line 4, column 19" in foot(), (state(), foot())
    assert b.js("!!document.querySelector('.tabstrip .tab.current .tab-unsaved')"), "no dot on the tab"
    caret(want.index("listen"), want.index("root"))
    key("Tab", 9)
    assert "        listen 80;\n        server_name x;\n    root" in area() or "        root" in area(), area()
    in_step("indented")
    ctrl("z")
    assert area() == want, area()
    ctrl("z")
    ctrl("z")
    ctrl("z")
    assert area() == CONF and state() != "Not saved", (area(), state())
    assert not b.js("!!document.querySelector('.tabstrip .tab.current .tab-unsaved')")
    ctrl("y")
    ctrl("y")
    ctrl("y")
    assert "server_name x;" in area(), area()
    in_step("undone and done again")
    text = area()
    ctrl("s")
    wait_state("Saved ")
    assert cat("app.conf") == text, cat("app.conf")
    assert sh("stat -c %%a:%%U %s/app.conf" % HOME).strip() == "640:opnterm"
    print("2 typing, indenting, undo and redo; Ctrl+S saves in place")

    ctrl("f")
    b.wait("document.activeElement?.placeholder == 'Find'", "the find field")
    typed("SER")
    b.wait(E + ".querySelector('.ed-found').textContent == '1 of 2'", "the first match")
    key("Enter", 13, text="\r")
    assert b.js(E + ".querySelector('.ed-found').textContent") == "2 of 2"
    assert b.js(E + ".querySelectorAll('.ed-code .hit').length") == 2
    assert b.js(E + ".querySelector('.ed-code .hit.now').textContent") == "ser"
    b.shot("w50-2-find.png")
    key("Escape", 27)
    b.wait("!%s.querySelector('.ed-find') && document.activeElement?.classList.contains('ed-area')" % E, "back in the text")
    print("3 find")

    caret(0)
    typed("# mine\n")
    time.sleep(1.1)
    sh("echo '# theirs' >> %s/app.conf" % HOME)
    ctrl("s")
    question("changed on modern")
    b.shot("w50-3-changed.png")
    answer("Cancel")
    assert state() == "Not saved" and "# mine" not in cat("app.conf")
    ctrl("s")
    question("changed on modern")
    answer("Load theirs")
    wait_state("Loaded ")
    assert area().endswith("# theirs\n") and "# mine" not in area()
    caret(0)
    typed("# mine\n")
    time.sleep(1.1)
    sh("echo '# again' >> %s/app.conf" % HOME)
    ctrl("s")
    question("changed on modern")
    answer("Save mine")
    wait_state("Saved ")
    assert cat("app.conf") == area() and "# again" not in area()
    print("4 a change on the host is asked about; load theirs, save mine")

    typed("x")
    close_tab("app.conf")
    question("Save changes to")
    b.shot("w50-4-close.png")
    answer("Cancel")
    assert state() == "Not saved"
    close_tab("app.conf")
    question("Save changes to")
    answer("Save")
    b.wait("![...document.querySelectorAll('.tabstrip .tab')].some(t => t.innerText.includes('app.conf'))", "closed", 20)
    assert "# mine\nx" in cat("app.conf"), cat("app.conf")
    open_file("app.conf")
    typed("lost")
    close_tab("app.conf")
    question("Save changes to")
    answer("Don\u2019t save")
    b.wait("![...document.querySelectorAll('.tabstrip .tab')].some(t => t.innerText.includes('app.conf'))", "closed")
    assert "lost" not in cat("app.conf")
    print("5 closing asks: cancel, save, don't save")

    open_file("dos.txt")
    assert area() == "one\ntwo\nthree\n" and "CRLF" in foot(), foot()
    caret(3)
    typed("!")
    key("Enter", 13, text="\r")
    ctrl("s")
    wait_state("Saved ")
    assert sh("od -c %s/dos.txt | head -2" % HOME).count("\\r") == 4, sh("od -c %s/dos.txt" % HOME)
    close_tab("dos.txt")
    open_file("data.bin", wait=False)
    question("is not a text file")
    answer("Cancel")
    print("6 line ends stay; a file that is not text offers a download")

    open_file("long.txt")
    assert area() == LONG
    in_step("the top of a long file")
    key("PageDown", 34)
    in_step("a page down")
    assert "Line 1," not in foot()
    key("End", 35, CTRL)
    key("PageUp", 33)
    key("PageDown", 34)
    time.sleep(0.2)
    in_step("the end of a long file")
    t0 = time.time()
    for c in "typed at the end":
        typed(c)
    in_step("typed at the end")
    took = time.time() - t0
    assert area().endswith("typed at the end"), (foot(), area()[-40:])
    seen = b.js("(() => { const s = %s.querySelector('.ed-scroll'); const l = [...s.querySelectorAll('.ed-line')].at(-1)"
                ".getBoundingClientRect(); const r = s.getBoundingClientRect(); return l.bottom <= r.bottom + 1 && l.top >= r.top; })()" % E)
    assert seen, "the cursor's line is out of view"
    assert took < 20, took
    b.shot("w50-5-long.png")
    for _ in range(4):
        ctrl("z")
    close_tab("long.txt")
    b.wait("document.querySelector('.modal') || !document.querySelector('.tabstrip').innerText.includes('long.txt')", "closing")
    if b.js("!!document.querySelector('.modal')"):
        answer("Don\u2019t save")
    print("7 a file of 20,000 lines (%.1f s for 16 letters)" % took)

    open_file("rooted.conf")
    typed("mine ")
    ctrl("s")
    b.wait(E + "?.querySelector('.ed-error')?.innerText.includes('Only root can use this file')",
           "why it did not save", 20)
    assert cat("rooted.conf") == "secret\n" and state() == "Not saved"
    b.shot("w50-6-root.png")
    if has_sudo:
        b.row_menu("modern", "Edit\u2026")
        b.dialog("modern", "the host editor")
        b.js("window.__set('Sudo password', 'opnterm')")
        b.save()
        b.wait("!document.querySelector('.modal')", "the host saved")
        tab("rooted.conf")
        b.js("[...%s.querySelectorAll('.ed-error button')].find(x => x.innerText == 'Try again').click()" % E)
        wait_state("Saved with sudo ")
        assert cat("rooted.conf") == "mine secret\n"
        assert sh("stat -c %%a:%%U %s/rooted.conf" % HOME).strip() == "644:root"
        close_tab("rooted.conf")
        sh("chmod 600 %s/rooted.conf" % HOME)
        open_file("rooted.conf")
        assert state() == "Opened with sudo" and area() == "mine secret\n"
        print("8 a file only root may write: says so, saves and opens with the host's sudo password")
    else:
        close_tab("rooted.conf")
        question("Save changes to")
        answer("Don\u2019t save")
        print("8 a file only root may write says so")

    open_file("app.conf")
    caret(0)
    typed("# kept\n")
    # The connection drops: every sftp session of the user ends.
    sh("pkill -9 -u opnterm sshd; pkill -9 -u opnterm sftp-server; true")
    time.sleep(1)
    ctrl("s")
    b.wait(E + "?.querySelector('.ed-error')?.innerText.includes('Your changes are still here')", "the lost connection", 30)
    b.shot("w50-7-lost.png")
    b.js("[...%s.querySelectorAll('.ed-error button')].find(x => x.innerText == 'Reconnect').click()" % E)
    wait_state("Saved ", "saved after reconnecting")
    assert cat("app.conf").startswith("# kept\n")
    print("9 a dropped connection keeps the text; Reconnect saves it")

    typed("unsaved")
    assert b.js("(() => { const e = new Event('beforeunload', {cancelable: true}); window.dispatchEvent(e); return e.defaultPrevented; })()"), \
        "no question before the page goes"
    ctrl("z")
    ctrl("s")
    time.sleep(1)
    b.open()
    b.sign_in()
    b.wait("document.querySelector('.banner.reopen')?.innerText.includes('app.conf')", "the offer", 30)
    b.click(".banner.reopen button", "Open again")
    b.wait("[...document.querySelectorAll('.tabstrip .tab')].some(t => t.innerText.includes('app.conf'))", "the tab again", 30)
    tab("app.conf")
    b.wait("!!%s?.querySelector('.ed-area')" % E, "the file again", 40)
    assert area().startswith("# kept\n")
    print("10 a refreshed page opens the file again")
    sh("rm -rf " + HOME)
    b.assert_clean("11")
print("w50_file_editor passed")
