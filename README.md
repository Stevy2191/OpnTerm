<p><img src="packaging/logo/opnterm-icon.svg" alt="OpnTerm logo" width="96" height="96"></p>

# OpnTerm

**A fast, native terminal and connection manager, written in Rust.** Keep all your SSH
and Telnet hosts in one organized sidebar, with credentials in an encrypted vault, and
open them in tabs and split panes next to a local shell.

[![CI](https://github.com/Stevy2191/OpnTerm/actions/workflows/ci.yml/badge.svg)](https://github.com/Stevy2191/OpnTerm/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/Stevy2191/OpnTerm)](https://github.com/Stevy2191/OpnTerm/releases/latest)
![Status: pre-release](https://img.shields.io/badge/status-pre--release-orange)
![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue)

![OpnTerm with two terminals side by side](docs/screenshots/main.png)

Free and open source, for Apple Silicon Macs, Windows 10 and 11 (x86-64) and x86-64
Linux (Debian, Ubuntu, Fedora, Arch), with an Android app. Your
hosts and secrets stay on your computer, or sync encrypted through a server you host
yourself, which can then also connect to them for you.

## Download

Get the package for your system from the
**[latest release](https://github.com/Stevy2191/OpnTerm/releases/latest)**: `.dmg`
(macOS), `-x64-setup.exe` (Windows), `.deb`, `.rpm` or `.pkg.tar.zst` (Linux), `.apk`
(Android).

The Mac app isn't notarized yet, so the first launch needs a right-click > **Open**; on
Windows, SmartScreen may ask you to click **More info** > **Run anyway**.
**[docs/INSTALLING.md](docs/INSTALLING.md)** has the steps for each system, updating,
and how to verify your download.

## Install the server with Docker (optional)

The apps work on their own. To sync between devices, use OpnTerm in a browser, or keep
sessions running with your computer off, host the server on any Linux machine (amd64 or
arm64) with Docker and Compose v2:

```sh
curl -fsSL https://raw.githubusercontent.com/stevy2191/opnterm/main/deploy/install.sh | bash
```

The script asks where to install, which port to use (8740 by default) and how people will
reach the server: your own reverse proxy, automatic HTTPS with Caddy, or your local network
only. It shows what it will do before it writes anything, then creates `compose.yml` and
`.env`, starts the container and sets up your admin account. Run it again to upgrade.

The image is `ghcr.io/stevy2191/opnterm-server`. **[docs/SERVER.md](docs/SERVER.md)** has
every option, reverse proxy setup, backups and restoring.

## Your first connection in five steps

1. **Set a master password** on first launch, and store the **recovery key** it shows
   somewhere safe. It's the only way back in if you forget the password.
2. **Add a host**: click **+ New host**, enter its address, and pick SSH or Telnet. Or
   bring hosts in with **Scan network**, **Import SSH config** or, from PuTTY, Termix and
   Remote Desktop Manager, **Import…**.
3. **Save a credential**: a password, a private key or your SSH agent. Set it on a
   folder and every host inside inherits it.
4. **Connect**: click the host's **>_** button for a terminal, or the folder button
   for its files.
5. **Keep an eye on things**: the **Dashboard** (⌘0) shows which hosts are up and how
   their CPU, memory and disks are doing.

On Linux and Windows, app shortcuts use Ctrl+Shift (Ctrl+Shift+K for the Go to palette) so
plain Ctrl keys reach the terminal.

**Just want a quick session?** Type `user@host` (or `user@host:port`) in the Go to palette
(⌘K) and press Enter. Recent connections are listed there, and OpnTerm offers to save the
host once you're in.

## Highlights

**Terminal**
- Tabs, scrollback and search, with clickable URLs and mouse support for tmux, vim and
  htop.
- Split panes, up to four at once: drag a tab onto the edge of a pane, or use the
  **Split** buttons in the tab bar, and pick a layout (side by side, stacked, grid, or
  one big with the rest stacked). Type into several panes at once with the shared
  keyboard.
- Local shell tabs: your login shell, or PowerShell on Windows.
- Output colored by device type (Cisco IOS, Junos, Linux), auto-detected per session.
- Snippets: send the commands you use often to one tab or many, with `{placeholders}`.
- Five skins, from Default Dark to Copper Circuit and Cursed, 10 color themes (Nord,
  Dracula, Catppuccin and more), and you can make your own.

**SSH and more**
- Password, key, keyboard-interactive and agent sign-in (Bitwarden SSH agent too),
  plus legacy algorithms for old network gear.
- Jump hosts, proxy commands, port forwarding and tunnels that reconnect by themselves.
- A sudo password saved on a host or a whole folder, typed in for you when `sudo` asks.
- tmux sessions that survive a dropped connection, and a session browser.
- Serial consoles over a USB console cable (desktop), with Send Break and a speed you can
  change while connected.
- Telnet for switches and routers, and an SFTP file manager with a built-in **file editor**.
- Save the configs of a whole folder of switches to a NAS, an SFTP server or a folder
  in one click.

**Organizing**
- Folders inside folders, with defaults that hosts inherit, and saved credentials.
- A Dashboard with status, CPU, memory, disk and Docker for every host, kept on this
  computer only.
- Network Discovery: scan a subnet and see each device's name, maker, system and open
  ports, then tick the ones to add as hosts. Across a router it can ask SNMP devices for
  their MAC addresses.
- An Nmap page (desktop): pick a ready-made scan, such as one UDP port, or tick options,
  see the command, and run it on this computer or an SSH host. You install nmap yourself.
- Import and export as `.opnterm` files, encrypted when they include secrets.
- Import hosts from PuTTY, Termix and Remote Desktop Manager.

**Security**
- Everything is in a vault locked with your master password, which locks itself when the
  computer sleeps or after a while without use.
- On a Mac, **Unlock with my computer login** opens your workspaces, server ones included,
  when you log in to or unlock the Mac, so you aren't asked for the password all day. Each
  workspace can be left out (Settings > Security).

**Server (optional)**
- Host your own server [in Docker](#install-the-server-with-docker-optional): accounts, invites and two-factor sign-in.
- Sync hosts, folders and credentials between your computers, encrypted. The server can
  read the workspaces you hand to it, so it can run sessions, tunnels, checks and
  scheduled snippets with your devices off. Local workspaces never leave your computer.
- Use OpnTerm in a browser from the server's web page, and update the server from it
  (a backup is made first, and `opnterm-server rollback` goes back; it only installs an
  image signed with OpnTerm's release key). A team can run
  it from the browser alone: import hosts, back up and restore, and discover the
  network from the server (press Scan, nothing to fill in), with a map of the managed switches.
- Forgot the master password? Reset it with the recovery key, in the app or the browser.
- Optional admin account recovery (off by default): with it on, the server's admins can
  restore someone's access, and so can read the vaults of the accounts that take part.
  Everyone is told before their vault takes part.

The full list is in **[docs/FEATURES.md](docs/FEATURES.md)**, and what's next is in the
**[roadmap](docs/ROADMAP.md)**.

<details>
<summary>More screenshots</summary>

<table>
  <tr>
    <td colspan="2"><a href="docs/screenshots/hosts.png"><img src="docs/screenshots/hosts.png" alt="The hosts list open beside two terminals, with folders and each host's buttons"></a><br><sub>Hosts list</sub></td>
  </tr>
  <tr>
    <td colspan="2"><a href="docs/screenshots/host-metrics.png"><img src="docs/screenshots/host-metrics.png" alt="A host's metrics: CPU, memory, disks, uptime and Docker containers, with history charts"></a><br><sub>Host metrics, in the web page</sub></td>
  </tr>
  <tr>
    <td width="50%"><a href="docs/screenshots/host-editor.png"><img src="docs/screenshots/host-editor.png" alt="Host editor showing a credential inherited from its folder"></a><br><sub>Host editor: settings inherited from the folder</sub></td>
    <td width="50%"><a href="docs/screenshots/credentials.png"><img src="docs/screenshots/credentials.png" alt="Saved credentials and which folders use them"></a><br><sub>Saved credentials, shared by folders</sub></td>
  </tr>
  <tr>
    <td width="50%"><a href="docs/screenshots/settings.png"><img src="docs/screenshots/settings.png" alt="Appearance settings: skins, color themes and accent color"></a><br><sub>Settings</sub></td>
    <td width="50%"><a href="docs/screenshots/light.png"><img src="docs/screenshots/light.png" alt="The Default Light skin"></a><br><sub>Default Light skin</sub></td>
  </tr>
  <tr>
    <td colspan="2"><a href="docs/screenshots/cursed.png"><img src="docs/screenshots/cursed.png" alt="The Cursed skin with the heartbeat status bar"></a><br><sub>Cursed skin</sub></td>
  </tr>
  <tr>
    <td width="50%"><a href="docs/screenshots/tmux.png"><img src="docs/screenshots/tmux.png" alt="The tmux sessions running on a host, with Connect, Rename and End"></a><br><sub>tmux sessions, in the web page</sub></td>
    <td width="50%"><a href="docs/screenshots/highlighting.png"><img src="docs/screenshots/highlighting.png" alt="The highlighting profile editor with a live preview"></a><br><sub>Highlighting profile editor</sub></td>
  </tr>
</table>

<sub>Screenshots use sample hosts. The desktop ones were taken on a Mac (on Linux and
Windows the title bar has that system's buttons and shortcuts use Ctrl+Shift); the web
page ones come from the browser tests.</sub>

</details>

## Building from source

```sh
git clone https://github.com/Stevy2191/OpnTerm
cd OpnTerm
cargo run -p opnterm-mac --release
```

Needs a recent stable Rust and, on Linux, a few development packages (on Windows, the
Visual Studio C++ build tools). See
**[docs/BUILDING.md](docs/BUILDING.md)**.

## Documentation

| Read this | For |
|---|---|
| [docs/FEATURES.md](docs/FEATURES.md) | Every feature, keyboard shortcuts, Bitwarden agent, import and export |
| [docs/INSTALLING.md](docs/INSTALLING.md) | Installing on Mac, Windows, Linux and Android, updating, verifying downloads |
| [docs/SERVER.md](docs/SERVER.md) | Hosting a server: install, Cloudflare Tunnel, backups, sync |
| [docs/WIREGUARD.md](docs/WIREGUARD.md) | Setting up a WireGuard network on OPNsense, pfSense or `wg-easy` to reach your hosts from anywhere |
| [docs/SECURITY-MODEL.md](docs/SECURITY-MODEL.md) | How the vault and server workspaces protect your secrets |
| [docs/CUSTOMIZING.md](docs/CUSTOMIZING.md) | Writing highlighting profiles and making skins |
| [docs/BUILDING.md](docs/BUILDING.md) | Building from source, running the tests, contributing |
| [docs/ROADMAP.md](docs/ROADMAP.md) | What's done and what's planned |
| [docs/export-format.md](docs/export-format.md) | The `.opnterm` file format |
| [docs/legacy-ssh-support.md](docs/legacy-ssh-support.md) | Old SSH algorithms for network gear |
| [packaging/android/README.md](packaging/android/README.md) | The Android app: installing, updates, signing key |
| [SECURITY.md](SECURITY.md) | Reporting a vulnerability |

## License

The desktop app and all shared crates are licensed under **GPL-3.0-or-later** (see
[LICENSE](LICENSE)). The server (`apps/opnterm-server`) is **AGPL-3.0-or-later** (see
[its LICENSE](apps/opnterm-server/LICENSE)). Third-party notices are in
[NOTICE](NOTICE).
