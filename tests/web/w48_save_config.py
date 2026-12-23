# SPDX-License-Identifier: GPL-3.0-or-later
"""Saving switch configs (#161): Save config with nowhere to save to leads
to the setting; the folder's Save configs to (an SFTP destination, a folder
in it and a name) and its enable password reach the switches in it; Save
configs asks, saves each one, and the second time says it is unchanged; a
changed config is saved again; an SMB destination becomes a download; and
neither the config nor the password is in the run's output."""
import json
import os
import subprocess
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import Browser  # noqa: E402
from fake_switch import ENABLE, FakeSwitch  # noqa: E402

FOLDER = "w48-%d" % os.getpid()
SWITCHES = [FakeSwitch("core-sw-01"), FakeSwitch("edge-sw-02")]
SECRETS = [ENABLE, "$1$made", "hostname ", "switchport"]


def on_host(cmd):
    return subprocess.run(["docker", "exec", "-u", "opnterm", "opnterm-sshd-modern", "sh", "-c",
                           "cd /home/opnterm; " + cmd], capture_output=True, text=True).stdout.strip()


def closed(b, what):
    b.wait("!document.querySelector('.modal')", what)


def add_destination(b, name, smb):
    b.click(".settings-page button", "New destination…")
    b.dialog("New destination")
    b.js("window.__set('Name', %s)" % json.dumps(name))
    if smb:
        b.js("""(() => { const i = document.querySelector('#dest-server');
            i.value = 'smb://nas.example.com/backups';
            i.dispatchEvent(new Event('input', {bubbles: true}));
            i.dispatchEvent(new Event('change', {bubbles: true})); })()""")
        b.wait("document.querySelector('#dest-share')?.value == 'backups'", "the share")
    else:
        b.js("window.__seg('Saves to', 'SFTP on a host')")
        b.wait("!!document.querySelector('#dest-host')", "the host field")
        b.js("window.__pick('Host', 'modern')")
        b.js("window.__set('Folder', %s)" % json.dumps(FOLDER))
    b.save()
    b.wait("!document.querySelector('.destination-editor')", "the editor to close")


def outcome(b, runs, timeout=60):
    """The newest run's outcome, once there are `runs` and it has ended."""
    end = time.time() + timeout
    while time.time() < end:
        if b.js("(document.querySelector('.dialog')?.innerText || '').includes('Trust and connect')"):
            b.click(".dialog button", "Trust and connect")
        n = b.js("document.querySelectorAll('#run-list .run-row').length")
        o = b.js("document.querySelector('#run-outcome')?.innerText || ''")
        if n == runs and o and "unning" not in o:
            return o
        time.sleep(0.2)
    raise AssertionError("no outcome: %s" % b.js("document.querySelector('.runs-page')?.innerText"))


def logs(b):
    out = []
    for i in range(b.js("document.querySelectorAll('#run-targets .run-target').length")):
        b.js("document.querySelectorAll('#run-targets .run-target')[%d].click()" % i)
        time.sleep(0.2)
        out.append(b.js("document.querySelector('#run-log').innerText"))
    for log in out:
        for s in SECRETS:
            assert s not in log, (s, log)
    return out


def save_configs(b, question):
    b.row_menu("ATS", "Save configs…")
    b.wait("(document.querySelector('.dialog')?.innerText || '').includes(%s)" % json.dumps(question), "the question")
    b.click(".dialog button", "Save config" if "1 switch" in question else "Save configs")


