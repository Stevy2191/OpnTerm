<p><img src="packaging/logo/opnterm-icon.svg" alt="OpnTerm logo" width="96" height="96"></p>

# OpnTerm

A fast, native terminal and connection manager for macOS and Linux, written in Rust.
Keep all your SSH and Telnet hosts in one organised sidebar, with credentials in an
encrypted vault, and open them in tabs and split panes next to a local shell.

Runs on Apple Silicon Macs and on x86-64 Linux: Debian, Ubuntu, Fedora and Arch
([install on Mac](#install-the-mac-app), [install on Linux](#install-on-linux)). An
Android app is on the way ([Android](#android)).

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
  <tr>
    <td><img src="docs/screenshots/steampunk.png" alt="The Steampunk skin with Cisco output highlighted and the gauge status bar"></td>
    <td><img src="docs/screenshots/cursed.png" alt="The Cursed skin with the heartbeat status bar"></td>
  </tr>
  <tr>
    <td align="center">Steampunk skin, Cisco IOS highlighting</td>
    <td align="center">Cursed skin</td>
  </tr>
  <tr>
    <td colspan="2"><img src="docs/screenshots/tmux.png" alt="The tmux session browser with a live pane preview"></td>
  </tr>
  <tr>
    <td colspan="2" align="center">tmux session browser</td>
  </tr>
  <tr>
    <td colspan="2"><img src="docs/screenshots/highlighting.png" alt="The highlighting profile editor with a live preview"></td>
  </tr>
  <tr>
    <td colspan="2" align="center">Highlighting profile editor</td>
  </tr>
</table>

<sub>Screenshots use sample hosts and were taken on Linux. On macOS the title bar shows
the standard window buttons and shortcuts read ⌘ (for example ⌘K to search hosts).</sub>

> **Status:** pre-release. Apple Silicon Macs and x86-64 Linux (Debian, Ubuntu, Fedora,
> Arch). Terminals, SSH, Telnet, SFTP
> files, highlighting, snippets and skins work today. A self-hosted sync server is
> planned next (not started yet), and RDP, serial and VNC come later. See the
> [roadmap](#roadmap).

## Features

**Terminal**
- Local shell tab (your login shell), tabs and split panes
- Scrollback (10,000 lines by default), search, selection, copy and paste with a
  confirmation for multi-line pastes, zoom, clickable URLs
- Optional copy on select and right-click paste (Settings > Terminal); otherwise a
  right-click opens a menu with Copy, Paste and Open files here
- Dragging a selection past the top or bottom edge scrolls the terminal (faster the
  further you go), so long output can be selected without the scroll wheel
- Mouse support for programs that ask for it (tmux, vim, htop, mc): clicks, drags and
  the wheel go to the program. Hold Shift to select text with OpnTerm instead. Programs
  may copy to the clipboard (OSC 52) but can never read it.
- Optional plain-text session logs in `~/OpnTerm Logs/`
- **Fill sudo password** (per host or folder, SSH): when sudo asks for a password, the
  terminal offers the password the host signs in with. Press Enter to fill it, or Esc
  (or just start typing) to enter it yourself. Off by default; works inside tmux too.
- Five built-in skins: Default Dark and Default Light (or follow macOS), Copper,
  Steampunk (brass frame, gauges for traffic in and out, index-card snippets) and
  Cursed (blood drips, blackletter, a heartbeat status bar), plus font settings.
  Skins can be shared as `.opnskin` files (see [Make a skin](#make-a-skin))

**Highlighting**
- Output is coloured by device type: interfaces, up/down, IP and MAC addresses, VLANs,
  log messages, prompts, errors. Built-in profiles for Cisco IOS, Junos and Linux.
- The profile is set per host or folder (Device type), or auto-detected from the first
  lines of the session; the status bar shows it ("Cisco IOS · auto-detected")
- Only text the device left uncoloured is changed, so `ls --color` and coloured prompts
  stay as they are, and full-screen programs (vim, htop, less) are never recoloured.
  Copied text, search and session logs are unchanged.
- Settings > Appearance & highlighting has an editor with a live preview: rules,
  patterns, colours, bold/italic/underline, whole-line rules, new profiles, import and
  export (see [Highlighting profiles](#highlighting-profiles))

**Snippets**
- A Snippets panel on the right (⌥⌘S, or View > Snippets) with the commands you send
  often. Send to this tab, to tabs you picked with ⌘-click, or to all tabs; sending to
  several tabs asks first, and disconnected tabs are skipped and reported
  ("Sent to 2 of 3 tabs (1 disconnected)")
- `{name}` in a snippet asks for a value before sending (`int {port}`). Other braces,
  such as JSON, Junos `{ … }` blocks and `${VAR}`, are sent as written, and `{{port}}`
  sends the text `{port}`
- A snippet can be shown for one device type only; snippets are stored in the
  encrypted vault and included in whole-workspace exports

**SSH**
- Password, private key, keyboard-interactive, and SSH agent sign-in
  (including the Bitwarden SSH agent)
- Known hosts with a clear warning if a server's key changes
- Legacy device support, off by default and switchable per host or per folder (see
  [legacy SSH support](docs/legacy-ssh-support.md)): `diffie-hellman-group14-sha1`,
  `diffie-hellman-group1-sha1`, `ssh-rsa` (SHA-1), `ssh-dss`, `aes128-cbc`,
  `aes256-cbc`, `3des-cbc`, `hmac-sha1`
- **Port forwarding**: set forwards per host (host editor > Forwarding). A **local**
  forward (like `ssh -L`) makes a port on your computer reach a host and port as the
  server sees them, for example `localhost:5433` to `db.internal:5432`; a **SOCKS**
  forward (like `ssh -D`) is a SOCKS5 proxy, so a browser set to `localhost:1080`
  browses from the server's network, with names looked up by the server. Forwards
  start when the host's terminal tab connects and stop when it closes (closing asks
  first), riding the tab's own connection with no second sign-in. They listen on
  this computer only unless you allow other computers for a local forward. The tab
  shows a mark while they run, and the status bar shows how many are running (click
  it for each forward's state and connections) and why one could not start, for
  example "port 8080 is already in use". A second tab to the same host leaves them
  to the first tab.
- **Tunnels**: run a host's forwards without a terminal tab (right-click the host >
  Start tunnels), or tick "Start as a tunnel when OpnTerm opens" in its Forwarding
  tab. A tunnel signs in on its own connection and reconnects by itself when that
  drops, waiting 1, 2, 5, 10, then 30 seconds between tries (at once when the
  computer wakes). It never asks anything when it reconnects: if signing in again
  would need a password or a host key check, or the server refuses, it stops and
  says why. The sidebar marks the host, and the status bar counts the tunnels
  whichever tab is open; click the count to stop, retry or restart them. Quitting
  with forwards or tunnels running asks first. Remote forwards (`ssh -R`) and jump
  hosts are planned.

**tmux**
- **Start in tmux**: turn it on for a host or a whole folder (host editor > Terminal, or
  folder settings) and every SSH tab attaches to its own tmux session on the server, or
  makes one (`opnterm-<host>`, then `opnterm-<host>-2` for a second tab). Programs keep
  running if the connection drops or you close the tab, and Reconnect, or opening the
  host again, brings you back to the same session, even if you renamed it in tmux.
- A server without tmux gets the normal shell and a one-line note. Highlighting keeps
  working inside tmux, and tmux's mouse mode is on for these sessions: the wheel
  scrolls tmux's history, clicks pick panes, and a drag selects and copies to the
  clipboard. Hold Shift to select with OpnTerm instead.

- **tmux sessions**: right-click an SSH host and choose tmux sessions (or Shell > tmux
  Sessions) for a tab that lists every session, window and pane on the server, with a
  live preview of the selected pane. Create, rename, split and kill sessions, windows
  and panes, and **Attach** opens a terminal tab in that session at the window and pane
  you picked.

**Telnet**
- Plain Telnet for switches, routers and other gear that still needs it

**Files (SFTP)**
- Every SSH host in the sidebar has a **>_** button (terminal) and a folder button
  (files). The Files tab is a file manager for the server: a folder tree, Back /
  Forward / Up, a clickable path (or type one), search, sort by name, size or date,
  a grid of icons or a list (links show where they point), and a right-click menu.
  Select several items with ⌘-click or Shift-click (Ctrl-click on Linux), and drag
  files or folders from Finder onto the server pane, or onto a folder in it, to upload
  them. Upload and download files or whole folders with progress, new folder or file,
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
  sorting. Drag its right edge to make it wider (hover a host for its full name), or
  hide it with ⌘B (Ctrl+Shift+B on Linux) or the button in the title bar. Create a folder with the **+** next to the workspace name, by right-clicking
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
- **Import SSH config**: add the hosts from your `~/.ssh/config` (right-click a folder,
  or Shell > Import SSH Config). It reads `HostName`, `Port`, `User` and
  `IdentityFile`, follows `Include`, and applies `Host *` defaults the way `ssh` does.
  A key without a passphrase is copied into the encrypted vault; a key with one is
  used through the SSH agent (load it with `ssh-add`); hosts with no key ask for the
  password. Hosts you already have start unticked. `Match` blocks are skipped, and
  hosts behind `ProxyJump` are added as direct connections for now.

RDP, VNC and Serial show up in the host editor as "Coming in a later release".

## Install the Mac app

1. Download `OpnTerm_<version>_aarch64.dmg` from the
   [Releases](https://github.com/Stevy2191/OpnTerm/releases) page (Apple Silicon Macs).
   Optionally check it against `SHA256SUMS`: `shasum -a 256 -c SHA256SUMS` (and check
   that file's signature, see [Verify a download](#verify-a-download)).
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
version, checks that the release's `SHA256SUMS` is signed with OpnTerm's release key
and that the download matches it, replaces the app and restarts. A release without a
valid signature is not installed.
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
| Snippets panel | ⌥⌘S |
| Show or hide the sidebar | ⌘B |
| Pick tabs for a snippet | ⌘-click a tab |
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
| Your highlighting profiles | `~/Library/Application Support/OpnTerm/highlight/<id>.toml` |
| Imported skins | `~/Library/Application Support/OpnTerm/skins/<id>/` |
| Session logs (if enabled) | `~/OpnTerm Logs/<host>-<date>_<time>.log` |

The data directory is private to your user (mode 0700). Back it up by copying that folder.

## Install on Linux

Download the package for your distribution from the
[Releases](https://github.com/Stevy2191/OpnTerm/releases) page (x86-64), optionally
check it with `sha256sum -c --ignore-missing SHA256SUMS` (see
[Verify a download](#verify-a-download) for the signature), and install it:

| Distribution | Package | Install |
|---|---|---|
| Debian 12+, Ubuntu 22.04+ | `opnterm_<version>_amd64.deb` | `sudo apt install ./opnterm_<version>_amd64.deb` |
| Fedora | `opnterm-<version>-1.x86_64.rpm` | `sudo dnf install ./opnterm-<version>-1.x86_64.rpm` |
| Arch Linux | `opnterm-<version>-1-x86_64.pkg.tar.zst` | `sudo pacman -U ./opnterm-<version>-1-x86_64.pkg.tar.zst` |

An AUR package (`opnterm-bin`, so `yay` or `paru` keep OpnTerm updated with the rest of
the system) is ready and will be published once AUR account registration reopens.
Until then, use the package from the Releases page as above.

Then start **OpnTerm** from your applications menu, or run `opnterm`. The package
manager installs what it needs (libxkbcommon, the Vulkan loader, Wayland). OpnTerm
draws with Vulkan, so the machine needs a Vulkan driver: Mesa's (installed with most
desktops; `mesa-vulkan-drivers` on Debian/Ubuntu and Fedora, `vulkan-radeon` or
`vulkan-intel` on Arch) or NVIDIA's. It runs on X11 and Wayland desktops.

To update, install the new release's package the same way; the in-app banner tells
you when one is out. App shortcuts use Ctrl+Shift (Ctrl+Shift+T new tab, Ctrl+Shift+K
search hosts, Ctrl+Shift+, settings) so plain Ctrl keys reach the terminal. Data lives
in `~/.local/share/opnterm/` (or `$XDG_DATA_HOME/opnterm/`).

## Android

The Android app (Android 9+) uses the same Rust core as the desktop: a vault with
fingerprint unlock, your hosts, and SSH and Telnet terminals with an extra-keys row
(Esc, Ctrl, Alt, Tab, arrows) that stay connected in the background. It is installed
from an APK on the Releases page (no Play Store) and updates itself, or through
Obtainium. Syncing hosts from your computers, and pairing a phone to your server by
scanning a QR code, come with the sync server. See
[packaging/android/README.md](packaging/android/README.md) for installing, updates and
the release signing key.

## Verify a download

Every release's `SHA256SUMS` is signed with
[minisign](https://jedisct1.github.io/minisign/) using the release key in
[packaging/release-signing.pub](packaging/release-signing.pub):

```
RWRdORos37zNKYy/rMUoLxTmta7NM6+vuFrjHL9KfKduzr0Szq30ZUE6
```

Download `SHA256SUMS` and `SHA256SUMS.minisig` next to the package, then:

```sh
minisign -Vm SHA256SUMS -P RWRdORos37zNKYy/rMUoLxTmta7NM6+vuFrjHL9KfKduzr0Szq30ZUE6
shasum -a 256 -c --ignore-missing SHA256SUMS   # sha256sum on Linux
```

The first command must print `Signature and comment signature verified` and a trusted
comment naming the release (`opnterm-release vX.Y.Z`). `rsign verify` from
[rsign2](https://crates.io/crates/rsign2) works too. The in-app updater does the same
checks with the key built into the app.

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
- Host keys in the file are **not trusted unless you tick** "Trust the host keys in
  this file" in the preview (only do that for a file from you or someone you trust).
  Otherwise OpnTerm shows each host's fingerprint the first time you connect. A saved
  key is never replaced by an import, and a key of a new type for a host you already
  trust is never imported.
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
- The vault locks after 15 minutes of inactivity (changeable in Settings), when the
  Mac sleeps or its screen locks (on by default; switch it off in Settings >
  Security), and on request. Locking forgets the keys; open sessions and local
  terminals stay connected.
- SSH host keys are remembered. If a server's key changes, OpnTerm stops and shows both
  fingerprints before you decide anything.
  If a server you trust suddenly shows a key of a different type, OpnTerm warns that
  the key type changed instead of asking as if it were a new host, and it always asks
  servers for the key type you already trust first.
- Updates are installed only when the release's `SHA256SUMS` carries a valid signature
  from the release key built into the app, for that exact release (see
  [Verify a download](#verify-a-download)).
- There is no OpnTerm server yet and nothing syncs: everything stays on your computer. The only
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

The app builds on macOS and Linux. The app crate is called `opnterm-mac` for historical
reasons; it also builds the Linux app, which the Linux packages install as `opnterm`. On
Linux it needs these development packages:

- Debian/Ubuntu: `libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libvulkan-dev
  libxcb1-dev libfontconfig-dev`
- Fedora: `libxkbcommon-devel libxkbcommon-x11-devel wayland-devel vulkan-loader-devel
  libxcb-devel fontconfig-devel`

## Contributing

Issues and pull requests are welcome. Please use conventional commit messages
(`feat:`, `fix:`, `docs:`, `chore:`), since release notes are generated from them, and
make sure the checks above pass. Every source file starts with an
`SPDX-License-Identifier: GPL-3.0-or-later` line.

## Highlighting profiles

A profile is a TOML file. Export a built-in one from Settings to start from it.

```toml
version = 1
id = "my-switch"        # 1-40 lowercase letters, digits or dashes
name = "My switch"

[[detect]]              # any pattern matching one of the first 50 lines picks it
pattern = '^[\w.-]+#\s*$'

[[rule]]                # rules apply in order; a later rule wins where they overlap
name = "Interface"
pattern = '\b(Gi|Te)\S*\d'
fg = "slot:interface"   # or a fixed colour, "#79b8ff"
bold = false            # also italic, underline
scope = "match"         # or "line" for the whole line
```

Colour slots: `interface`, `up`, `down`, `ip`, `mac`, `vlan`, `log`, `prompt`,
`error`, `warning`. Each skin gives every slot a colour, so slot rules fit any skin.
Patterns use Rust's `regex` syntax (no look-around or back-references), which runs in
linear time; very large patterns are refused, and only the first 4,096 bytes of a line
are matched. A file from a newer OpnTerm is reported and left untouched.

## Make a skin

A skin is a folder with `skin.toml`, an optional `strings.toml`, and optional fonts
in `fonts/`. Zip it as `name.opnskin` and import it in Settings > Appearance &
highlighting. Export a built-in skin to get a working example. The format is in
[crates/opnterm-skin/README.md](crates/opnterm-skin/README.md); in short:

- `[colors]` sets the 15 required colours (`bg`, `text`, `accent`…) and may add
  optional ones the decorations use: `brass`, `brass.light`, `brass.dark`, `leather`,
  `ember`, `ember.dark`, `glow`, `patina`, `parchment`, `parchment.text`, `blood`,
  `blood.dark`
- `[tokens]` sets fonts and sizes, and `display_font` for headings
- `[variants]` picks the decorations: `tab` (rect, arched, tag), `status_bar` (plain,
  instruments, heartbeat), `button` (flat, pill, seal), `section_header` (label,
  plaque, blackletter), `frame` (none, brass, drips), `title` (plain, nameplate,
  blackletter), `status_dot` (dot, bulb, candle), `terminal_frame` (none, porthole,
  mirror), `card` (card, index_card, slab)
- `[highlight]` gives the highlighting slots their colours
- `strings.toml` changes wording (`new_host`, `search_hosts`, `vault_locked`,
  `snippets`, `send`…); Settings > General > Plain wording turns it off

Skins are data only. An `.opnskin` may hold at most 32 files and 20 MB (10 MB per file),
only `skin.toml`, `strings.toml`, `LICENSE*` and `fonts/*.ttf|otf` (plus font license
texts). Anything else, a path that leaves the folder, a link, or a skin that needs a
newer OpnTerm is refused and nothing is written. Bundle only fonts you may
redistribute, with their license.

## Roadmap

| Phase | Scope | Status |
|---|---|---|
| **1a** | Mac and Linux app: tabs and splits, sidebar and folders, local shell, SSH (agent, vault, legacy), Telnet, vault, credentials and inheritance, import/export, network scan, in-app updates (Mac); Debian/Ubuntu, Fedora and Arch packages | Done |
| **1b** | SFTP Files tab: folder tree, grid and list views, multi-select, transfers, drag and drop from Finder, Open files here, Edit on my Mac | Done |
| **1e** | tmux: start sessions in tmux, session browser, mouse support | Done |
| **2** | Highlighting profiles, snippets, more skins, skin import/export | Done |
| **3** | Self-hosted server: accounts, passkeys, encrypted sync between devices | Next (not started) |
| **4** | Gateway: reach home and private networks with no port forwarding (see below) | Planned |
| **1c** | RDP | Later (the Windows app covers it for now) |
| **1d** | Serial console (USB console cables) | Later |
| **5** | VNC | Planned |
| **6** | Organizations: shared folders and credentials | Planned |
| **7** | Automation scripts | Planned |
| **A** | Android app: vault with fingerprint unlock, hosts, SSH/Telnet terminal with an extra-keys row, background sessions, signed APK updates (Obtainium works too); host sync and QR pairing once the server is ready | In progress |

### Phase 4: the gateway

The goal is to reach servers at home or behind NAT, from anywhere, with no port
forwarding, Cloudflare tunnel or VPN setup:

1. **A small connector** runs on any machine on that network (a Raspberry Pi, a NAS, a
   VM) and dials *out* to a relay: the OpnTerm server or a cheap VPS. Outbound
   connections get through home NAT and CGNAT, so nothing is opened on the router.
2. **WireGuard built into OpnTerm**, in user space (no admin rights, no system VPN).
   Only OpnTerm's own connections use the tunnel.
3. **Direct when possible, relayed when not**: both sides try NAT hole-punching for a
   peer-to-peer path, and fall back to the relay, which only ever sees encrypted
   WireGuard packets.
4. **SSH stays end to end** inside the tunnel, so even a compromised relay sees
   nothing.

Hosts get a "Route: via connector" choice next to today's "Route through a server"
toggle, set per host or per folder. Until then, OpnTerm works over an existing
Tailscale, Headscale or WireGuard network like any other connection.

## License

The desktop app and all shared crates are licensed under
**GPL-3.0-or-later** (see [LICENSE](LICENSE)). The server, when it arrives in phase 3,
will be **AGPL-3.0-or-later**. Third-party notices are in [NOTICE](NOTICE).
