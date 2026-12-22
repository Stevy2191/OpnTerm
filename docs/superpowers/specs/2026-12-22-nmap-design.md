<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# Nmap page

Approved by Sean, 2026-12-22. Points marked *(my call)* were not discussed and
are easy to change.

## Why

Sean finds nmap very useful and wants it in OpnTerm, with a helper to choose every option
needed: "basically a nmap library of commands". The example that started it: checking one UDP
port on a server. OpnTerm has no way to do that today, because Discovery tries TCP ports only.

**It works when** Sean can check a UDP port on a saved server without remembering a flag.

## Goals

- Pick a ready-made scan or tick options, and OpnTerm writes the nmap command.
- See the exact command before it runs, and edit it by hand.
- Run it from this computer or from any saved SSH host.
- Save your own scans to the library.

## Not included

- Shipping or downloading nmap (see Constraints).
- Reading nmap's results into tables or into Discovery.
- The web page and the phone, which can come later.
- Scheduled nmap scans, and scanning many targets from many hosts at once.

## The page

A new **Nmap** icon on the left sidebar, under Discovery. It opens as a tab, one per window.

```
Run from [This Mac v]   Target [10.1.20.5        ]
Library            Options
 Check a UDP port   Scan type  [ ] TCP  [x] UDP
 Check a TCP port   Ports      [161            ]
 Top 100 ports      [x] Identify service version
 What system is it  [ ] Skip ping   Speed [Normal v]
 TLS certificate    Scripts    [None v]
 My saved scans     More options...
sudo nmap -sU -sV -p 161 10.1.20.5
[Run]  [Copy]  [Save to library]
```

**Shortcuts.** "Scan with nmap" on a device in Discovery (right-click) and in a host's More
menu. Both open the page with the target filled in and "Run from" left as it was.

**Run from.** This computer, then the saved SSH hosts of the open workspace, with search.

**Target.** An address, name, range or network, or several separated by spaces.

**Library.** Choosing a scan fills in the options and keeps the target.

| Scan | Flags |
|---|---|
| Check a UDP port | `-sU -sV -p <port>` |
| Check a TCP port | `-sV -p <port>` |
| Top 100 ports | `--top-ports 100` |
| All TCP ports | `-p-` |
| Common UDP services (DNS, DHCP, NTP, SNMP, syslog) | `-sU -p 53,67,123,161,514` |
| Which devices are up | `-sn` |
| What system is it | `-O -sV` |
| TLS certificate and ciphers | `--script ssl-cert,ssl-enum-ciphers -p 443` |
| Old Windows file sharing (SMBv1) | `--script smb-protocols -p 445` |
| Path to the device | `-sn --traceroute` |

**Options.** The ones in the sketch show first. More options groups the rest: finding devices,
scan types, ports, versions and system, speed, scripts, and output detail. Each has one line
of plain words and its flag. A last box takes extra flags as typed, so nothing in nmap is
out of reach.

- Options that need admin rights say so.
- Choices that clash are explained beside them, and Run waits until they are fixed.
- Scripts that can disturb or attack a device (nmap's intrusive, dos, exploit, brute and
  vuln categories) carry a warning label.

**The command** updates with every click. Editing it by hand takes over from the options until
you press **Back to options** *(my call)*. What you typed is never read back into the options.

**Save to library** asks for a name. Saved scans keep the options (or your edited command) but
not the target *(my call)*. They stay on this computer, like Discovery's saved address lists
*(my call)*. Rename and delete are in the right-click menu.

**Reading the answer.** A short help section says what open, closed, filtered and
"open|filtered" mean. For UDP: "open|filtered" means nothing replied, so the port may be open
or a firewall may be dropping the packet.

## Running

- **Run** opens a new terminal tab, a local shell or a session to the SSH host, and types the
  command there. The tab stays open, and you see nmap's own output.
- `sudo` is added on Mac and Linux when an option needs it, but not when the SSH user is root.
  sudo asks for the password in the terminal. The Nmap page never asks for it or stores it. The
  terminal's existing "Fill sudo password" offer works there as in any SSH tab, if it is on.
- An SSH scan always gets a fresh login shell. It never joins the host's tmux or a session kept
  on the server, so the command cannot land in a program that is already running.
- An approval rule that holds opening a terminal on a host holds an nmap run there too.
- On Windows there is no sudo. The page says the option needs Npcap and may need OpnTerm to be
  started as administrator.
- **nmap missing.** OpnTerm checks before typing the command, on this computer or on the SSH
  host (over the new tab's own connection, so you sign in once). If nmap is not there, it shows the install command for that system and types nothing.
  On a Mac it also looks in the Homebrew folders, which apps do not search by default.
- Hosts that are switches or routers have no normal shell, so they get the same "not here"
  message.

## Constraints

- **License.** Nmap's own license (NPSL) says it is not directly compatible with other GPL
  code, and counts an installer that contains or downloads nmap as including it. It also names
  programs built to run nmap and parse its results. So OpnTerm runs only a copy the user
  installed, does not parse the output, and does not copy nmap's documentation: descriptions
  are our own words. This is our reading, not legal advice.
- **Shell safety.** Targets, ports and saved values are checked and quoted, so a device name
  from Discovery can never become part of a command. A target may not start with `-`. Control
  characters and line breaks are refused, in the hand-edited command too.
- Nothing runs until Run is pressed. Opening a shortcut or a library entry never starts a scan.
- The Nmap page keeps no record of targets or commands. A session log or command history the
  user turned on records the tab like any other.

## Approaches

| | For | Against |
|---|---|---|
| **A. Build the command, run it in a terminal tab** (picked) | Full nmap output, password handled by sudo, works the same on SSH hosts, keeps clear of the license | Results are text, not a table |
| B. Run nmap in the background and show results in a table | Nicer results | OpnTerm must handle the admin password, and parsing is what the license objects to |
| C. Add UDP checks to our own scanner, no nmap | Nothing to install | Covers one use, not the library Sean asked for |

Sean picked a separate sidebar icon over a view inside Discovery, and running from this
computer and SSH hosts over this computer only.

## Rules for building it

- The option list, library, clash rules, checks and command writer are shared Rust with no UI,
  so the web and phone can use them later. Tests cover them, hostile targets included.
- The sidebar list is shared with the web page. The web must not show the icon until it has
  the page.
- Skin colours only, and right in every skin.
- Tests never run a real scan. They check the written command, and use a stand-in for nmap.
- Update the README, `docs/FEATURES.md` and `docs/SECURITY-MODEL.md`.

## Left to the builder

The full option list under More options, how the shell is known to be ready before typing,
quoting for PowerShell, the icon drawing, and narrow-window layout.