with Browser(1300, 900) as b:
    b.open()
    b.sign_in()
    b.open_settings("Backup destinations")
    add_destination(b, "Lab SFTP", smb=False)
    add_destination(b, "NAS", smb=True)
    b.close_settings()

    b.js("document.querySelector('.ws-head .plus').click()")
    b.dialog("New folder")
    b.js("window.__set('Name', 'ATS')")
    b.save()
    closed(b, "the folder saved")
    for s in SWITCHES:
        b.row_menu("ATS", "New host")
        b.dialog("New host")
        b.js("window.__seg('Protocol', 'Telnet')")
        b.js("window.__set('Name', %s)" % json.dumps(s.name))
        b.js("window.__set('Address', '127.0.0.1')")
        b.js("window.__set('Port', '%d')" % s.port)
        b.save()
        closed(b, "the switch saved")
    print("1 two switches in a folder, and two destinations")

    # Nowhere to save to yet: the message leads to the setting.
    b.row_menu("core-sw-01", "Save config")
    b.wait("(document.querySelector('.dialog')?.innerText || '').includes('Choose where configs are saved first.')",
           "what is missing")
    b.shot("w48-1-not-set.png")
    b.click(".dialog button", "Choose now")
    b.wait("!!window.__top()?.querySelector('.save-configs')", "the editor at the setting")
    b.cancel()
    closed(b, "the editor closed")
    # No switch is known in the folder: its device type says so.
    b.row_menu("ATS", "Save configs…")
    b.wait("(document.querySelector('.dialog')?.innerText || '').includes('No switches to save')", "no switches")
    b.click(".dialog button", "Choose now")
    b.wait("!!window.__top()?.querySelector('.save-configs')", "the folder's editor at the setting")
    b.js("window.__pick('Device type', 'Cisco IOS')")
    b.js("window.__pick('Save configs to', 'Lab SFTP')")
    b.wait("!!document.querySelector('.config-folder')", "the folder and the name")
    b.js("window.__set('Folder in it', '../up')")
    b.wait("window.__top().innerText.includes('Give a folder inside the destination')", "a bad folder told")
    b.js("window.__set('File name', '{date}.cfg')")
    b.wait("window.__top().innerText.includes('needs {host}')", "a bad name told")
    b.js("window.__set('Folder in it', 'Switch Configs/ATS')")
    b.js("window.__set('File name', '{host} {date}_{time}.cfg')")
    b.wait("window.__top().innerText.includes('For example core-sw-01 ')", "the example")
    b.shot("w48-2-setting.png")
    b.save()
    closed(b, "the folder's settings saved")
    print("2 the messages lead to the setting, which checks what is typed")

    save_configs(b, "Save the configs of 2 switches?")
    o = outcome(b, 1)
    got = logs(b)
    assert all("The switch refused the enable password. Set it as the host's sudo password." in x for x in got), got
    assert on_host("find '%s' -type f" % FOLDER) == ""
    print("3 without the enable password each switch says so:", o)

    b.row_menu("ATS", "Folder settings…")
    b.wait("!!window.__top()", "the folder's settings")
    b.js("window.__set('Sudo password', %s)" % json.dumps(ENABLE))
    b.save()
    closed(b, "the password saved")
    save_configs(b, "Save the configs of 2 switches?")
    assert outcome(b, 2) == "Done", logs(b)
    got = logs(b)
    assert all("Saved Switch Configs/ATS/" in x for x in got), got
    b.shot("w48-3-saved.png")
    saved = on_host("find '%s' -type f | sort" % FOLDER).splitlines()
    assert len(saved) == 2 and saved[0].startswith(FOLDER + "/Switch Configs/ATS/core-sw-01 2"), saved
    text = on_host("cat '%s'" % saved[0])
    assert text.startswith("!\nhostname core-sw-01\n") and text.endswith("\nend"), text[:200]
    assert "--More--" not in text and "Last configuration" not in text and text.count("interface ") == 24, text
    print("4 both saved, whole:", saved)

    time.sleep(1.1)  # another {time}
    SWITCHES[1].vlan = 20
    save_configs(b, "Save the configs of 2 switches?")
    assert outcome(b, 3) == "Done", logs(b)
    got = logs(b)
    assert "Unchanged since " in got[0] and "Saved " in got[1], got
    assert len(on_host("find '%s' -type f" % FOLDER).splitlines()) == 3
    b.shot("w48-4-unchanged.png")
    print("5 only the changed one is saved again")

    # Run again asks the same question.
    b.js("document.querySelector('#run-again').click()")
    b.wait("(document.querySelector('.dialog')?.innerText || '').includes('Save the configs of 2 switches?')",
           "Run again's question")
    b.click(".dialog button", "Save configs")
    outcome(b, 4)
    assert all("Unchanged since " in x for x in logs(b))
    print("6 Run again saves them again")

    # A share the page can't reach: a download.
    b.row_menu("core-sw-01", "Edit…")
    b.wait("!!window.__top()", "the host editor")
    b.js("window.__tab('Terminal')")
    b.wait("window.__top().innerText.includes('Switch Configs/ATS/{host}')", "what it gets from the folder")
    b.js("window.__pick('Save configs to', 'NAS')")
    b.save()
    closed(b, "the host saved")
    b.row_menu("core-sw-01", "Save config")
    assert outcome(b, 5) == "Done", logs(b)
    got = logs(b)
    assert "Offered as a download" in got[0], got
    name = b.js("document.querySelector('#run-targets button.run-file').innerText")
    assert "core-sw-01 2" in name and name.endswith(".cfg"), name
    print("7 a share is a download on the page:", name)
    b.assert_clean("8")
print("w48_save_config passed")
