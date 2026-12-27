<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# PowerShell remoting for Windows hosts (WinRM): design

Approved by Sean, 2026-12-27, with NTLM sign-in first · Issue [#163](https://github.com/Stevy2191/OpnTerm/issues/163)

## Summary

OpnTerm gets a **PowerShell** host type that opens a PowerShell session on a Windows machine over WinRM, with no OpenSSH on it. It works on desktop, web and phone, and PowerShell scripts in Runs work on these hosts too.

The issue left three questions open. The answers:

| Question | Answer |
| --- | --- |
| Library or our own code? | Use `psrp-rs` and `winrm-rs`, behind a small crate of our own so they can be replaced. |
| Web page as well as desktop? | Yes, and the phone. On the web page the OpnTerm server makes the connection. |
| Kerberos first, or NTLM only? | NTLM first, for local and domain accounts. Kerberos is a second step. |

**It works when** you add a Windows VM once, open PowerShell on it from any of the three apps, and run a saved script on it, without installing anything on the VM.

## What you would see

### Adding a host

- **PowerShell** is a new choice beside SSH, Telnet and Serial. It takes an address, a saved password credential (its Domain field already exists) and a **Connection** setting.
- **Connection** is **HTTPS (5986)** by default, or **HTTP (5985)**.
- Windows Server normally listens only on HTTP, because HTTPS needs a certificate. If 5986 doesn’t answer, OpnTerm says so and offers two ways on: a command to copy that sets up HTTPS on the VM, or switching this host to HTTP. It never switches by itself.
- HTTP asks once per host. The session’s contents are still encrypted, but nothing proves which machine answered, and someone on the network could attack the sign-in.

### Connecting

- The first HTTPS connection shows the certificate’s fingerprint to trust, as a new SSH host key does. A changed certificate is refused until you accept it. Trust syncs like SSH host keys.
- A refused sign-in is not retried, so OpnTerm can’t lock an account out.

### The terminal

```
PS C:\Users\admin> Get-Service W32Time

Status   Name      DisplayName
------   ----      -----------
Running  W32Time   Windows Time

PS C:\Users\admin> _
```

- Typing, history with the arrow keys, Tab completion, Ctrl+C, colours, multi-line paste, snippets, and questions a script asks (`Read-Host`, confirmations, hidden passwords).
- Tabs, splits, themes and skins work as for any terminal.

**The main limit:** this is a PowerShell session, not a full Windows console. Full-screen programs, and programs that ask for input themselves such as `diskpart` or `python`, don’t work. `Enter-PSSession` has the same limit. For those, OpenSSH on the VM stays the better choice.

### Runs

- **PowerShell** scripts from the library run on these hosts, beside SSH hosts in the same run, with parameters, live output, Cancel and an exit status. Nothing is copied to the VM.
- Shell, Bash, Python and Rhai scripts are not offered for these hosts.

## How it works

### A new crate, `opnterm-winrm`

It gives the apps the same session type SSH and Telnet do: bytes to draw, and keys, resizes and close going in. So the terminal views need little change.

WinRM carries commands and results, not a screen. The crate therefore does the line editing itself, sends each finished command, and draws what comes back. It asks the host for the prompt and for Tab completions.

### Who connects

| Workspace | Desktop and phone | Web page |
| --- | --- | --- |
| Server workspace | The server, as for SSH; the device itself when the server can’t | The server |
| Local workspace | The device itself | Not shown there, as today |

The web page runs SSH inside the browser through a relay. WinRM can’t work that way without a second implementation, so there it needs server sessions to be on. The server’s address and port rules (`OPNTERM_RELAY_PORTS` and the others) apply to it.

### Jump hosts and WireGuard

Both work. The library only accepts a proxy address, so each session gets a private proxy on the same machine that has a random password and reaches that one host only. Proxy commands are left out of the first version.

### Syncing, and why everyone updates together

This is the riskiest part. An app from before this change can’t read a host with an unknown type, and on the desktop and phone **one such host makes the workspace’s whole host list fail to load**. Two changes prevent that:

1. The server’s API version goes from 3 to 4, so older apps stop syncing and ask to be updated before they can receive such a host. Server and apps update together, as for 0.7.0 and shared workspaces.
2. From this release, a host type an app doesn’t know shows as a greyed row, “Update OpnTerm to open this host”, which can’t be edited. The next new type won’t need this.

### Safety

- HTTPS certificates are pinned to the fingerprint you trusted. The certificate is read before any password is sent.
- Basic sign-in, unencrypted messages and “accept any certificate” are not offered.
- Your credentials are not passed on from the VM to other machines, so a network share opened from inside a session may be refused. This is normal for WinRM.
- Scheduled and other unattended work never trusts a new certificate.

## Approaches

### The protocol

1. **`psrp-rs` with `winrm-rs` (proposed).** They cover sessions, scripts, questions, Ctrl+C, NTLM with encryption, and certificate pinning. The licence (MIT or Apache-2.0) fits both of ours. Without the Kerberos option they need no system library, and a small test program using them built here on Linux.
   - *Against:* one author, first released in April 2026, and already at major version 5. We pin exact versions and review each update.
   - They need Rust 1.100, so OpnTerm’s stated minimum goes up from 1.97. CI already uses the latest stable Rust.
   - Colours from `Write-Host` are dropped by the library today. We would offer a fix upstream, and ship without those colours if it isn’t taken in time.
2. **`ironposh` from Devolutions.** A bigger company, and it includes a terminal. Its own README calls it experimental and “not yet mature”, and it isn’t published on crates.io.
3. **Write it ourselves.** No dependency on anyone, but it means owning a large protocol and its sign-in cryptography.

### The terminal

1. **A real PowerShell session (PSRP), proposed.** Variables, folder and modules carry over between commands, and scripts can ask questions.
2. **Plain WinRM commands.** Simpler, but each command starts fresh, so it isn’t a session.

### Sign-in

NTLM works for local accounts, for domain accounts, and by IP address. Kerberos can’t use an IP address, and needs a system library that would have to be packaged for each app.

Microsoft [plans to block network NTLM by default](https://www.bleepingcomputer.com/news/microsoft/microsoft-to-disable-ntlm-by-default-in-future-windows-releases/) in the next major Windows Server release, with a policy to turn it back on. So Kerberos is a planned second step, not a maybe. If your domain already blocks NTLM, it has to come first.

## Not in the first version

- Kerberos, smart cards and passing credentials on (CredSSP).
- Files, Docker, Services and tunnels on these hosts. Files could follow, over the same connection.
- Windows metrics, event log and updates. The dashboard’s up/down check does work.
- Scheduled snippets on these hosts.
- Suggesting PowerShell for machines that discovery finds.

## Build order

1. **Connection:** the crate, sign-in, certificate trust, and a test against a real Windows VM. If the library falls short, we find out here, before any app changes.
2. **Hosts and sync:** the new type, the greyed row, API version 4, export and backup.
3. **Desktop:** host editor, terminal, jump hosts and WireGuard.
4. **Server, web page and phone:** sessions through the server, and direct on the phone.
5. **Runs** on all three. The web page needs a new server request for this.
6. **Docs:** features, security model, server guide and release notes.

Steps 2 to 5 ship in one release, so a host added anywhere opens everywhere.

**Testing** needs a Windows Server VM with a throwaway account, ideally one Server 2022 and one fully updated Server 2025. There is an open [report](https://learn.microsoft.com/en-us/answers/questions/5911152/windows-server-2025-winrm-remote-powershell-access) of WinRM sign-ins failing between patched 2025 machines.

## Good to know about Windows accounts

A local account other than the built-in Administrator may be refused, or get only standard rights, because Windows limits local accounts over the network. OpnTerm’s error will say so and name the Windows setting, but won’t change it.

## What approving this covers

- Adding `psrp-rs` and `winrm-rs` as dependencies.
- NTLM first, Kerberos second.
- Everyone updating the server and apps together for this release.
