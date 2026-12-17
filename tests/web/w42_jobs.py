# SPDX-License-Identifier: GPL-3.0-or-later
"""Scheduled jobs in the Services tool: the sub-tabs, the host tool strip,
adding a crontab job (daily, with the per-job alert switch), pausing and
resuming it, Run now, the filters, and Delete asking first. The
services-box fixture (port 2250) has a file-backed crontab."""
import json
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import Browser  # noqa: E402

TAB = ".tabview:not(.hidden) .svc-tab"
ROWS = "[...document.querySelectorAll('%s .job-row')].map(r => r.dataset.job)" % TAB

with Browser(1300, 860) as b:
    b.open()
    b.sign_in()

    def closed(what):
        b.wait("!document.querySelector('.modal')", what)

    def trust_if_asked():
        b.wait("!!document.querySelector('%s .svc-body, .dialog')" % TAB, "the Services tab or the host key question", 30)
        if b.js("(document.querySelector('.dialog')?.innerText || '').includes('Trust and connect')"):
            b.click(".dialog button", "Trust and connect")

    # The services-box host: a copy of modern on the pretend systemd's port.
    b.row_menu("modern", "Duplicate…")
    b.wait("!!window.__label('Name')", "the host editor")
    b.js("window.__set('Name', 'jobs-box')")
    b.js("window.__set('Port', '2250')")
    b.js("window.__tab('Look & features')")
    b.wait("!!document.querySelector('.feature-row')", "the features")
    b.js("[...window.__top().querySelectorAll('.feature-row')]"
         ".find(r => r.innerText.includes('Services')).querySelector('input').click()")
    b.save()
    closed("the host saved")
    b.wait("!!window.__row('jobs-box').querySelector('.services-btn')", "the Services button")
    print("1 host with Services on")

    b.js("window.__row('jobs-box').querySelector('.services-btn').click()")
    trust_if_asked()
    # The host's tool strip is there, with Services shown.
    b.wait("!!document.querySelector('.tool-strip .tool.on[data-tool]')", "the tool strip")
    tools = b.js("[...document.querySelectorAll('.tool-strip .tool')].map(t => t.innerText.trim())")
    assert "Terminal" in tools and "Services" in tools, tools
    print("2 the tool strip", tools)

    # Sub-tabs.
    b.wait("!!document.querySelector('%s .svc-sub .seg')" % TAB, "the sub-tabs", 30)
    subs = b.js("[...document.querySelectorAll('%s .svc-sub .seg')].map(s => s.innerText.trim())" % TAB)
    assert subs[:3] == ["Services", "Scheduled jobs", "Journal"], subs
    b.click("%s .svc-sub .seg" % TAB, "Scheduled jobs")
    b.wait("!!document.querySelector('%s .jobs-search')" % TAB, "the jobs view")
    b.wait("document.querySelector('%s').innerText.includes('+ New job')" % TAB, "New job")
    assert b.js(ROWS) == [], b.js(ROWS)
    print("3 Scheduled jobs sub-tab, empty")

    # Add a daily job.
    b.click("%s button" % TAB, "+ New job")
    b.wait("!!document.querySelector('%s .job-panel')" % TAB, "the panel")
    b.js("(() => { const set = (s, v) => { const i = document.querySelector('%s ' + s); i.value = v;"
         " i.dispatchEvent(new Event('input', {bubbles: true})); };"
         " set('.job-panel [aria-label=\"Job name\"]', 'Nightly backup');"
         " set('.job-panel [aria-label=\"Command\"]', 'echo backup-run'); })()" % TAB)
    b.click("%s .job-panel .seg" % TAB, "Daily")
    assert b.js("!!document.querySelector('%s .job-cron')" % TAB)
    b.js("document.querySelector('%s .job-submit').click()" % TAB)
    b.wait(ROWS + ".includes('Nightly backup')", "the new job in the table", 30)
    assert b.js("!document.querySelector('%s .job-panel')" % TAB)
    b.shot("w42-jobs.png")
    # The line OpnTerm wrote carries the failure-logging tail; the table
    # shows the user's command without it.
    text = b.js("document.querySelector('%s').innerText" % TAB)
    assert "echo backup-run" in text and "opnterm-job" not in text and "s=$?" not in text, text
    print("4 add a daily job")

    row = "[...document.querySelectorAll('%s .job-row')].find(r => r.dataset.job == 'Nightly backup')" % TAB

    def more(item):
        b.js(row + ".querySelector('.job-more').click()")
        b.wait("!!document.querySelector('%s .job-menu')" % TAB, "the menu")
        b.js("document.querySelector('%s .job-menu .%s').click()" % (TAB, item))

    # Pause then Resume.
    more("job-pause")
    b.wait(row + "?.classList.contains('paused')", "the job paused", 30)
    b.wait("!!" + row + ".querySelector('.job-resume')", "Resume")
    b.js(row + ".querySelector('.job-resume').click()")
    b.wait("!" + row + "?.classList.contains('paused')", "the job resumed", 30)
    print("5 pause and resume")

    # Run now.
    b.js(row + ".querySelector('.job-run').click()")
    b.wait("document.querySelector('%s').innerText.includes('Ran Nightly backup') || "
           "document.querySelector('%s').innerText.includes('Started')" % (TAB, TAB), "the run note", 30)
    print("6 run now")

    # Delete asks first.
    more("job-delete")
    b.wait("!" + row, "the job deleted", 30)
    asked = b.js("window.__asked")
    assert any(a.startswith("Delete") for a in asked), asked
    print("7 delete asks first and removes the line")
print("w42 ok")
