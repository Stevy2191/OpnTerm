# Serial console (USB console cables)

**Spec:** `docs/superpowers/specs/2026-11-29-opnterm-design.md` §6.10a and mockup 14
(`docs/mockups/Serial.dc.html`). Sean asked for it on 2026-12-22: "Build serial next",
after 0.7.0.

**Goal:** plug a USB console cable into the computer, open it in a tab, and work on a
switch: type, Send Break, change the speed, close and open the port again. Save it as a
host. Mac, Windows and Linux.

**Branch:** `serial-console`. Nothing goes to `main` before 0.7.0 is released.

## Settled here

- **Crate:** `serialport` 4.x (MPL-2.0), without its default `libudev` feature, so the Linux
  packages need nothing new. Only `opnterm-serial` and the desktop app
  build it: not the server, the web page or the phone.
- **Settings:** the line (speed, data bits, parity, stop bits, flow control, what Enter
  sends, local echo) is one inheritable group, so a folder can set it for its hosts. The
  device (any USB adapter, this exact adapter, a port path) and "open automatically" belong
  to the host.
- **Records:** new keys with defaults. An older app keeps them unread. A Serial host made
  there shows as "not available yet", as today.
- **Watching:** poll the port list once a second, on all three systems.
- **Desktop only.** A serial host on the web page or phone says it opens in the desktop app.
  The server never runs one, and the Dashboard does not check it.
- **Pasting** is sent in small pieces with a short pause between lines: switches have small
  input buffers and drop characters.

## Tasks

1. `opnterm-core`: the types (`SerialLine`, `SerialDevice`, ...), defaults, the text
   "9600 · 8N1 · no flow control", which port a device means, records, inheritance.
2. `opnterm-serial`: list ports, open one, a session over it, Send Break, change the line,
   unplugged means a closed session with a plain reason. Plain words for a busy port and for
   a port the user may not open (Linux `dialout` group).
3. The desktop opens a serial tab straight from `opnterm-serial`. `opnterm-connect` stays
   network-only, so the server and phone never build it.
4. Desktop: host editor (device list, the line, Enter, echo, auto-open) and the folder's
   serial defaults.
5. Desktop: the serial tab's bar (line, Send Break, Change speed, Close port / Open port),
   reconnect when the same adapter returns.
6. Desktop: the watcher, the "Serial adapter plugged in" card, the Ask / Open automatically /
   Off setting, always open this adapter. Quick connect without saving.
7. Web page and phone: say plainly where a serial host opens.
8. Docs: README, FEATURES, ROADMAP, driver help. Final review.

## Testing rules

- Pseudo-terminal pairs only; no test opens a real port.
- What only a real cable shows (drivers, Break on ROMMON, unplugging) is Sean's test before
  the release, and the notes say so.
