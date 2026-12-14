# SPDX-License-Identifier: GPL-3.0-or-later
"""A host's Metrics page (#84): a host the server monitors, with figures
like a real server's (7 disks, 17 containers, two of them in trouble, a
nearly full disk), seeded into the server's database. The page says what
needs attention at the top, then summary cards, the graphs (pointing at
one shows the figure and the time), the disks fullest first with system
mounts last, and the containers with problems first and a filter box."""
import json
import os
import sqlite3
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cdp import Browser  # noqa: E402

DB = os.path.join(os.environ["OPNTERM_DATA"], "opnterm-server.db")
GIB = 1024 * 1024
HOST = "modern"


def probe(cpu):
    """What a busy media server's probe says."""
    disks = [
        ("/", 78.0, 100.2), ("/boot", 0.3, 1.9), ("/boot/efi", 0.0, 1.0),
        ("/mnt/media", 20.2, 21.8), ("/mnt/backup", 3.1, 7.3),
        ("/var/lib/docker", 120.0, 400.0), ("/home", 40.0, 200.0),
    ]
    names = ["plex", "postgres", "redis", "nginx", "sonarr", "radarr", "lidarr", "prowlarr",
             "qbittorrent", "jellyseerr", "tautulli", "homeassistant", "mosquitto", "zigbee2mqtt",
             "grafana", "prometheus", "certbot"]
    states = {"postgres": "Healthy", "nginx": "Healthy", "grafana": {"Exited": 137},
              "homeassistant": "Unhealthy", "certbot": {"Exited": 0}}
    return {
        "os": "Linux 6.8.0-151-generic",
        "os_name": "Ubuntu 24.04.5 LTS",
        "cores": 8,
        "uptime_secs": 12 * 86400 + 5 * 3600,
        "load": [1.25, 0.98, 0.87],
        "cpu_percent": cpu,
        "mem": {"total_kib": 32 * GIB, "used_kib": 21 * GIB, "swap_total_kib": 0, "swap_used_kib": 0},
        "disks": [{"mount": m, "used_kib": int(u * GIB), "total_kib": int(t * GIB)} for m, u, t in disks],
        "docker": {"Containers": [{"name": n, "state": states.get(n, "Running")} for n in names]},
    }


def seed(host, user):
    """An hour of samples, one a minute, the newest five minutes from now
    (so the server's own checks of the fixture, once a minute, don't
    replace it while the test runs)."""
    now = int(time.time() * 1000)
    c = sqlite3.connect(DB)
    for i in range(61):
        at = now + 5 * 60_000 - (60 - i) * 60_000
        cpu = 20.0 + 15.0 * ((i % 20) / 20.0) + (40.0 if 30 <= i < 36 else 0.0)
        sample = {"host": host, "at_ms": at, "source": "Server", "status": "Up", "rtt_ms": 3,
                  "probe": probe(cpu), "refused": False}
        c.execute("INSERT INTO metrics_samples (user_id, host, at_ms, sample) VALUES (?, ?, ?, ?)",
                  (user, host, at, json.dumps(sample)))
    c.commit()
    c.close()


def texts(b, sel):
    return b.js("[...document.querySelectorAll(%s)].map(e => e.innerText.trim())" % json.dumps(sel))


