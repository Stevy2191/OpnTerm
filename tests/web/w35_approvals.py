# SPDX-License-Identifier: GPL-3.0-or-later
"""Approvals (#110) on the web page: the Server page's Approvals start
empty; a personal rule made in the rules editor (a missing name is shown
inline) holds snippets, and changing it round-trips through a reload; a
snippet sent to a terminal waits for approval ("Waiting for approval",
with a count on the Server button of another device of the same account),
is approved from that other browser and then runs; sent again, it is
denied there with a reason, and nothing runs while the page says why.
Keys: the asker pinned the approver's key, which matches the approver's
own fingerprint; Mark as compared is kept after a reload."""
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import Browser  # noqa: E402

EMPTY = "Nothing is waiting. Actions a rule holds for approval show up here."
WAIT_BAR = "document.querySelector('#approval-wait')?.innerText || ''"


def set_value(b, sel, value, event="input"):
    b.js("""(() => { const e = document.querySelector(%s); e.value = %s;
        e.dispatchEvent(new Event(%s, {bubbles: true})); })()"""
         % (json.dumps(sel), json.dumps(value), json.dumps(event)))


def server_page(b):
    b.wait("!!document.querySelector('.server-toggle')", "the Server button", 30)
    if not b.js("!!document.querySelector('.server-page:not(.hidden) #approvals')"):
        b.js("document.querySelector('.server-toggle').click()")
    b.wait("!!document.querySelector('#approvals')", "the Approvals section", 30)


def rule_summary(b):
    return b.js("document.querySelector('#rules-mine .rule-summary')?.innerText || ''")


