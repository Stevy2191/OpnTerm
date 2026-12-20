<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# Network Discovery redesign

Approved by Sean, 2026-12-20. The layout follows the mock-up Sean tried
on 2026-12-20. Points marked *(my call)* were not discussed and are easy to change.

## Why

Sean likes how Slitheris works: press one button, enter nothing, and see what every device
is. OpnTerm's Discovery asks for a choice of ports first, which is confusing, and leaves too
many devices as "Unknown device".

**It works when** someone who knows nothing about ports can press Scan and recognise most of
the computers, printers and network gear in the list.

## Goals

- Scan needs no choices. Ports are never mentioned unless you go looking.
- More devices identified, with Windows version, name and domain, without any login.
- Any network can be scanned by typing it, including ones this computer is not on.
- The page always shows that something is happening.
- The same page on the desktop app and the server's web page.

## Not included

- 3D charts, device-age guesses, and any test for a specific exploit (EternalBlue).
- Scanning around the clock. "Watch a network" was removed in 0.6.1 and stays out. The
  server's scheduled scans stay as they are.
- Logging in to devices, or trying passwords.
- The phone app, which has no Discovery today.

## The page

```
Discovery
[10.1.20.0/24           v] [Scan] [Options...]  8 devices, 1 new     [Filter] [Export v]
This Mac is not on this network, so 6 devices have no MAC address.  [Ask the router (SNMP)]

[][][][][][][][][][][][][][][][]    [All 8] [Router 1] [Windows PC 2] [Printer 1]
[][][][][][][][][][][][][][][][]    [Camera 1] [Mac 1] [Unknown 1]

Type         Name          System               Maker   IP address   What it offers
Windows PC   SHIPPING-01   Windows 11 (26100)   Dell    10.1.20.12   File sharing, Remote Desktop
```

**Network box.** Click it for a list, or type a network, range or address and press Return.
Only what is in the box gets scanned. The list has this computer's networks, networks scanned
before, and saved address lists. It starts on this computer's main network. A mistyped address
gets a plain message under the box. The limit stays 1,024 addresses a scan.

**Address map.** One square per address: green answered, amber found but ignores ping, grey
nothing there. It fills in as the scan runs. Click a square to select that device. Larger scans
show one labelled block per 256 addresses, in an area that scrolls *(my call)*.

**Type chips.** A count per type. Click one to show only that type; the map dims the rest.

**Table.** Type, Name, System, Maker, IP address, Group, Running for, What it offers.

- "What it offers" uses plain words: Web page, File sharing, Remote Desktop, Printing.
- A device shows "Identifying..." until the scan knows more.
- "Running for" appears only when at least one device reports it *(my call)*.
- MAC address, Response, First seen and Last seen stay available under Columns, hidden at first.
  Anyone who already changed their columns keeps them.

**Details.** What the device is and why we think so, its actions, the facts, where its MAC
address came from, and open ports with their numbers. **Check all ports** checks that one
device, with progress and Stop.

**SMBv1 warning.** A Windows device or file server that still accepts the old file sharing gets
a small label in the table and a short explanation in its details. It is the only security
check, and it says "is on", never "is vulnerable".

**Options.** "Everything useful" or "My own ports", SNMP and its community string, how many
checks run at once, and "Keep earlier results".

**Export.** One button: Spreadsheet (CSV) or Full details (JSON). Both save the rows showing.

### What must not get lost

The mock-up left these out. They all stay:

| Today | In the new page |
|---|---|
| Tick boxes and "Add N hosts", "Saved" / "Add host" on a row | Same place in the table |
| New, Changed and Gone labels | Beside the name; totals in the status line |
| Rename, change type, notes, history | Details and right-click menu |
| Connect, open in browser, copy, Wake-on-LAN, rescan, ping | Details and right-click menu |
| Rename or forget a network | A menu on that network in the network box's list |
| Saved address lists | In the network box's list; saved from Options |
| Port choices SSH only, Top 100, All ports | Gone. Type them under "My own ports", or use Check all ports |

Someone who has Custom ports today keeps them. Everyone else moves to "Everything useful".

## How the scan changes

**Two steps.** Today every address is tried on every port.

1. **Find.** Ping each address and try a few common ports (proposed: 22, 23, 80, 135, 443, 445,
   3389, 8080, 9100), then read this computer's neighbour table as now.
