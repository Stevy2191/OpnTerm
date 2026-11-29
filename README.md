# OpnTerm

A fast, native terminal and connection manager for macOS, written in Rust. Keep all your
SSH and Telnet hosts in one organised sidebar, with credentials in an encrypted vault,
and open them in tabs and split panes next to a local shell.

![OpnTerm with the host sidebar, a local shell and a split pane](docs/screenshots/main.png)

<table>
  <tr>
    <td><img src="docs/screenshots/host-editor.png" alt="Host editor showing a credential inherited from its folder"></td>
    <td><img src="docs/screenshots/credentials.png" alt="Saved credentials and which folders use them"></td>
  </tr>
  <tr>
    <td align="center">Host editor: settings inherited from the folder</td>
    <td align="center">Saved credentials, shared by folders</td>
  </tr>
  <tr>
    <td><img src="docs/screenshots/settings.png" alt="Appearance and font settings"></td>
    <td><img src="docs/screenshots/light.png" alt="The Default Light skin"></td>
  </tr>
  <tr>
    <td align="center">Settings</td>
    <td align="center">Default Light skin</td>
  </tr>
</table>

<sub>Screenshots use sample hosts and were taken from a development build on Linux. On
macOS the title bar shows the standard window buttons and shortcuts read ⌘ (for example
⌘K to search hosts).</sub>

