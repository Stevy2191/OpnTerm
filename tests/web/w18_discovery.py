# SPDX-License-Identifier: GPL-3.0-or-later
"""Network discovery in the web page (0.4.2, part 5): Scan network… in a
workspace's menu opens the Discovery tab; the server scans this machine
(the fixtures' ports) and the device shows with its open ports, the
bridge-networking note, and the saved hosts it already is; the person's
own name, type and notes are kept by the server; the table is exported
as CSV and JSON; Add as host puts it in the vault, and Connect opens a
terminal to it; Admin shows the discovery switches and Allow discovery;
and a member without Allow discovery gets no Scan network…."""
import csv
import glob
import json
import os
import shutil
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import OUT, URL, VISIBLE, Browser  # noqa: E402

H1 = "document.querySelector('h1')?.innerText"
ACTIVE = VISIBLE + "[0]"
ROW = "document.querySelector('.disc-row[data-addr=\"127.0.0.1\"]')"
DETAILS = "document.querySelector('#disc-details')"
MEMBER = "member@example.com"
MEMBER_PASSWORD = "the member's master password"

downloads = os.path.join(OUT, "w18-downloads")
shutil.rmtree(downloads, ignore_errors=True)
os.makedirs(downloads)


def fill(b, selector, value, index=0):
    b.js("""(() => { const e = document.querySelectorAll(%s)[%d];
        e.value = %s; e.dispatchEvent(new Event('input', {bubbles: true})); })()"""
         % (json.dumps(selector), index, json.dumps(value)))


def ws_menu(b):
    """The workspace's menu items (opened, read, closed)."""
    b.js("window.__context(document.querySelector('.ws-head'))")
    b.wait("!!document.querySelector('.menu')", "the workspace's menu")
    items = b.js("[...document.querySelectorAll('.menu .menu-item')].map(x => x.innerText.trim())")
    b.js("document.dispatchEvent(new KeyboardEvent('keydown', {key: 'Escape', bubbles: true}))")
    b.js("document.querySelector('.menu') && document.body.click()")
    return items


def downloaded(before):
    end = time.time() + 20
    while time.time() < end:
        new = [p for p in glob.glob(os.path.join(downloads, "*")) if p not in before
               and not p.endswith(".crdownload")]
        if new:
            return new[0]
        time.sleep(0.2)
    raise AssertionError("no download")


def settled(b):
    b.js("new Promise(r => setTimeout(r, 100))", await_promise=True)
    b.wait("document.querySelector('.admin')?.dataset.busy == 'false'", "the admin area to settle", 60)