with Browser(1440, 1000) as b:
    b.open()
    b.sign_in()
    # The server monitors the host once its credential is kept there.
    b.row_menu(HOST, "Edit…")
    b.dialog(HOST)
    b.js("window.__tab('Advanced')")
    b.js("window.__autoconfirm = true")
    b.js("window.__seg('Collect metrics (Dashboard)', 'On')")
    b.wait("window.__label('Run sessions on the server').querySelector('select').selectedOptions[0]?.text"
           " == 'Credential kept on the server'", "kept on the server")
    b.save()
    b.wait("!document.querySelector('.modal')", "the host saved")
    # The credential goes to the server with the first connection.
    b.js("window.__row(%s).querySelector('.term-btn').click()" % json.dumps(HOST))
    for _ in range(100):
        if b.js("!!document.querySelector('.dialog')?.innerText.includes('First connection')"):
            b.click(".dialog button", "Trust and connect")
        if "$" in b.js("window.__screen(0)"):
            break
        time.sleep(0.2)
    found = None
    for _ in range(100):
        with sqlite3.connect(DB) as c:
            found = c.execute("SELECT host, user_id FROM stored_credentials WHERE metrics = 1").fetchone()
        if found:
            break
        time.sleep(0.2)
    assert found, "the credential was not kept on the server"
    seed(*found)
    print("1 %s is monitored; an hour of figures seeded" % HOST)

    b.row_menu(HOST, "Open metrics")
    b.wait("!!document.querySelector('#card-cpu')", "the summary cards", 90)
    attention = b.js("document.querySelector('#metrics-attention')?.innerText || ''")
    for want in ["Disk /mnt/media 92 %", "homeassistant unhealthy", "grafana exited (137)"]:
        assert want in attention, attention
    system = b.js("document.querySelector('#metrics-system').innerText")
    assert system == "Ubuntu 24.04.5 LTS · Linux 6.8.0-151-generic", system
    cards = {k: b.js("document.querySelector('#card-%s')?.innerText || ''" % k)
             for k in ["cpu", "mem", "disk", "uptime", "docker"]}
    assert "on 8 cores" in cards["cpu"] and "Load (1 · 5 · 15 min)" in cards["cpu"], cards["cpu"]
    assert "21.0 GiB of 32.0 GiB" in cards["mem"] and "65 %" in cards["mem"], cards["mem"]
    assert "92 %" in cards["disk"] and "/mnt/media" in cards["disk"], cards["disk"]
    assert "12 d 5 h" in cards["uptime"] and "since " in cards["uptime"], cards["uptime"]
    assert "14 of 17 up" in cards["docker"] and "2 need attention" in cards["docker"], cards["docker"]
    assert b.js("document.querySelector('#card-disk .num').classList.contains('err')")
    print("2 needs attention on top, the system line, and cards:",
          " | ".join(v.replace("\n", " ") for v in cards.values()))

    # On a 1440 px window: cards, graphs and the start of the tables without
    # scrolling.
    graphs_bottom = b.js("Math.max(...[...document.querySelectorAll('.metrics-page .graph')]"
                         ".map(g => g.getBoundingClientRect().bottom))")
    assert graphs_bottom < 1000, graphs_bottom
    tops = b.js("[...document.querySelectorAll('.metrics-page .graph')].map(g => Math.round(g.getBoundingClientRect().top))")
    assert len(set(tops)) == 1, tops
    print("3 the three graphs side by side, all on screen (bottom at %d px)" % graphs_bottom)

    # Pointing at the CPU graph: its figure and time.
    svg = b.js("(() => { const r = document.querySelector('.metrics-page .graph svg').getBoundingClientRect();"
               " return [r.left, r.top, r.width, r.height]; })()")
    x, y = svg[0] + svg[2] * 0.97, svg[1] + svg[3] / 2
    b.call("Input.dispatchMouseEvent", type="mouseMoved", x=x, y=y)
    readout = b.wait("document.querySelector('.metrics-page .graph-head .num.hovering')?.innerText",
                     "the figure under the pointer")
    assert " at " in readout and readout.endswith(tuple("0123456789")), readout
    assert b.js("!!document.querySelector('.metrics-page .graph .cursor')")
    b.shot("w21-1-metrics.png")
    b.call("Input.dispatchMouseEvent", type="mouseMoved", x=5, y=5)
    b.wait("!document.querySelector('.metrics-page .graph .cursor')", "the pointer gone")
    print("4 pointing at the CPU graph:", readout)

    disks = texts(b, "#metrics-disks tbody td.mono")
    assert disks == ["/mnt/media", "/", "/mnt/backup", "/var/lib/docker", "/home", "/boot", "/boot/efi"], disks
    system_rows = b.js("[...document.querySelectorAll('#metrics-disks tbody tr.system td.mono')].map(t => t.innerText)")
    assert system_rows == ["/boot", "/boot/efi"], system_rows
    print("5 disks fullest first, /boot and /boot/efi last and dimmer")

    names = texts(b, "#metrics-docker tbody td:first-child")
    assert names[:2] == ["grafana", "homeassistant"] and len(names) == 17, names
    assert names[2:] == sorted(names[2:], key=str.lower), names
    states = texts(b, "#metrics-docker tbody .pill.err")
    assert states == ["exited (137)", "unhealthy"], states
    head = b.js("document.querySelector('#metrics-docker h3').innerText")
    assert head == "Docker (17, 2 need attention)", head
    b.js("""(() => { const e = document.querySelector('#metrics-docker input[type=search]');
        e.value = 'arr'; e.dispatchEvent(new Event('input', {bubbles: true})); })()""")
    b.wait("document.querySelectorAll('#metrics-docker tbody tr').length == 4", "the filtered containers")
    print("6 containers: problems first, then by name; the filter finds",
          ", ".join(texts(b, "#metrics-docker tbody td:first-child")))
    b.js("document.querySelector('.metrics-page').scrollIntoView(false)")
    b.shot("w21-2-tables.png")

    # A narrow window keeps every Dashboard column (#60): the table scrolls
    # sideways with the Host column pinned, Uptime included.
    b.call("Emulation.setDeviceMetricsOverride", width=420, height=900, deviceScaleFactor=1, mobile=False)
    b.js("document.querySelector('.page-tab').click()")
    # Cards first (#67, as in the app): one per host, with its meters.
    b.wait("!!document.querySelector('.host-cards .host-card')", "the host cards")
    card = b.js("[...document.querySelectorAll('.host-cards .host-card')].find(c => c.innerText.includes('modern')).innerText")
    for part in ("CPU", "Memory", "Disk", "fullest: /mnt/media", "Docker 14/17 healthy"):
        assert part in card, (part, card)
    b.shot("w21-3-cards.png")
    print("7a the Dashboard's host cards: meters, fullest disk, Docker")
    b.js("window.__click('.dash-layout .seg', 'Table')")
    assert b.js("localStorage.getItem('opnterm.dashboard-layout')") == "table"
    b.wait("!!document.querySelector('.dash-table tbody tr')", "the Dashboard's hosts")
    heads = texts(b, ".dash-table thead th")
    assert "Uptime" in heads, heads
    shown = b.js("[...document.querySelectorAll('.dash-table thead th')].every(t => t.offsetWidth > 0)")
    assert shown, "a hidden column"
    wrap = b.js("(() => { const w = document.querySelector('.dash-hosts .table-wrap');"
                " return [w.scrollWidth, w.clientWidth]; })()")
    assert wrap[0] > wrap[1], wrap
    b.js("document.querySelector('.dash-hosts .table-wrap').scrollLeft = 1000")
    left = b.js("Math.round(document.querySelector('.dash-table tbody td').getBoundingClientRect().left"
                " - document.querySelector('.dash-hosts .table-wrap').getBoundingClientRect().left)")
    assert left <= 1, left
    b.shot("w21-4-narrow.png")
    print("7 a narrow Dashboard keeps every column, scrolls sideways, Host pinned")
    b.assert_clean("metrics")
print("w21_metrics passed")
