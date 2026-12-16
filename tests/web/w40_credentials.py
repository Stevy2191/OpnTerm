# SPDX-License-Identifier: GPL-3.0-or-later
"""The Credentials page (page 4): a key made with Generate new key (Ed25519
only, for speed) is saved without ever showing the private key, its public
key is on the detail and Copy puts only that on the clipboard; Notes are
kept; the Install on a host picker lists the workspace's SSH hosts; the
search narrows the list; Delete moves to the next row."""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import URL, Browser  # noqa: E402



with Browser(1300, 900) as b:
    b.call("Browser.grantPermissions", origin=URL,
           permissions=["clipboardReadWrite", "clipboardSanitizedWrite"])
    b.open()
    b.sign_in()
    b.credentials()

    # New credential: a generated Ed25519 key, with notes.
    b.js("document.querySelector('#cred-new').click()")
    b.dialog("New credential")
    b.js("window.__set('Name', 'Generated key')")
    b.js("window.__set('Username', 'opnterm')")
    b.js("window.__seg('Signs in with', 'Key')")
    b.wait("!!document.querySelector('#generate-key')", "Generate new key")
    b.js("document.querySelector('#generate-key').click()")
    b.wait("document.querySelector('.key-note.generated')?.innerText.startsWith('✓ ED25519 SHA256:')",
           "the key generated", 30)
    # The private key is not shown anywhere in the editor.
    assert not b.js("document.body.innerText.includes('PRIVATE KEY')"), "the private key is shown"
    assert b.js("document.querySelector('.credential-editor textarea.mono').value") == ""
    assert b.js("window.__top().innerText.includes('Generated on this device. "
                "Copy the public key or install it on hosts afterwards.')")
    b.js("(() => { const t = [...window.__top().querySelectorAll('textarea')].pop();"
         " t.value = 'kept in the vault'; t.dispatchEvent(new Event('input', {bubbles: true})); })()")
    b.save()
    b.wait("!document.querySelector('.modal')", "the editor closed")
    b.wait("[...document.querySelectorAll('.cred-item .cred-name')].some(x => x.innerText == 'Generated key')",
           "the credential in the list")
    b.js("[...document.querySelectorAll('.cred-item')].find(r => r.querySelector('.cred-name').innerText == 'Generated key').click()")
    b.wait("document.querySelector('#cred-title')?.innerText == 'Generated key'", "its detail")
    pub = b.wait("document.querySelector('#cred-public-key')?.innerText", "the public key")
    assert pub.startswith("ssh-ed25519 ") and pub.endswith(" opnterm@opnterm"), pub
    sub = b.js("[...document.querySelectorAll('.cred-item')].find(r => r.querySelector('.cred-name').innerText == 'Generated key')"
               ".querySelector('.cred-sub').innerText")
    assert sub.startswith("Key · ED25519 · Not used"), sub
    assert "kept in the vault" in b.js("document.querySelector('.cred-notes').innerText")
    labels = b.js("[...document.querySelectorAll('.cred-rows dt')].map(x => x.innerText)")
    assert labels == ["Username", "Signs in with", "Public key", "Notes"], labels

    # Copy: only the public key reaches the clipboard.
    b.js("document.querySelector('#cred-copy').click()")
    b.wait("document.querySelector('.toast')?.innerText.includes('Public key copied')", "the copy note")
    clip = b.js("navigator.clipboard.readText()", await_promise=True)
    assert clip == pub, clip

    # Install on a host…: the workspace's SSH hosts.
    b.js("document.querySelector('#cred-install').click()")
    b.dialog("Install on a host")
    hosts = b.js("[...window.__top().querySelectorAll('.install-host .cred-name')].map(x => x.innerText)")
    assert "modern" in hosts, hosts
    b.js("window.__top().querySelector('.modal-foot button').click()")
    b.wait("!document.querySelector('.modal')", "the picker closed")

    # The filter and the search.
    b.js("[...document.querySelectorAll('.cred-page .seg')].find(x => x.innerText.trim() == 'Keys').click()")
    # Every row left is a key (the fixture's own key and the generated one).
    b.wait("(() => { const r = [...document.querySelectorAll('.cred-item')];"
           " return r.length >= 2 && r.every(x => x.innerText.includes('Key \u00b7')); })()",
           "the Keys filter")
    b.js("[...document.querySelectorAll('.cred-page .seg')].find(x => x.innerText.trim() == 'All').click()")
    b.js("(() => { const i = document.querySelector('.cred-search'); i.value = 'generated';"
         " i.dispatchEvent(new Event('input', {bubbles: true})); })()")
    b.wait("document.querySelectorAll('.cred-item').length == 1", "the search")
    b.js("(() => { const i = document.querySelector('.cred-search'); i.value = '';"
         " i.dispatchEvent(new Event('input', {bubbles: true})); })()")
    b.wait("document.querySelectorAll('.cred-item').length >= 2", "the search cleared")

    # Delete: asked, then the page moves to another row.
    b.js("window.__autoconfirm = true")
    b.js("[...document.querySelectorAll('.cred-item')].find(r => r.querySelector('.cred-name').innerText == 'Generated key').click()")
    b.wait("document.querySelector('#cred-title')?.innerText == 'Generated key'", "its detail")
    b.js("[...document.querySelectorAll('.cred-actions button')].find(x => x.innerText.trim() == 'Delete').click()")
    b.wait("![...document.querySelectorAll('.cred-item .cred-name')].some(x => x.innerText == 'Generated key')",
           "the credential deleted")
    b.wait("!!document.querySelector('#cred-title') && document.querySelector('#cred-title').innerText != 'Generated key'",
           "the next row picked")
    print("1 Generate (Ed25519), the public key, Copy, Install's host list, the filter, search and Delete")
    b.assert_clean("2")
