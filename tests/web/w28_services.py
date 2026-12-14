# SPDX-License-Identifier: GPL-3.0-or-later
"""The Services tool (#107): the Services switch in a host's About, its row
button, the list (failed first, filters, search, pins), a service's status,
actions (root through the host's sudo password, Stop asks first), its log
through sudo (following new lines live) and unit file; and a host without
systemd. The services-box fixture (port 2250) pretends to be systemd."""
import json
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import Browser  # noqa: E402

TAB = ".tabview:not(.hidden) .svc-tab"
NAMES = "[...document.querySelectorAll('%s .svc-row .svc-name')].map(n => n.innerText.trim())" % TAB
NOTE = "document.querySelector('%s .svc-right p.err, %s .svc-right p.muted.small:nth-of-type(2)')?.innerText || ''" % (TAB, TAB)
ACTIVE = ".tabview:not(.hidden)"

with Browser(1300, 860) as b:
    b.open()
    b.sign_in()
    print("1 signed in")

    def closed(what):
        b.wait("!document.querySelector('.modal')", what)

    def services_switch():
        b.js("window.__tab('Look & features')")
        b.wait("!!document.querySelector('.feature-row')", "the features")
        b.js("[...window.__top().querySelectorAll('.feature-row')]"
             ".find(r => r.innerText.includes('Services')).querySelector('input').click()")

    def trust_if_asked():
        # Connected (a list, or no systemd) or asked about the host key.
        b.wait("!!document.querySelector('%s .svc-body, .dialog') || "
               "(document.querySelector('%s')?.innerText || '').includes('does not use systemd')" % (TAB, TAB),
               "the Services tab or the host key question", 30)
        if b.js("(document.querySelector('.dialog')?.innerText || '').includes('Trust and connect')"):
            b.click(".dialog button", "Trust and connect")

    def note(text, what):
        b.wait("document.querySelector('%s .svc-right')?.innerText.includes(%s)" % (TAB, json.dumps(text)),
               what, 30)

    def act(label):
        b.js("[...document.querySelectorAll('%s .svc-right .actions button')]"
             ".find(x => x.innerText.trim() == %s).click()" % (TAB, json.dumps(label)))

    def pane(label):
        b.js("[...document.querySelectorAll('%s .svc-right .seg')]"
             ".find(x => x.innerText.trim() == %s).click()" % (TAB, json.dumps(label)))

    def row(name):
        return ("[...document.querySelectorAll('%s .svc-row')]"
                ".find(r => r.querySelector('.svc-name').innerText.trim() == %s)" % (TAB, json.dumps(name)))

    # A host with the Services switch on: a copy of modern on the
    # pretend systemd's port. Off by default, so no button before.
    assert not b.js("!!window.__row('modern').querySelector('.services-btn')")
    b.row_menu("modern", "Duplicate…")
    b.wait("!!window.__label('Name')", "the host editor")
    b.js("window.__set('Name', 'services-box')")
    b.js("window.__set('Port', '2250')")
    services_switch()
    b.save()
    closed("the host saved")
    b.wait("!!window.__row('services-box').querySelector('.services-btn')", "the Services button")
    print("2 the Services switch adds the row's Services button")

    # The list: failed first, then by name; the unit-file-only idle too.
    b.js("window.__row('services-box').querySelector('.services-btn').click()")
    trust_if_asked()
    b.wait(NAMES + ".length == 4", "the four services", 30)
    names = b.js(NAMES)
    assert names == ["backup", "cron", "idle", "web"], names
    assert b.js(row("backup") + ".classList.contains('failed')")
    b.click("%s .svc-left .seg" % TAB, "Failed")
    b.wait(NAMES + ".join() == 'backup'", "only the failed service")
    b.click("%s .svc-left .seg" % TAB, "Enabled")
    b.wait(NAMES + ".join() == 'backup,cron,web'", "the services enabled at boot")
    b.click("%s .svc-left .seg" % TAB, "All")
    b.js("(() => { const i = document.querySelector('%s .svc-left input'); i.value = 'we';"
         " i.dispatchEvent(new Event('input', {bubbles: true})); })()" % TAB)
    b.wait(NAMES + ".join() == 'web'", "the search")
    b.js("(() => { const i = document.querySelector('%s .svc-left input'); i.value = '';"
         " i.dispatchEvent(new Event('input', {bubbles: true})); })()" % TAB)
    b.js(row("web") + ".querySelector('.svc-pin').click()")
    b.wait(NAMES + ".join() == 'web,backup,cron,idle'", "web pinned on top")
    b.shot("w28-services-list.png")
    print("3 list: failed first, filters, search, and a pin on top")

    # Status of web.
    b.js(row("web") + ".click()")
    b.wait("document.querySelector('%s .svc-detail')?.innerText.includes('Main PID')" % TAB, "the status")
    detail = b.js("document.querySelector('%s .svc-detail').innerText" % TAB)
    assert "100" in detail and "12.6 MB" in detail and "1.5 s" in detail and "/etc/systemd/system/web.service" in detail, detail
    print("4 status: PID, memory and unit file path")

    # Restart without a sudo password says one is needed.
    act("Restart")
    note("This needs root", "the sudo password hint")
    print("5 Restart without a sudo password says it needs one")

    # With the host's sudo password saved, it works; Stop asks first.
    b.row_menu("services-box", "Edit…")
    b.wait("!!window.__label('Sudo password')", "the host editor's sudo password")
    b.js("window.__label('Sudo password').querySelector('input').value = 'opnterm'")
    b.save()
    closed("the sudo password saved")
    b.js("[...document.querySelectorAll('.tabstrip .tab-title')]"
         ".find(t => t.innerText.trim() == 'Services: services-box').click()")
    b.wait("!!document.querySelector('%s')" % TAB, "the Services tab again")
    act("Restart")
    note("Restarted web.", "the restart")
    act("Stop")
    note("Stopped web.", "the stop")
    asked = b.js("window.__asked")
    assert any(a.startswith("Stop web?") for a in asked), asked
    b.wait(row("web") + "?.innerText.includes('inactive')", "web shown stopped", 30)
    act("Start")
    note("Started web.", "the start")
    print("6 Restart, Stop (asked first) and Start through the sudo password")

    # The log: the user may not read the system journal, so it is read
    # through sudo; following picks up new lines.
    pane("Logs")
    b.wait("document.querySelector('%s .svc-pre')?.innerText.includes('restart done')" % TAB,
           "the log through sudo", 30)
    assert b.js("document.querySelector('%s .svc-right').innerText.includes('Read through sudo')" % TAB)
    b.js("document.querySelector('%s .svc-logbar input[type=checkbox]').click()" % TAB)
    # A line written from elsewhere (a terminal to the host) shows up
    # while the tab only follows.
    b.js("window.__row('services-box').querySelector('.term-btn').click()")
    b.wait("(window.__screen(0) || '').includes('$')", "the terminal's prompt", 30)
    b.type("printf '%s\\n' opnterm | sudo -S -p '' systemctl reload web.service; echo ok-$((6*7))")
    b.wait("window.__screen(0).includes('ok-42')", "the reload in the terminal", 30)
    b.js("[...document.querySelectorAll('.tabstrip .tab-title')]"
         ".find(t => t.innerText.trim() == 'Services: services-box').click()")
    b.wait("document.querySelector('%s .svc-pre')?.innerText.includes('reload done')" % TAB,
           "the followed line", 30)
    b.js("(() => { const i = [...document.querySelectorAll('%s .svc-logbar input[type=text]')][2];"
         " i.value = 'start done'; i.dispatchEvent(new Event('input', {bubbles: true})); })()" % TAB)
    b.wait("document.querySelector('%s .svc-pre').innerText.trim().split('\\n').every(l => l.includes('start done'))"
           % TAB, "the log search")
    b.shot("w28-services-logs.png")
    print("7 log read through sudo, a line from a terminal followed live, searched")

    pane("Unit file")
    b.wait("document.querySelector('%s .svc-pre')?.innerText.includes('ExecStart=/usr/bin/web')" % TAB,
           "the unit file")
    print("8 unit file shown")

    # A host without systemd says so.
    b.row_menu("modern", "Edit…")
    b.wait("!!window.__label('Name')", "the host editor")
    services_switch()
    b.save()
    closed("modern saved")
    b.row_menu("modern", "Services")
    trust_if_asked()
    b.wait("document.querySelector('%s')?.innerText.includes('does not use systemd')" % TAB,
           "the no-systemd message", 30)
    print("9 a host without systemd says so")

    b.assert_clean("10")
print("w28_services passed")
