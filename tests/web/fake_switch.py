# SPDX-License-Identifier: GPL-3.0-or-later
"""A pretend Cisco switch over Telnet, with a made-up config, for
w48_save_config and for trying Save config by hand:

    python3 tests/web/fake_switch.py [name] [port]

It starts in user mode (`>`), asks for the enable password (ENABLE), pages
with --More-- until `terminal length 0`, and puts a line that changes every
time in its config."""
import itertools
import socket
import sys
import threading

ENABLE = "made-up-enable"


class FakeSwitch:
    def __init__(self, name="core-sw-01", port=0):
        self.name = name
        self.sent = []
        self.vlan = 10
        self.count = itertools.count(1)
        self.sock = socket.socket()
        self.sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self.sock.bind(("127.0.0.1", port))
        self.sock.listen(8)
        self.port = self.sock.getsockname()[1]
        threading.Thread(target=self._accept, daemon=True).start()

    def config(self):
        n = next(self.count)
        ports = [l for i in range(1, 25)
                 for l in ("interface GigabitEthernet0/%d" % i, " switchport access vlan %d" % self.vlan, "!")]
        return ["Building configuration...", "", "Current configuration : %d bytes" % (3000 + n), "!",
                "! Last configuration change at 10:%02d:00 UTC Mon Dec 21 2026" % (n % 60),
                "hostname %s" % self.name, "enable secret 5 $1$made$upupup", "!"] + ports + ["end"]

    def _accept(self):
        while True:
            c, _ = self.sock.accept()
            threading.Thread(target=self._talk, args=(c,), daemon=True).start()

    def _talk(self, c):
        try:
            self._session(c)
        except OSError:
            pass
        finally:
            c.close()

    def _session(self, c):
        # Will echo, will suppress go-ahead: character mode, as a switch.
        c.sendall(bytes([255, 251, 1, 255, 251, 3]))
        buf = b""

        def byte():
            nonlocal buf
            while True:
                while not buf:
                    buf = c.recv(1024)
                    if not buf:
                        raise OSError("closed")
                b, buf = buf[0], buf[1:]
                if b != 255:
                    return b
                # Telnet commands: skipped.
                cmd = byte_raw()
                if cmd == 250:
                    while not (byte_raw() == 255 and byte_raw() == 240):
                        pass
                elif 251 <= cmd <= 254:
                    byte_raw()

        def byte_raw():
            nonlocal buf
            while not buf:
                buf = c.recv(1024)
                if not buf:
                    raise OSError("closed")
            b, buf = buf[0], buf[1:]
            return b

        def line(echo=True):
            out = b""
            while True:
                b = byte()
                if b in (13, 10):
                    if not out and b == 10:
                        continue
                    c.sendall(b"\r\n")
                    return out.decode("utf-8", "replace")
                if b == 0:
                    continue
                out += bytes([b])
                if echo:
                    c.sendall(bytes([b]))

        mode, paging = ">", True
        c.sendall(("\r\n%s%s" % (self.name, mode)).encode())
        while True:
            cmd = line().strip()
            self.sent.append(cmd)
            if cmd == "enable" and mode == ">":
                c.sendall(b"Password: ")
                if line(echo=False) == ENABLE:
                    mode = "#"
                else:
                    c.sendall(b"% Access denied\r\n\r\n")
            elif cmd == "terminal length 0":
                paging = False
            elif cmd == "show running-config" and mode == "#":
                for i, text in enumerate(self.config()):
                    if paging and i and i % 20 == 0:
                        c.sendall(b" --More-- ")
                        byte()
                        c.sendall(b"\b" * 10 + b" " * 10 + b"\b" * 10)
                    c.sendall(text.encode() + b"\r\n")
            elif cmd in ("exit", "quit"):
                return
            elif cmd:
                c.sendall(b"      ^\r\n% Invalid input detected at '^' marker.\r\n\r\n")
            c.sendall(("%s%s" % (self.name, mode)).encode())


if __name__ == "__main__":
    s = FakeSwitch(*(sys.argv[1:2] or ["core-sw-01"]), port=int((sys.argv[2:3] or ["0"])[0]))
    print("port", s.port, flush=True)
    threading.Event().wait()
