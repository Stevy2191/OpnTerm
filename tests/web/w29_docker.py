# SPDX-License-Identifier: GPL-3.0-or-later
"""The Docker tool (#106): the Docker switch in a host's About, its row
button, a user who may not use Docker, then through the host's sudo
password: containers grouped by Compose project, filters and search, a
container's actions (Remove asks first), a project action (Down asks
first), logs (search, timestamps), stats, inspect (values hidden until
clicked), Shell in a terminal tab, images and volumes with what uses them
and prune; and a host without Docker. The docker-box fixture (port 2251)
pretends to be Docker and refuses users other than root."""
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import Browser  # noqa: E402

TAB = ".tabview:not(.hidden) .dk-tab"
NAMES = "[...document.querySelectorAll('%s .dk-row .svc-name')].map(n => n.innerText.trim())" % TAB
RIGHT = "%s .svc-right" % TAB

with Browser(1300, 860) as b:
    b.open()
    b.sign_in()
    print("1 signed in")

    def closed(what):
        b.wait("!document.querySelector('.modal')", what)

    def docker_switch():
        b.js("window.__tab('Look & features')")
        b.wait("!!document.querySelector('.feature-row')", "the features")
        b.js("[...window.__top().querySelectorAll('.feature-row')]"
             ".find(r => r.innerText.includes('Docker')).querySelector('input').click()")

    def trust_if_asked(done):
        b.wait("!!document.querySelector('.dialog') || (%s)" % done,
               "the Docker tab or the host key question", 30)
        if b.js("(document.querySelector('.dialog')?.innerText || '').includes('Trust and connect')"):
            b.click(".dialog button", "Trust and connect")

    def text_in(sel, text, what, timeout=30):
        b.wait("(document.querySelector(%s)?.innerText || '').includes(%s)" % (json.dumps(sel), json.dumps(text)),
               what, timeout)

    def click_text(sel, label):
        b.js("[...document.querySelectorAll(%s)].find(x => x.innerText.trim() == %s).click()"
             % (json.dumps(sel), json.dumps(label)))

    def row(name):
        return ("[...document.querySelectorAll('%s .dk-row')]"
                ".find(r => r.querySelector('.svc-name').innerText.trim() == %s)" % (TAB, json.dumps(name)))

    def to_tab(title, ready=True):
        b.js("document.querySelector('.tool-strip .tool[data-tool=Docker]').click()")
        want = "!!document.querySelector('%s%s')" % (TAB, " .dk-sections" if ready else "")
        # The vault can be busy for a moment (the shell tab just opened);
        # the page says to try again, so Refresh as a person would.
        busy = "document.querySelector('%s')?.innerText.includes('The vault is busy')" % TAB
        for _ in range(3):
            if b.wait("%s || %s" % (want, busy), "the Docker tab", 30) and not b.js(busy):
                break
            time.sleep(1)
            b.js("[...document.querySelectorAll('%s button')].find(x => x.innerText.trim() == 'Refresh')?.click()" % TAB)
        b.wait(want, "the Docker tab", 30)

    def search(sel, value):
        b.js("(() => { const i = document.querySelector(%s); i.value = %s;"
             " i.dispatchEvent(new Event('input', {bubbles: true})); })()" % (json.dumps(sel), json.dumps(value)))

    # A copy of modern on the pretend Docker's port, with the switch on.
    assert not b.js("!!window.__row('modern').querySelector('.docker-btn')")
    b.row_menu("modern", "Duplicate…")
    b.wait("!!window.__label('Name')", "the host editor")
    b.js("window.__set('Name', 'docker-box')")
    b.js("window.__set('Port', '2251')")
    docker_switch()
    b.save()
    closed("the host saved")
    b.wait("!!window.__row('docker-box').querySelector('.docker-btn')", "the Docker button")
    print("2 the Docker switch adds the row's Docker button")

    # The user may not use Docker and no sudo password is saved.
    b.js("window.__row('docker-box').querySelector('.docker-btn').click()")
    trust_if_asked("(document.querySelector('%s')?.innerText || '').includes('may not use Docker')" % TAB)
    text_in(TAB, "may not use Docker", "the no-permission message")
    print("3 a user who may not use Docker is told so")

    # With the host's sudo password saved, Try again goes through sudo.
    b.row_menu("docker-box", "Edit…")
    b.wait("!!window.__label('Sudo password')", "the host editor's sudo password")
    b.js("window.__label('Sudo password').querySelector('input').value = 'opnterm'")
    b.save()
    closed("the sudo password saved")
    to_tab("Docker: docker-box", False)
    click_text("%s button" % TAB, "Try again")
    b.wait(NAMES + ".length == 3", "the three containers", 30)
    text_in("%s .tmux-head" % TAB, "through sudo", "the through-sudo note")
    names = b.js(NAMES)
    assert names == ["shop-db-1", "shop-web-1", "worker"], names
    projects = b.js("[...document.querySelectorAll('%s .dk-project-name')].map(n => n.innerText.trim())" % TAB)
    assert projects == ["shop", "Not in a project"], projects
    assert b.js(row("worker") + ".classList.contains('failed')")
    assert "exited (1)" in b.js(row("worker") + ".innerText")
    assert "healthy" in b.js(row("shop-web-1") + ".innerText")
    # The first container is picked, its log read.
    text_in("%s h3" % RIGHT, "shop-db-1", "the first container picked")
    text_in("%s .dk-logs" % TAB, "shop-db-1 line 3", "its log")
    print("4 through sudo: grouped by project, the failed worker marked")

    click_text("%s .dk-filter .seg" % TAB, "Problems")
    b.wait(NAMES + ".join() == 'worker'", "only the problem")
    click_text("%s .dk-filter .seg" % TAB, "All")
    search("%s .dk-bar > input" % TAB, "web")
    b.wait(NAMES + ".join() == 'shop-web-1'", "the search")
    search("%s .dk-bar > input" % TAB, "")
    b.shot("w29-docker-list.png")
    print("5 filters and search")

    # The worker's log: its last line, search, timestamps.
    b.js(row("worker") + ".click()")
    text_in("%s .dk-logs" % TAB, "out of memory", "the worker's log")
    assert "2026-12-08T" not in b.js("document.querySelector('%s .dk-logs').innerText" % TAB)
    b.js("[...document.querySelectorAll('%s .svc-logbar label')].find(l => l.innerText.includes('Timestamps'))"
         ".querySelector('input').click()" % TAB)
    text_in("%s .dk-logs" % TAB, "2026-12-08T10:00:09", "the timestamps")
    search("%s .svc-logbar input[type=text]" % TAB, "line 2")
    b.wait("document.querySelector('%s .dk-logs').innerText.trim().split('\\n').length == 1" % TAB,
           "the log search")
    print("6 logs: last lines, timestamps, search")

    # Stop (no question) and Start; Remove asks first (answered no).
    b.js(row("shop-db-1") + ".click()")
    text_in("%s h3" % RIGHT, "shop-db-1", "shop-db-1 picked")
    click_text("%s .actions button" % RIGHT, "Stop")
    text_in(RIGHT, "Stopped shop-db-1.", "the stop")
    b.wait(row("shop-db-1") + "?.innerText.includes('exited (0)')", "shop-db-1 shown stopped", 30)
    click_text("%s .actions button" % RIGHT, "Start")
    text_in(RIGHT, "Started shop-db-1.", "the start")
    b.js("window.__autoconfirm = false")
    click_text("%s .actions button" % RIGHT, "Remove")
    b.wait("window.__asked.some(a => a.startsWith('Remove the container shop-db-1?'))", "the remove question")
    b.click(".modal.confirm .confirm-no", "Cancel")
    closed("the remove question answered no")
    b.js("window.__autoconfirm = true")
    assert b.js(row("shop-db-1") + " != null")
    print("7 Stop and Start through sudo; Remove asks first")

    # Down asks first; Up again.
    b.js("[...document.querySelectorAll('%s .dk-project')].find(p => p.innerText.includes('shop'))"
         ".querySelectorAll('button').forEach(x => x.innerText.trim() == 'Down' && x.click())" % TAB)
    text_in(RIGHT, "shop is down.", "the project down")
    asked = b.js("window.__asked")
    assert any(a.startswith("Take the project shop down?") for a in asked), asked
    # Up shows once the list has read the stopped containers again.
    up = ("[...document.querySelectorAll('%s .dk-project')].find(p => p.innerText.includes('shop'))"
          "?.querySelectorAll('button') || []" % TAB)
    b.wait("[...(%s)].some(x => x.innerText.trim() == 'Up')" % up, "the project's Up button")
    b.js("[...(%s)].forEach(x => x.innerText.trim() == 'Up' && x.click())" % up)
    text_in(RIGHT, "shop is up.", "the project up")
    print("8 project Down (asked first) and Up")

    # Stats and inspect of the web container.
    b.js(row("shop-web-1") + ".click()")
    text_in("%s h3" % RIGHT, "shop-web-1", "shop-web-1 picked")
    click_text("%s .seg" % RIGHT, "Stats")
    text_in("%s .dk-stats" % RIGHT, "0.52%", "the stats")
    assert "123kB / 184kB" in b.js("document.querySelector('%s .dk-stats').innerText" % RIGHT)
    click_text("%s .seg" % RIGHT, "Inspect")
    text_in(RIGHT, "unless-stopped", "the inspect")
    assert "hunter2-secret" not in b.js("document.querySelector('%s').innerText" % RIGHT)
    b.js("[...document.querySelectorAll('%s .dk-env')].find(e => e.innerText.startsWith('DB_PASSWORD')).click()"
         % RIGHT)
    text_in(RIGHT, "hunter2-secret", "the value shown when clicked")
    b.shot("w29-docker-inspect.png")
    print("9 stats, and inspect with values hidden until clicked")

    # Shell: a terminal tab running docker exec through sudo.
    b.js("document.querySelector('%s .dk-shell').click()" % RIGHT)
    b.wait("[...document.querySelectorAll('.tabstrip .tab-title')]"
           ".some(t => t.innerText.trim() == 'docker-box: shop-web-1')", "the Shell tab", 30)
    b.wait("(window.__screen(0) || '').toLowerCase().includes('password')", "sudo asking in the terminal", 30)
    b.type("opnterm\n")
    b.type("echo inside-$((6*7))\n")
    b.wait("window.__screen(0).includes('inside-42')", "a command in the container's shell", 30)
    print("10 Shell opens a terminal tab in the container")

    # Images and volumes: sizes, what uses them, prune.
    to_tab("Docker: docker-box")
    click_text("%s .dk-sections .seg" % TAB, "Volumes")
    text_in("%s .dk-res-list" % TAB, "shop_db", "the volumes")
    vols = b.js("[...document.querySelectorAll('%s .dk-res')].map(r => r.innerText)" % TAB)
    db = next(v for v in vols if v.startswith("shop_db"))
    assert "48.2MB" in db and "used by shop-db-1" in db, vols
    click_text("%s .dk-sections .seg" % TAB, "Images")
    text_in("%s .dk-res-list" % TAB, "nginx:1.27", "the images")
    imgs = b.js("[...document.querySelectorAll('%s .dk-res')].map(r => r.innerText)" % TAB)
    assert any("nginx:1.27" in i and "used by shop-web-1" in i for i in imgs), imgs
    click_text("%s .dk-res-head button" % TAB, "Prune unused")
    text_in("%s .dk-resources" % TAB, "Removed unused images", "the prune")
    asked = b.js("window.__asked")
    assert any(a.startswith("Remove unused images?") for a in asked), asked
    b.wait("[...document.querySelectorAll('%s .dk-res')].some(r => r.innerText.includes('nginx:1.27')) && "
           "![...document.querySelectorAll('%s .dk-res')].some(r => r.innerText.includes('old-tool'))" % (TAB, TAB),
           "the unused image gone", 30)
    b.shot("w29-docker-images.png")
    print("11 volumes and images with size and use; prune asks first")

    # A host without Docker says so.
    b.row_menu("modern", "Edit…")
    b.wait("!!window.__label('Name')", "the host editor")
    docker_switch()
    b.save()
    closed("modern saved")
    b.row_menu("modern", "Docker")
    trust_if_asked("(document.querySelector('%s')?.innerText || '').includes('not installed')" % TAB)
    text_in(TAB, "Docker is not installed", "the no-Docker message")
    print("12 a host without Docker says so")

    b.assert_clean("13")
print("w29_docker passed")
