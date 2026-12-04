# SPDX-License-Identifier: GPL-3.0-or-later
"""The Discovery tab's map (0.4.2, part 6), on two pretend switches that
answer SNMP from recorded walks (crates/opnterm-scan/tests/walks): an
admin adds them in the Map view with their community; the server polls
them; the map shows both switches, the link between them labelled with
its ports, the access point and the phone on their ports, and the
addresses on each port; editing a switch shows its community as saved,
never the community; a wrong one shows why the poll failed."""
import json
import os
import socket
import subprocess
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import Browser  # noqa: E402

AGENT = os.environ["OPNTERM_SNMP_AGENT"]
WALKS = os.environ["OPNTERM_WALKS"]
COMMUNITY = "lab-ro"
MAP = "document.querySelector('#topology-map')"


def free_udp_port():
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def fill(b, selector, value):
    b.js("""(() => { const e = document.querySelector(%s);
        e.value = %s; e.dispatchEvent(new Event('input', {bubbles: true})); })()"""
         % (json.dumps(selector), json.dumps(value)))


def titles(b, cls):
    return b.js("[...document.querySelectorAll('#topology-map .%s .map-title')].map(t => t.textContent)" % cls)


def add_switch(b, name, port, community):
    b.js("document.querySelector('#add-switch').click()")
    b.dialog("Add switch")
    fill(b, "#switch-name", name)
    fill(b, "#switch-address", "127.0.0.1")
    fill(b, "#switch-port", str(port))
    fill(b, "#switch-community", community)
    b.save()
    b.wait("!document.querySelector('.modal')", "the switch saved")


agents = []
try:
    ports = {}
    for walk in ("sw-core", "sw-access"):
        port = free_udp_port()
        agents.append(subprocess.Popen(
            [AGENT, os.path.join(WALKS, walk + ".walk"), str(port), COMMUNITY],
            stdout=subprocess.DEVNULL))
        ports[walk] = port

    with Browser(1500, 1000) as b:
        b.open()
        b.sign_in()
        b.wait("(() => { window.__context(document.querySelector('.ws-head'));"
               " const ok = [...document.querySelectorAll('.menu .menu-item')]"
               ".some(x => x.innerText.trim() == 'Scan network…');"
               " document.body.click(); return ok; })()", "Scan network…")
        b.menu(".ws-head", "Scan network…")
        b.wait("!!document.querySelector('.disc-views .segments')", "the Devices and Map views")
        b.js("window.__seg('View', 'Map')")
        b.wait("!!document.querySelector('#no-switches')", "no switches yet")
        assert "Add a managed switch" in b.js("document.querySelector('#no-switches').innerText")
        print("1 the Map view: no switches yet, and Add switch… for an admin")

        add_switch(b, "core", ports["sw-core"], COMMUNITY)
        add_switch(b, "access", ports["sw-access"], COMMUNITY)
        b.wait("[...document.querySelectorAll('.disc-switch .switch-poll')]"
               ".filter(x => x.innerText == 'Polled just now').length == 2", "both switches polled", 60)
        names = b.js("[...document.querySelectorAll('.disc-switch .name')].map(x => x.innerText)")
        assert names == ["sw-access.example.net", "sw-core"], names
        print("2 two switches added and polled:", ", ".join(names))

        b.wait(f"{MAP}?.querySelectorAll('.map-switch').length == 2", "the map")
        assert titles(b, "map-switch") == ["sw-access.example.net", "sw-core"], titles(b, "map-switch")
        links = b.js("[...document.querySelectorAll('#topology-map .map-link-label')].map(t => t.textContent)")
        assert sorted(links) == ["Gi0/1", "ge-0/0/48"], links
        ports_shown = titles(b, "map-port")
        for p in ("ge-0/0/1", "ge-0/0/2", "ge-0/0/3", "Gi0/5", "Gi0/7"):
            assert p in ports_shown, ports_shown
        # The uplinks are the link, not columns.
        assert "ge-0/0/48" not in ports_shown and "Gi0/1" not in ports_shown, ports_shown
        assert titles(b, "map-access_point") == ["ap-lobby"]
        assert sorted(titles(b, "map-phone")) == ["SEP0004F2AABBCC", "SEP00AABBCCDDEE"]
        macs = b.js("[...document.querySelectorAll('#topology-map .map-device')].map(g => g.dataset.mac)")
        for m in ("52:54:00:12:34:56", "52:54:00:00:00:44", "52:54:00:00:00:55"):
            assert m in macs, macs
        # Seen only behind the uplinks: on no port.
        assert "00:1b:54:aa:00:01" not in macs, macs
        b.shot("w19-1-map.png")
        print("3 the map: two switches linked by ge-0/0/48 and Gi0/1, the AP, the phones and the devices")

        # Editing: the community is saved, never shown.
        b.js("[...document.querySelectorAll('.disc-switch')]"
             ".find(r => r.dataset.name == 'core').querySelector('.switch-edit').click()")
        b.dialog("Edit switch")
        assert b.js("document.querySelector('#switch-community').value") == ""
        assert b.js("document.querySelector('#switch-community').placeholder") == \
            "Saved; type a new one to change it"
        assert COMMUNITY not in b.js("document.documentElement.outerHTML")
        fill(b, "#switch-community", "not-it")
        b.save()
        b.wait("!document.querySelector('.modal')", "the change saved")
        b.wait("[...document.querySelectorAll('.disc-switch')].find(r => r.dataset.name == 'core')"
               "?.querySelector('.switch-poll.err')?.innerText.includes('did not answer')",
               "the failed poll", 60)
        b.wait(f"!!{MAP}?.querySelector('.map-switch.map-error')", "the switch marked on the map")
        b.shot("w19-2-failed-poll.png")
        print("4 the community is never shown; a wrong one says the switch did not answer")

        # Back to the right one: kept, and polled again.
        b.js("[...document.querySelectorAll('.disc-switch')]"
             ".find(r => r.dataset.name == 'core').querySelector('.switch-edit').click()")
        b.dialog("Edit switch")
        fill(b, "#switch-community", COMMUNITY)
        b.save()
        b.wait("!document.querySelector('.modal')", "the change saved")
        b.wait("[...document.querySelectorAll('.disc-switch .switch-poll')]"
               ".filter(x => x.innerText == 'Polled just now').length == 2", "polled again", 60)
        b.wait(f"!{MAP}?.querySelector('.map-switch.map-error')", "the map without the error")
        print("5 the right community again: polled")

        b.assert_clean("6", expected=())
finally:
    for a in agents:
        a.terminate()
        a.wait(5)
