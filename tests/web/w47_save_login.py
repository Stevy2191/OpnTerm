# SPDX-License-Identifier: GPL-3.0-or-later
"""A host saved without a login: the Dashboard says at once that the server
can't check it and offers to save one; the sign-in question saves what was
typed once it worked, so the next terminal asks nothing and the server
checks the host."""
import json
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import VISIBLE, Browser  # noqa: E402

ACTIVE = VISIBLE + "[0]"
TARGET = "opnterm@127.0.0.1:2222"


def search(b, text):
    b.js("""(() => { const i = document.querySelector('#host-search'); i.focus();
        i.value = %s; i.dispatchEvent(new Event('input', {bubbles: true})); })()""" % json.dumps(text))


def tab(name):
    return ("[...document.querySelectorAll('.tabstrip .tab')]"
            ".find(t => (t.querySelector('.tab-title')?.innerText || '').trim() == %s)" % json.dumps(name))


CARD = ("[...document.querySelectorAll('.unchecked-row')]"
        ".find(c => c.innerText.includes(%s))" % json.dumps(TARGET))


def sign_in_question(b):
    b.wait("document.querySelector('.dialog')?.innerText.includes('Sign in to')", "the sign-in question")
    return b.js("[...document.querySelectorAll('.save-login .seg')].map(x => [x.innerText, x.classList.contains('on')])")


def answer(b, password):
    b.js("""(() => { const i = document.querySelectorAll('.dialog input');
        i[0].value = 'opnterm'; i[1].value = %s; document.querySelector('.dialog form').requestSubmit(); })()""" % json.dumps(password))


def connected(b):
    b.wait("document.querySelector('.dialog')?.innerText.includes('First connection') || "
           "(" + ACTIVE + "?.querySelector('.xterm-rows')?.innerText || '').includes('$')",
           "the host key or the prompt", 30)
    if b.js("!!document.querySelector('.dialog')"):
        b.click(".dialog button", "Trust and connect")
    b.wait(ACTIVE + "?.querySelector('.xterm-rows')?.innerText.includes('$')", "the prompt", 30)


with Browser(1300, 800) as b:
    b.open()
    b.sign_in()
    # A host with an address and a user name, and no password.
    search(b, TARGET)
    b.wait("!!document.querySelector('.quick-connect')", "the quick connect offer")
    b.js("document.querySelector('#host-search').dispatchEvent("
         "new KeyboardEvent('keydown', {key: 'Enter', bubbles: true}))")
    assert sign_in_question(b) == [], "a host that is not saved offered to save its login"
    answer(b, "opnterm")
    connected(b)
    b.js("window.__context(%s)" % tab(TARGET))
    b.js("window.__item('Save as host…')")
    b.wait("!!window.__top()?.querySelector('input')", "the host editor")
    b.save()
    b.wait("!!window.__row(%s)" % json.dumps(TARGET), "the saved host")
    print("1 a host saved without a password")

    b.js("[...document.querySelectorAll('.tabstrip .tab')][0].click()")
    text = b.wait(CARD + "?.innerText", "its card", 30)
    assert "No login is saved for this host" in text and "Save its login" in text, text
    assert "network rules" not in text, text
    b.shot("w47-card.png")
    print("2 the Dashboard says why at once, and offers to save the login")

    b.row_menu(TARGET, "Open terminal")
    choices = sign_in_question(b)
    # It was saved as one that asks each time, so nothing is saved unasked.
    assert choices == [["This host", False], ["Don’t save", True]], choices
    b.click(".save-login .seg", "This host")
    b.shot("w47-question.png")
    answer(b, "wrong-password")
    b.wait(ACTIVE + "?.innerText.includes('refused the sign-in')", "the refusal", 30)
    b.row_menu(TARGET, "Open terminal")
    assert sign_in_question(b), "a refused login was saved"
    b.click(".save-login .seg", "This host")
    answer(b, "opnterm")
    connected(b)
    print("3 a wrong password is not saved; a right one is")

    b.row_menu(TARGET, "Open terminal")
    connected(b)
    print("4 the next terminal asks nothing")

    b.js("[...document.querySelectorAll('.tabstrip .tab')][0].click()")
    b.wait("!" + CARD, "the server's check", 100)
    b.shot("w47-checked.png")
    print("5 the server checks the host now")
    b.sync_now()
    b.assert_clean("6")
print("w47_save_login passed")