with Browser(1400, 950) as b:
    b.call("Browser.grantPermissions", origin=URL,
           permissions=["clipboardReadWrite", "clipboardSanitizedWrite"])
    b.open()
    b.sign_in()

    # An admin may scan: Scan network… in the workspace's menu (once the
    # server said so).
    end = time.time() + 20
    while "Scan network…" not in ws_menu(b):
        assert time.time() < end, "no Scan network… for the admin"
        time.sleep(0.3)
    b.menu(".ws-head", "Scan network…")
    b.wait("!!document.querySelector('.discovery-tab.current')", "the Discovery tab")
    b.wait(f"{H1} == 'Discovery'", "the Discovery page")
    b.wait("!!document.querySelector('#disc-targets')", "the scan bar")
    note = b.js("document.querySelector('.bridge-note')?.innerText || ''")
    assert "bridge network" in note, note
    # Nothing to fill in: no port field, no squares and no chips before a scan.
    assert not b.js("!!document.querySelector('#disc-ports')"), "a port field shows"
    assert not b.js("!!document.querySelector('#disc-squares, #disc-chips')")
    assert b.js("!!document.querySelector('#disc-options')")
    print("1 Scan network… opens the Discovery tab, with the bridge note and no port field")

    # Options reveals the port choices, the same as the app's: Everything
    # useful (the default) and My own ports, whose field shows only then.
    b.js("document.querySelector('#disc-options').click()")
    b.wait("!!document.querySelector('.disc-presets')", "the options")
    assert not b.js("!!document.querySelector('#disc-ports')"), "a port field shows"
    labels = b.js("[...document.querySelectorAll('.disc-presets .seg')].map(x => x.innerText.trim())")
    assert labels == ["Everything useful", "My own ports"], labels
    on = lambda: b.js("[...document.querySelectorAll('.disc-presets .seg.on')].map(x => x.dataset.preset)")
    preset = lambda key: b.js(f"document.querySelector('.disc-presets .seg[data-preset=\"{key}\"]').click()")
    assert on() == ["useful"], on()
    tips = b.js("[...document.querySelectorAll('.disc-presets .seg')].map(x => x.title)")
    assert "22 SSH, 23 Telnet" in tips[0] and "at most 16 addresses" in tips[1], tips
    preset("custom")
    assert on() == ["custom"], on()
    preset("useful")
    assert on() == ["useful"], on()
    # All ports, typed as own ports: more than 16 addresses is refused,
    # inline, and nothing starts.
    preset("custom")
    b.wait("!!document.querySelector('#disc-ports')", "the port field")
    fill(b, "#disc-ports", "1-65535")
    assert on() == ["custom"], on()
    fill(b, "#disc-targets", "10.0.0.0/24")
    b.js("document.querySelector('#disc-scan').click()")
    b.wait("(document.querySelector('.banner.err')?.innerText || '').includes('this range has 254')",
           "the All ports address limit")
    err = b.js("document.querySelector('.banner.err').innerText")
    assert "All ports scans at most 16 addresses at a time; this range has 254." in err, err
    assert not b.js("!!document.querySelector('.modal.confirm')")
    # A small target asks first, with the estimate; cancelling starts nothing.
    b.js("document.querySelector('.banner.err .link').click()")
    fill(b, "#disc-targets", "10.0.0.1-10.0.0.4")
    b.js("window.__autoconfirm = false; window.__asked.length = 0")
    b.js("document.querySelector('#disc-scan').click()")
    b.wait("!!document.querySelector('.modal.confirm')", "the All ports confirmation")
    asked = b.js("window.__asked[0]")
    assert asked.startswith("Scan all ports?") and \
        "All ports on 4 addresses: about 28 minutes. Some firewalls treat a full scan as an attack. Scan?" in asked, asked
    b.js("document.querySelector('.modal.confirm .confirm-no').click()")
    b.wait("!document.querySelector('.modal.confirm')", "the confirmation closed")
    b.js("window.__autoconfirm = true")
    assert not b.js("(document.querySelector('#disc-progress-text')?.innerText || '').length"), "a scan started"
    assert not b.js("!!document.querySelector('.banner.err')")
    print("1b port choices, and 1-65535 as own ports: at most 16 addresses, and a confirmation with its estimate")

    # A scan of this machine: the SSH and Telnet fixtures' ports.
    fill(b, "#disc-targets", "127.0.0.1")
    fill(b, "#disc-ports", "2222, 2323")
    b.js("document.querySelector('#disc-scan').click()")
    b.wait("/scanned/.test(document.querySelector('#disc-progress-text')?.innerText || '')",
           "the scan to finish", 90)
    b.wait(f"!!{ROW}", "this machine in the table")
    row = b.js(f"{ROW}.innerText")
    assert "port 2222" in row and "port 2323" in row, row
    # A green square for it, a chip for its type, and words (not numbers)
    # in What it offers.
    assert b.js("!!document.querySelector('#disc-squares .sq.answered[data-addr=\"127.0.0.1\"]')"), "no green square"
    chips = b.js("[...document.querySelectorAll('#disc-chips .chip')].map(x => x.innerText.trim())")
    assert len(chips) >= 2 and chips[0].startswith("All"), chips
    status = b.js("document.querySelector('#disc-progress-text').innerText")
    assert status.startswith("1 device") and "scanned" in status, status
    # A chip lists only its type and dims the other squares; again clears.
    chip = "document.querySelectorAll('#disc-chips .chip')[1]"
    b.js(f"{chip}.click()")
    b.wait(f"{chip}.classList.contains('on')", "the chip chosen")
    assert b.js("document.querySelectorAll('#disc-squares .sq.dim').length") > 0
    assert b.js(f"!!{ROW}")
    b.js(f"{chip}.click()")
    b.wait("document.querySelectorAll('#disc-squares .sq.dim').length == 0", "the chip cleared")
    assert "Saved as kbd-only" in row, row
    lines = b.js("document.querySelector('.disc-lines')?.innerText || ''")
    assert "First scan of this network" in lines, lines
    group = b.js("document.querySelector('.disc-group')?.innerText")
    assert "127.0.0.0/24" in group, group
    # Laid out as in the app: the network box, Scan, Options, the filter,
    # Columns and Export on one line; the squares beside the chips; then the
    # table, which shows without scrolling.
    box = lambda sel: b.js("(() => { const r = document.querySelector(%s).getBoundingClientRect();"
                           " return [r.left, r.top, r.right, r.bottom]; })()" % json.dumps(sel))
    b.js("document.querySelector('#disc-options').click()")
    b.wait("!document.querySelector('#disc-options-panel')", "the options closed")
    bar = [box(s) for s in ("#disc-targets", "#disc-scan", "#disc-options", "#disc-filter",
                            "#disc-columns", "#disc-export")]
    middles = [(r[1] + r[3]) / 2 for r in bar]
    assert max(middles) - min(middles) < 4, middles
    assert all(x[2] <= y[0] for x, y in zip(bar, bar[1:])), bar
    squares, chips_at, row_at = box("#disc-squares"), box("#disc-chips"), box(".disc-row")
    assert squares[2] <= chips_at[0] and abs(squares[1] - chips_at[1]) < 30, (squares, chips_at)
    assert row_at[3] < b.js("innerHeight"), row_at
    # The app's columns: the MAC address and when it was seen are under
    # Columns; the choice stays after a reload of the page.
    heads = lambda: b.js("[...document.querySelectorAll('.disc-table thead th')].map(x => x.className)")
    assert "col-type" in heads() and "col-ports" in heads() and "col-mac" not in heads(), heads()
    b.js("document.querySelector('#disc-columns').click()")
    b.wait("!!document.querySelector('.disc-columns-menu input[data-column=mac]')", "the list of columns")
    assert b.js("document.querySelector('.disc-columns-menu input[data-column=name]').disabled")
    b.js("document.querySelector('.disc-columns-menu input[data-column=mac]').click()")
    b.wait("!!document.querySelector('.disc-table th.col-mac')", "the MAC address column")
    assert "mac" not in b.js("JSON.parse(localStorage.getItem('opnterm.discovery-columns')).hidden")
    b.js("document.querySelector('.disc-columns-menu input[data-column=mac]').click()")
    b.wait("!document.querySelector('.disc-table th.col-mac')", "the MAC address column gone")
    b.js("document.querySelector('#disc-columns').click()")
    b.wait("!document.querySelector('.disc-columns-menu')", "the list of columns closed")
    print("2b laid out as in the app, with its Columns")
    b.shot("w18-1-scan.png")
    print("2 a scan of this machine: its ports, its network, and that it is a saved host")

    # Its details: the hosts it already is.
    b.js(f"{ROW}.click()")
    b.wait(f"!!{DETAILS}", "the details")
    known = b.js("[...document.querySelectorAll('.known-host')].map(x => x.innerText)")
    assert known == ["kbd-only (Lab)", "modern (Lab)", "modern-key (Lab)", "telnet-direct (Lab)",
                     "tmux-box (Lab)"], known
    assert "Open ports" in b.js(f"{DETAILS}.innerText")
    assert "port 2222" in b.js(f"{DETAILS}.innerText")
    assert b.js("!!document.querySelector('#disc-all-ports')")
    print("3 the details name the saved hosts it is:", ", ".join(known))

    # The person's own name, type and notes, kept by the server.
    fill(b, "#disc-name", "Fixture box")
    b.js("""(() => { const s = document.querySelector('#disc-kind'); s.value = 'linux_server';
        s.dispatchEvent(new Event('change', {bubbles: true})); })()""")
    fill(b, "#disc-notes", "the test fixtures")
    b.js("document.querySelector('#disc-save').click()")
    b.wait(f"({ROW}?.innerText || '').includes('Fixture box')", "the new name in the table")
    assert "Linux server" in b.js(f"{ROW}.innerText")
    # Shown again from the server: pick the remembered network.
    net = b.js("[...document.querySelector('#disc-show').options].find(o => o.value)?.value")
    assert net, "no remembered network"
    b.js("""(() => { const s = document.querySelector('#disc-show'); s.value = %s;
        s.dispatchEvent(new Event('change', {bubbles: true})); })()""" % json.dumps(net))
    b.wait("document.querySelector('.disc-inventory')?.dataset.shown == %s" % json.dumps(net),
           "the network shown")
    assert "(1 device)" in b.js("document.querySelector('#disc-show').selectedOptions[0].text")
    b.wait(f"({ROW}?.innerText || '').includes('Fixture box')", "the name, from the server")
    b.js(f"{ROW}.click()")
    b.wait("document.querySelector('#disc-notes')?.value == 'the test fixtures'", "the notes, from the server")
    assert b.js("document.querySelector('#disc-kind').value") == "linux_server"
    print("4 a name, type and notes for the device, kept by the server")

    # The network box opens a list of the networks on focus, with the
    # remembered ones (this machine's scan), selects its text, closes on
    # Escape, and an entry fills the box.
    b.js("document.querySelector('#disc-targets').focus()")
    b.wait("!!document.querySelector('#disc-nets .disc-net')", "the list of networks")
    assert b.js("(() => { const i = document.querySelector('#disc-targets');"
                " return i.selectionStart === 0 && i.selectionEnd === i.value.length && i.value.length > 0; })()"), \
        "the box's text is not selected"
    listed = b.js("[...document.querySelectorAll('#disc-nets .disc-net')].map(x => x.dataset.net)")
    assert "127.0.0.0/24" in listed, listed
    b.js("document.querySelector('#disc-targets').dispatchEvent(new KeyboardEvent('keydown', {key: 'Escape', bubbles: true}))")
    b.wait("!document.querySelector('#disc-nets')", "the list closed on Escape")
    b.js("document.querySelector('#disc-targets').click()")
    b.wait("!!document.querySelector('#disc-nets .disc-net[data-net=\"127.0.0.0/24\"]')", "the list opened on click")
    b.js("document.querySelector('#disc-nets .disc-net[data-net=\"127.0.0.0/24\"]').click()")
    b.wait("document.querySelector('#disc-targets').value == '127.0.0.0/24'", "the entry in the box")
    assert not b.js("!!document.querySelector('#disc-nets')")
    # From the keyboard: Down highlights an entry, Return picks it.
    key = lambda k: b.js("document.querySelector('#disc-targets').dispatchEvent("
                         "new KeyboardEvent('keydown', {key: %s, bubbles: true, cancelable: true}))" % json.dumps(k))
    b.js("document.querySelector('#disc-targets').click()")
    b.wait("!!document.querySelector('#disc-nets')", "the list reopened")
    fill(b, "#disc-targets", "127.0.0.1")
    key("ArrowDown")
    b.wait("document.querySelector('#disc-targets').getAttribute('aria-activedescendant') == 'disc-net-0'",
           "the first entry highlighted")
    first = b.js("document.querySelector('#disc-net-0').dataset.net")
    key("Enter")
    b.wait("document.querySelector('#disc-targets').value == %s" % json.dumps(first), "the entry picked")
    assert not b.js("!!document.querySelector('#disc-nets')")
    fill(b, "#disc-targets", "127.0.0.1")
    print("4b the network box lists the remembered networks; an entry fills it")

    # Export, made in the tab.
    b.call("Browser.setDownloadBehavior", behavior="allowAndName", downloadPath=downloads)
    before = glob.glob(os.path.join(downloads, "*"))
    b.js("document.querySelector('#disc-export').click()")
    b.wait("!!document.querySelector('#disc-export-csv') && !!document.querySelector('#disc-export-json')",
           "both export files")
    b.js("document.querySelector('#disc-export-csv').click()")
    path = downloaded(before)
    with open(path, newline="") as f:
        rows = list(csv.reader(f))
    head = rows[0]
    assert head[:5] == ["Type", "Name", "System", "Maker", "IP address"], head
    assert "Open ports" in head and "Status" in head, head
    name, ip = head.index("Name"), head.index("IP address")
    assert any(r[name] == "Fixture box" and r[ip] == "127.0.0.1" for r in rows[1:]), rows
    # The Open ports column holds numbers, not the words of What it offers.
    ports = head.index("Open ports")
    assert any("2222" in r[ports] for r in rows[1:]), rows
    before = glob.glob(os.path.join(downloads, "*"))
    b.js("document.querySelector('#disc-export').click()")
    b.wait("!!document.querySelector('#disc-export-json')", "the export menu")
    b.js("document.querySelector('#disc-export-json').click()")
    with open(downloaded(before)) as f:
        devices = json.load(f)
    assert devices[0]["ip"] == "127.0.0.1" and 2222 in devices[0]["open_ports"], devices
    assert devices[0]["user_notes"] == "the test fixtures", devices
    print("5 exported as CSV and JSON")

    # Add as host: into the vault, in the workspace whose menu opened the tab.
    b.js("document.querySelector('#disc-add').click()")
    b.dialog("Add as host")
    assert b.js("document.querySelector('#add-device-name').value") == "Fixture box"
    fill(b, "#add-device-name", "found-ssh")
    fill(b, "#add-device-port", "2222")
    b.save()
    b.wait("!document.querySelector('.modal')", "the host added")
    b.wait("!!window.__row('found-ssh')", "the new host in the sidebar")
    b.wait("[...document.querySelectorAll('.known-host')].some(x => x.innerText == 'found-ssh (Lab)')",
           "the new host among the device's hosts")
    print("6 Add as host: found-ssh in Lab")

    # Connect: the saved SSH host at its address opens.
    b.click(".disc-connect", "Connect (SSH)")
    # found-ssh has no saved credential: signed in for this connection.
    b.wait("document.querySelector('.dialog')?.innerText.includes('Sign in to found-ssh')",
           "the sign-in dialog", 30)
    b.js("""(() => { const i = document.querySelectorAll('.dialog input');
        i[0].value = 'opnterm'; i[1].value = 'opnterm';
        document.querySelector('.dialog form').requestSubmit(); })()""")
    b.wait("document.querySelector('.dialog')?.innerText.includes('First connection') "
           "|| (" + ACTIVE + "?.querySelector('.xterm-rows')?.innerText || '').includes('$')",
           "the host key or the prompt", 30)
    if b.js("!!document.querySelector('.dialog')"):
        b.click(".dialog button", "Trust and connect")
    b.wait(ACTIVE + "?.querySelector('.xterm-rows')?.innerText.includes('$')", "the prompt", 30)
    print("7 Connect opens a terminal to found-ssh")

    # The admin's side: the switches and Allow discovery.
    b.admin("Features")
    settled(b)
    assert b.js("document.querySelector('#discovery-enabled').checked")
    assert not b.js("document.querySelector('#discovery-shared').checked")
    assert not b.js("document.querySelector('#discovery-scheduled').checked")
    assert "Passive listening is off" in b.js("document.querySelector('#discovery-capture').innerText")
    b.close_settings()

    # A member without Allow discovery: no Scan network….
    b.admin("Invites")
    settled(b)
    b.js("document.querySelector('#create-invite').click()")
    web = b.wait("document.querySelector('#invite-web')?.value", "the invite link")
    b.close_settings()
    b.settings("Sign out")
    b.wait("!!document.querySelector('input[autocomplete=username]')", "the sign-in screen")
    b.call("Page.navigate", url=web)
    b.wait(f"({H1} || '').startsWith('Create')", "the invite's create screen")
    fill(b, "input[autocomplete=username]", MEMBER)
    fill(b, "input[type=password]", MEMBER_PASSWORD, 0)
    fill(b, "input[type=password]", MEMBER_PASSWORD, 1)
    b.js("document.querySelector('form button[type=submit]').click()")
    b.wait(f"{H1} == 'Save your recovery key'", "the recovery key", 60)
    b.js("document.querySelector('label.check input').click()")
    b.click("button", "Continue")
    b.wait("!!document.querySelector('.ws-head')", "the member's workspace", 30)
    b.wait("!document.querySelector('.signin-anim')", "the animation to end")
    b.js("document.querySelector('.dialog button.secondary')?.click()")
    # The server's answer has come (the page asks once the vault shows).
    time.sleep(2)
    items = ws_menu(b)
    assert "Import SSH config…" in items, items
    assert "Scan network…" not in items, items
    assert not b.js("!!document.querySelector('.discovery-tab')")
    print("8 a member without Allow discovery: no Scan network…")

    # The admin allows them: Discovery in Users.
    b.settings("Sign out")
    b.wait("!!document.querySelector('input[autocomplete=username]')", "the sign-in screen")
    b.open()
    b.sign_in()
    b.admin("Users")
    settled(b)
    row = f"document.querySelector('tr.user[data-email=\"{MEMBER}\"]')"
    b.wait(f"!!{row}?.querySelector('.allow-discovery')", "Allow discovery")
    assert not b.js(f"{row}.querySelector('.allow-discovery').checked")
    b.js(f"{row}.querySelector('.allow-discovery').click()")
    settled(b)
    b.wait(f"{row}.querySelector('.allow-discovery').checked", "the member allowed")
    b.shot("w18-2-users.png")
    b.close_settings()
    print("9 the admin allows the member in Users")

    b.assert_clean("10")