with Browser(1400, 950) as a:
    a.open()
    a.sign_in()
    server_page(a)
    a.wait("document.querySelector('#approvals-empty')?.innerText == %s" % json.dumps(EMPTY),
           "the empty text")
    assert a.js("document.querySelector('#approval-rules')?.innerText.includes('No rules of your own.')")
    print("1 the Server page shows Approvals, empty, and no rules")

    # The rules editor: a name is needed, said inline.
    a.js("document.querySelector('#rules-mine-add').click()")
    a.wait("!!document.querySelector('#rule-editor')", "the rule editor")
    assert a.js("document.querySelector('#rule-kind-snippet').checked")
    assert a.js("document.querySelector('#rule-me').checked")
    a.js("document.querySelector('#rule-save').click()")
    a.wait("!!document.querySelector('#rule-error')", "the missing name, inline")
    set_value(a, "#rule-name", "Hold snippets")
    a.js("document.querySelector('#rule-save').click()")
    a.wait("!document.querySelector('#rule-editor')", "the rule saved", 30)
    a.wait("document.querySelector('#rules-mine .rule-name')?.innerText == 'Hold snippets'", "the rule listed")
    s = rule_summary(a)
    assert s == "Snippet on all hosts; 1 approval from you, from another device", s
    # Changed: a wait of one hour, and Docker too.
    a.js("document.querySelector('#rules-mine .rule-edit').click()")
    a.wait("document.querySelector('#rule-name')?.value == 'Hold snippets'", "the rule in the editor")
    a.js("document.querySelector('#rule-kind-docker').click()")
    set_value(a, "#rule-wait", "3600", "change")
    a.js("document.querySelector('#rule-save').click()")
    a.wait("!document.querySelector('#rule-editor')", "the change saved", 30)
    a.wait("document.querySelector('#rules-mine .rule-summary')?.innerText.startsWith('Snippet, Docker')",
           "the changed summary")
    a.shot("w35-1-rules.png")
    # Kept on the server: as it was after a reload.
    a.open()
    a.sign_in()
    server_page(a)
    a.wait("document.querySelector('#rules-mine .rule-summary')?.innerText.startsWith('Snippet, Docker')",
           "the rule after a reload", 30)
    a.js("document.querySelector('#rules-mine .rule-edit').click()")
    a.wait("document.querySelector('#rule-wait')?.value == '3600'", "the wait kept")
    a.js("document.querySelector('#rule-cancel').click()")
    print("2 the rule editor: inline error, saved, changed, and the change kept:", rule_summary(a))

    # A snippet, sent to a terminal: held.
    a.js("window.__row('modern').querySelector('.term-btn').click()")
    a.wait("document.querySelector('.dialog')?.innerText", "the host key question")
    a.click(".dialog button", "Trust and connect")
    a.wait("window.__screen(0).includes('$')", "the terminal", 30)
    a.js("document.querySelector('.snippets-toggle').click()")
    a.wait("!!document.querySelector('aside.snippets .new-snippet')", "the snippets panel")
    a.js("document.querySelector('aside.snippets .new-snippet').click()")
    a.dialog("New snippet", "the snippet editor")
    a.js("window.__set('Name', 'held')")
    a.js("window.__set('Commands', 'echo held-$((40+2))')")
    a.save()
    a.wait("!document.querySelector('.modal')", "the snippet saved")
    a.wait("[...document.querySelectorAll('aside.snippets .snippet .name')].some(n => n.innerText == 'held')",
           "the snippet listed")

    def send():
        a.js("[...document.querySelectorAll('aside.snippets .snippet')].find(c => "
             "c.querySelector('.name').innerText == 'held').querySelector('button.secondary').click()")

    send()
    a.wait("(%s).includes('Waiting for approval: Run snippet held')" % WAIT_BAR, "waiting for approval", 30)
    time.sleep(1)
    assert "held-42" not in a.js("window.__screen(0)"), "ran before approval"
    a.shot("w35-2-waiting.png")
    print("3 the snippet waits:", a.js(WAIT_BAR).splitlines()[0])

    # Another device of the same account approves it.
    with Browser(1400, 950) as o:
        o.open()
        o.sign_in()
        o.wait("+(document.querySelector('#approvals-count')?.innerText || 0) >= 1",
               "the count on the Server button", 30)
        server_page(o)
        o.wait("!!document.querySelector('#approvals-waiting .approval')", "the request", 30)
        card = o.js("document.querySelector('#approvals-waiting .approval').innerText")
        assert "Run snippet held on modern" in card, card
        assert "Hold snippets" in card, card
        o.js("document.querySelector('#approvals-waiting .approval-show').click()")
        o.wait("(document.querySelector('#approvals-waiting .approval-text')?.innerText || '')"
               ".includes('echo held-$((40+2))')", "the commands shown")
        o.shot("w35-3-approve.png")
        o.js("document.querySelector('#approvals-waiting .approval-approve').click()")
        o.wait("!document.querySelector('#approvals-waiting')", "the request voted", 30)
        print("4 the other device sees it (count, host, rule, commands) and approves")

        a.wait("window.__screen(0).includes('held-42')", "the snippet run once approved", 40)
        a.wait("!document.querySelector('#approval-wait')", "the waiting bar gone")
        print("5 approved: the snippet ran")

        # The approver's own key, to compare with what the asker pinned.
        o.wait("/^[0-9A-F]{4}( [0-9A-F]{4}){7}$/.test("
               "document.querySelector('#my-key .key-fp')?.innerText.trim() || '')", "the approver's own key", 30)
        own = o.js("document.querySelector('#my-key .key-fp').innerText.trim()")
        print("6 the approver's own key:", own)

        # Sent again: denied, with a reason.
        send()
        a.wait("(%s).includes('Waiting for approval')" % WAIT_BAR, "waiting again", 30)
        o.sync_now()
        server_page(o)
        o.wait("!!document.querySelector('#approvals-waiting .approval')", "the second request", 30)
        set_value(o, "#approvals-waiting .approval-reason", "not now")
        o.js("document.querySelector('#approvals-waiting .approval-deny').click()")
        o.wait("!document.querySelector('#approvals-waiting')", "the request denied", 30)
        o.wait("(document.querySelector('#approvals-recent')?.innerText || '').includes('Denied')",
               "the denial in Recent", 30)
        o.assert_clean(7)

    note = a.wait("(() => { const t = document.querySelector('aside.snippets .note')?.innerText || '';"
                  " return t.includes('denied by') ? t : ''; })()", "why it did not run", 40)
    assert "not now" in note, note
    a.wait("!document.querySelector('#approval-wait')", "the waiting bar gone")
    screen = a.js("window.__screen(0)")
    assert screen.count("held-42") == 1 and screen.count("echo held-") == 1, screen
    print("8 denied with a reason: nothing ran, and the page says why:", note)

    # Admin > Activity has the rule changes' section.
    a.admin("Activity")
    a.wait("[...document.querySelectorAll('.settings-page h3')].some(h => h.textContent.trim() == 'Approval rules')",
           "Approval rules in Activity", 30)
    a.close_settings()
    print("9 Admin, Activity lists Approval rules")

    # Keys: the asker pinned the approver's key (here its own, approved from
    # the other browser): the same fingerprint, then marked compared.
    server_page(a)
    a.wait("!!document.querySelector('.approval-keys .key-list .key-row')", "the Keys list", 30)
    k = a.js("""(() => { const r = document.querySelector('.approval-keys .key-list .key-row');
        return {fp: r.querySelector('.key-fp').innerText.trim(),
                state: r.querySelector('.key-state').innerText.trim()}; })()""")
    assert k["state"] == "Seen on this device", k
    assert k["fp"] == own, (k, own)
    a.js("document.querySelector('.approval-keys .key-list .key-action').click()")
    a.wait("document.querySelector('.approval-keys .key-list .key-state')?.innerText.trim() == 'Compared'",
           "marked as compared")
    a.shot("w35-4-keys.png")

    # Compared survives a reload (kept in the sealed copy).
    a.open()
    a.sign_in()
    server_page(a)
    a.wait("document.querySelector('.approval-keys .key-list .key-state')?.innerText.trim() == 'Compared'",
           "Compared after a reload", 30)
    print("10 Keys: the pinned fingerprint matches the approver's own; Compared is kept after a reload")

    a.assert_clean(11)