> **Status:** pre-release (0.1.x). Apple Silicon Mac app only. Terminals, SSH, Telnet
> and SFTP files work today; highlighting, snippets and the sync server are being built
> next, and RDP, serial and VNC come later. See the [roadmap](#roadmap).

## Features

**Terminal**
- Local shell tab (your login shell), tabs and split panes
- Scrollback (10,000 lines by default), search, selection, copy and paste with a
  confirmation for multi-line pastes, zoom, clickable URLs
- Optional copy on select and right-click paste (Settings > Terminal); otherwise a
  right-click opens a menu with Copy, Paste and Open files here
- Dragging a selection past the top or bottom edge scrolls the terminal (faster the
  further you go), so long output can be selected without the scroll wheel
- Optional plain-text session logs in `~/OpnTerm Logs/`
- Two built-in skins, Default Dark and Default Light (or follow macOS), plus font settings

**SSH**
- Password, private key, keyboard-interactive, and SSH agent sign-in
  (including the Bitwarden SSH agent)
- Known hosts with a clear warning if a server's key changes
- Legacy device support, off by default and switchable per host or per folder (see
  [legacy SSH support](docs/legacy-ssh-support.md)): `diffie-hellman-group14-sha1`,
  `diffie-hellman-group1-sha1`, `ssh-rsa` (SHA-1), `ssh-dss`, `aes128-cbc`,
  `aes256-cbc`, `3des-cbc`, `hmac-sha1`

**Telnet**
- Plain Telnet for switches, routers and other gear that still needs it

**Files (SFTP)**
- Every SSH host in the sidebar has a **>_** button (terminal) and a folder button
  (files). The Files tab is a file manager for the server: a folder tree, Back /
  Forward / Up, a clickable path (or type one), search, sort by name, size or date,
  a grid of icons or a list (links show where they point), and a right-click menu.
  Upload and download files or whole folders with progress, new folder or file,
  rename, delete (with a confirmation), hidden files. Upload picks files with the
  Mac's open panel and Download saves to Downloads; tick **Show this Mac** for a
  side-by-side view with your Mac's folders (remembered).
- **Edit on my Mac**: double-click a server file (or right-click it) to open it in its
  Mac app. Every save uploads it back to the server, and if someone changed the file on
  the server since you opened it, OpnTerm asks before replacing their change. The Mac
  copy lives in a private temporary folder and is removed when you stop editing or
  close the tab.
- **Open files here**: in an SSH terminal, right-click (or ⇧⌘O) to open the Files
  tab at the folder the shell is in, for example after `cd /opt/stacks/app`. It reads
  the folder from the shell's OSC 7 report, the window title (set by Ubuntu's and
  Debian's default prompt), or the prompt itself.

**Organising hosts**
- Sidebar with folders and folders inside folders, drag and drop reordering, and A-Z
  sorting. Create a folder with the **+** next to the workspace name, by right-clicking
  the sidebar (or a folder, to nest one inside it), or from the Folder list in the host
  editor
- Saved credentials, and folder defaults that hosts inherit (credential, terminal
  options, legacy SSH). The host editor shows where each value comes from.
- Import and export of hosts and folders as `.opnterm` files
- **Scan network**: find devices on a subnet (picked from your Mac's networks, or
  typed as `192.168.1.0/24` or `10.0.9.10-50`) and add the ones you tick as hosts.
  It pings each address and tries the SSH, Telnet, web and RDP ports, looks up names,
  suggests SSH or Telnet, and marks devices you already have. Right-click a folder,
  or Shell > Scan Network for Hosts.

RDP, VNC and Serial show up in the host editor as "Coming in a later release".

## Install the Mac app

1. Download `OpnTerm_<version>_aarch64.dmg` from the
   [Releases](https://github.com/Stevy2191/OpnTerm/releases) page (Apple Silicon Macs).
   Optionally check it against `SHA256SUMS`: `shasum -a 256 -c SHA256SUMS`.
2. Open the dmg and drag **OpnTerm** to **Applications**.
3. **First open (while the app is unsigned):** in Applications, right-click (or
   Control-click) OpnTerm, choose **Open**, then **Open** again in the dialog. You only
   need to do this once. If macOS still refuses, go to System Settings, Privacy &
   Security, and choose **Open Anyway** next to the OpnTerm message.
4. **If macOS says "OpnTerm is damaged and can't be opened":** the app is not damaged;
   macOS says this about unsigned downloads. In Terminal, run

   ```sh
   xattr -dr com.apple.quarantine /Applications/OpnTerm.app
   ```

   then open OpnTerm normally. This removes the "downloaded from the internet"
   quarantine flag from this one app only; it changes no system security setting.

Releases are only ad-hoc signed for now (no Apple Developer ID) and are not notarized.
Developer ID signing and notarization are wired into the release workflow and will be
switched on once an Apple Developer account is available.

### Updating

When a new release is out, OpnTerm shows a banner (it checks GitHub at most once a
day; you can turn this off in Settings, or check right away with Settings > General >
**Check now**). Click **Update now**: it downloads the new
version, checks it against the release's `SHA256SUMS`, replaces the app and restarts.
If sessions are open it asks first, because restarting closes them. Your hosts, vault
and settings are kept. You can also update by hand: download the new dmg and drag
OpnTerm to Applications, choosing **Replace**.

On first launch you set a master password and get a **recovery key**. Store the key
somewhere safe (a password manager is a good place): it is the only way back in if you
forget the master password.

### Keyboard shortcuts

| Action | Shortcut |
|---|---|
| New local tab / close tab | ⌘T / ⌘W |
| Previous / next tab | ⇧⌘[ / ⇧⌘] |
| Split right / split down | ⌘D / ⇧⌘D |
| Search hosts | ⌘K |
| Find in terminal | ⌘F |
| Open files here (SSH tab) | ⇧⌘O |
| Copy / paste | ⌘C / ⌘V |
| Zoom in / out / reset | ⌘= / ⌘- / ⌘0 |
| Lock the vault | ⌘L |
| Settings | ⌘, (or the ⚙ button under the sidebar) |
| Quit | ⌘Q |

### Where your data lives

| What | Where |
|---|---|
| Hosts, folders, vault | `~/Library/Application Support/OpnTerm/opnterm.db` |
| Settings | `~/Library/Application Support/OpnTerm/settings.json` |
| Session logs (if enabled) | `~/OpnTerm Logs/<host>-<date>_<time>.log` |

The data directory is private to your user (mode 0700). Back it up by copying that folder.

## Bitwarden SSH agent

OpnTerm can sign in with keys held by the Bitwarden desktop app, so the private key
never leaves Bitwarden.

1. In Bitwarden desktop, open Settings, turn on **Enable SSH agent**, and add your SSH
   key to your vault.
2. In OpnTerm, open **Credentials**, create a credential, and choose the SSH agent
   sign-in type. Click **Detect Bitwarden agent** to fill in the socket path.
3. Use that credential on a host, or set it as a folder default so every host below
   inherits it.

OpnTerm looks for the agent socket in these places: your `SSH_AUTH_SOCK`,
`~/Library/Containers/com.bitwarden.desktop/Data/.bitwarden-ssh-agent.sock` (App Store
build), `~/.bitwarden-ssh-agent.sock`, and the 1Password agent socket. Depending on your Bitwarden settings it may ask
you to approve sign-ins.

## Import and export

- **Export** a whole workspace, or a single folder or host, from the sidebar's
  context menu. The result is an `.opnterm` file with the folder tree, host settings,
  folder defaults and known host keys.
- By default an export contains **no secrets**: credentials keep their name, username
  and type, and the importer marks them "needs secret".
- Tick **Include passwords and keys** to add secrets. The whole file is then encrypted
  with a passphrase you choose (at least 12 characters), using Argon2id and
  XChaCha20-Poly1305. Without the passphrase the file is unreadable.
- **Import** shows a preview of what will be added. If a host with the same name and
  address already exists, you choose to keep both, skip, or replace.
- The file format is versioned and documented in [docs/export-format.md](docs/export-format.md),
  so other tools can read and write it. Newer versions of OpnTerm always import older files.

## Security model

- Secrets (passwords, private keys, passphrases) are stored only inside an encrypted
  vault. They are never written to disk as plain text, and never to logs.
- The vault key comes from your master password using **Argon2id**
  (64 MiB memory, 3 passes), and items are sealed with **XChaCha20-Poly1305**.
  Each vault also has a **personal recovery key**, shown once at setup.
- There is no way to reset a forgotten master password without the recovery key. That
  is deliberate.
- The vault locks after 15 minutes of inactivity (changeable in Settings) and on
  request. Locking forgets the keys; open sessions stay connected.
- SSH host keys are remembered. If a server's key changes, OpnTerm stops and shows both
  fingerprints before you decide anything.
- Phase 1a has no server and does not sync. Everything stays on your Mac. The only
  network request OpnTerm makes by itself is a daily check for a newer GitHub release,
  which you can turn off in Settings.
- Touch ID unlock is not in 1a; it arrives with the first signed release.

## Build from source

You need a recent stable Rust toolchain (see `rust-version` in `Cargo.toml`).

```sh
git clone https://github.com/Stevy2191/OpnTerm
cd OpnTerm
cargo run -p opnterm-mac --release
```

Run the checks CI runs:

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Tests that need Docker (real SSH and Telnet servers) are ignored by default. Start the
fixtures and include them:

```sh
docker compose -f tests/fixtures/compose.yml up -d --build --wait
cargo test --workspace -- --include-ignored
```

To build the dmg yourself, on a Mac: `cargo install cargo-packager --locked` and
`cargo packager --release -p opnterm-mac --formats dmg`.

The GPUI app builds on macOS. On Linux the library crates build and test, and the app
needs `libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libvulkan-dev libxcb1-dev
libfontconfig-dev`.

## Contributing

Issues and pull requests are welcome. Please use conventional commit messages
(`feat:`, `fix:`, `docs:`, `chore:`), since release notes are generated from them, and
make sure the checks above pass. Every source file starts with an
`SPDX-License-Identifier: GPL-3.0-or-later` line.

## Roadmap

| Phase | Scope | Status |
|---|---|---|
| **1a** | Mac app: tabs and splits, sidebar and folders, local shell, SSH (agent, vault, legacy), Telnet, vault, credentials and inheritance, import/export, network scan, in-app updates | Done |
| **1b** | SFTP Files tab: folder tree, grid and list views, transfers, Open files here, Edit on my Mac | Done (multi-select and drag and drop with Finder still to come) |
| **2** | Highlighting profiles, snippets, more skins, skin import/export | In progress |
| **3** | Self-hosted server: accounts, passkeys, encrypted sync between devices | In progress |
| **4** | Gateway: reach private networks through the server | Planned |
| **1c** | RDP | Later (the Windows app covers it for now) |
| **1d** | Serial console (USB console cables) | Later |
| **5** | VNC | Planned |
| **6** | Organizations: shared folders and credentials | Planned |
| **7** | Automation scripts | Planned |

## License

The desktop app and all shared crates are licensed under
**GPL-3.0-or-later** (see [LICENSE](LICENSE)). The server, when it arrives in phase 3,
will be **AGPL-3.0-or-later**. Third-party notices are in [NOTICE](NOTICE).