2. **Identify.** Only for devices found: try the built-in "Everything useful" list, then ask for
   names, web page titles and Windows details. This starts as each device is found.

"Everything useful" is one list in shared code, about 40 ports, each with its plain-word name:
remote access, file sharing, web, printing, cameras, media, databases, and management pages.
With "My own ports", both steps use only the ports typed. Typing every port keeps today's
limit of 16 addresses.

Targets on a 254-address network: the first device within 2 seconds, done in about 15 seconds,
and a count that never sits still for more than a second. The test scan took 11 seconds and
stalled for several of them.

**Windows details.** Windows answers the first step of a file-sharing sign-in before any login.
OpnTerm asks, reads the answer and hangs up, so no account is tried. It gives the computer name,
domain, build number and clock. A second short question finds out whether SMBv1 is accepted.

**The router.** This computer's own gateway is marked Router with high confidence. Devices that
say over SNMP that they forward traffic count as routers too.

## Networks this computer is not on

- Ping, ports, web pages and Windows details work if the firewalls in between allow them.
- Windows PCs and some other devices give their own MAC address. The router can fill in most
  of the rest over SNMP. OpnTerm already has the code for both.
- The note under the network box says how many are missing. **Ask the router** asks for the
  community string, then looks up only the missing details. It does not scan again.
- The string is kept in memory until OpnTerm locks or quits, and never saved *(my call)*. SNMP
  version 2 sends it unencrypted, and the field says so.
- If the router does not answer: "The router did not answer. Check that SNMP is on there and
  the community string is right."
- These scans are now remembered too, as the server already does. Today the desktop app only
  remembers networks it is on. They are told apart by the subnet and by the local network they
  were scanned from, so two sites that both use 10.1.20.0/24 do not mix *(my call)*.

## What it can't do

Sean should expect these. The mock-up looked better than real life in places.

- **Running for** will often be blank. Windows file sharing has a field for it, but
  Microsoft's specification says to leave it empty. It mostly comes from devices with SNMP on. The mock-up showed it for Windows servers.
- **Some Windows builds are shared** by a desktop and a server edition. Build 17763 is both
  Windows 10 and Server 2019. Unless something else settles it, we show both.
- **Phones that hide their maker** usually stay Unknown, with a line saying why.
- **Devices that ignore ping on another network** are found only if one of the ports tried
  answers.

## The web page

Same layout, words and rules. The differences:

- The server does the scanning, so it says "the server", not "this Mac".
- The server's limits still apply: who may scan, which addresses and ports the relay may reach,
  and how many addresses. They cover the Windows questions too.
- On Docker's own network it finds no MAC addresses through the neighbour table, as today.
- The Devices | Map choice for switches stays. The new grid is called "Addresses" there so
  the two are not confused.

## Approaches

| | What it means | For | Against |
|---|---|---|---|
| **A. Shared scanner first, then both pages** (recommended) | Improve the scanner both versions already share, then redraw the desktop page, then the web page | One set of rules, so desktop and web agree. Each step is useful alone | The new look arrives third |
| B. New page first | Redraw over today's scanner | You see it soonest | System and Group mostly blank until the scanner catches up |
| C. Use nmap | Run the well-known scanner underneath | Very good at identifying systems | A separate install; its best checks need admin rights; a second set of results to merge |

Sean approved **A** with this design.

**Order:** (1) two-step scan, port list, router. (2) Windows details and SMBv1. (3) Desktop
page. (4) Web page. Each step is tested and pushed by itself.

## Rules for building it

- The port list, plain words, Windows build names and type rules live in shared code
  (`opnterm-scan`, `opnterm-discovery`). Neither page keeps its own copy.
- Everything a device sends is untrusted: size limits, time limits, cleaned text, and tests
  with broken and hostile answers. No new dependency for the Windows questions if the few
  messages can be written by hand.
- The scanner reports which addresses are done, not only how many, so the map can draw them.
- Scans run only when someone starts one, or on the server's schedules. Results are never
  synced, logged, or put in tests or issues.
- New colours come from the skin. A square's tooltip and "Found by" in the details say
  in words what amber and green mean, so colour is never the only sign.
- Tests use made-up devices on this computer, never a real network. A real scan needs Sean's OK.
- Update `docs/SERVER.md`, `docs/SECURITY-MODEL.md` and the README's Discovery text.

## Left to the builder

The exact port list and timings, how blocks are laid out in narrow windows, how remembered
networks are stored, and how the server sends the map's progress.
