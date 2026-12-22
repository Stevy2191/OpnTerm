# Installing OpnTerm

Back to the [README](../README.md).

## Mac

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
and settings are kept. **View release** opens the release notes instead, and closing the
banner leaves the update in Settings for later. You can also update by hand: download
the new dmg and drag OpnTerm to Applications, choosing **Replace**.

**If you use an OpnTerm server, update it together with every app.** From 0.7.0 the
server and the apps must both be new enough. An older app stops syncing and says to
update the app or the server; a newer one says "Update OpnTerm to keep syncing." What is
on the device still works meanwhile. See [Hosting a server](SERVER.md#server-sessions).

With Settings > General > **Install updates automatically** on, a new release is
downloaded and checked in the background as soon as a check finds it, and installed when
you quit OpnTerm (or right away with **Restart now**).

On first launch you set a master password and get a **recovery key**. Store the key
somewhere safe (a password manager is a good place): it is the only way back in if you
forget the master password.

### Where your data lives (Mac)

| What | Where |
|---|---|
| Hosts, folders, vault | `~/Library/Application Support/OpnTerm/opnterm.db` |
| Settings | `~/Library/Application Support/OpnTerm/settings.json` |
| Your highlighting profiles | `~/Library/Application Support/OpnTerm/highlight/<id>.toml` |
| Imported skins | `~/Library/Application Support/OpnTerm/skins/<id>/` |
| Session logs (if enabled) | `~/OpnTerm Logs/<host>-<date>_<time>.log` |

The data directory is private to your user (mode 0700). Back it up by copying that folder,
or with **Back up OpnTerm…** (see [Moving to a new computer](#moving-to-a-new-computer)).

## Linux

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

To update, click **Update now** in the banner (or Settings > General) when a new
release is out. OpnTerm downloads the package for the way it was installed (.deb, .rpm,
Arch package, or the tarball for the AUR `opnterm-bin` and hand installs), checks it
against the signed `SHA256SUMS` like the Mac app does, installs it with your package
manager (the system asks for your password through polkit) and restarts. For
`opnterm-bin` it builds the new `opnterm-bin` package from the release tarball, as the
AUR PKGBUILD does, so `yay` or `paru` see the new version. A copy installed from
another package (a distribution's own, for example) is left to the package manager, and
**View release** is offered instead. With **Install updates automatically** on, the
update is downloaded and checked in the background and **Install now** only has to
install it. You can always install the new release's package by hand as above. App shortcuts use Ctrl+Shift (Ctrl+Shift+T new tab, Ctrl+Shift+K
go to, Ctrl+Shift+, settings) so plain Ctrl keys reach the terminal. Data lives
in `~/.local/share/opnterm/` (or `$XDG_DATA_HOME/opnterm/`).

## Windows

Windows 10 and 11 (x86-64). Download `OpnTerm-<version>-x64-setup.exe` from the
[Releases](https://github.com/Stevy2191/OpnTerm/releases) page and run it. It installs
for your user only (in `%LOCALAPPDATA%\Programs\OpnTerm`), so it asks for no
administrator password, and adds OpnTerm to the Start menu (and, if you tick it, the
desktop). Remove it from Settings > Apps like any other program. The installer isn't
code-signed yet, so Windows SmartScreen may say it "protected your PC": click **More
info** > **Run anyway**. To check the file first, compare its SHA-256
(`Get-FileHash OpnTerm-<version>-x64-setup.exe`) with the line in `SHA256SUMS`, whose
signature you can check as in [Verify a download](#verify-a-download).

`OpnTerm-<version>-x64-portable.zip` is the same app without an installer: unpack it
anywhere and run `OpnTerm.exe`.

To update the installed app, click **Update now** in the banner (or Settings >
General). OpnTerm downloads the new installer, checks it against the signed
`SHA256SUMS` like the Mac app does, then quits; the installer runs silently and starts
the new version. The portable copy is updated by hand.

Local shell tabs open PowerShell 7 (`pwsh`) when it is installed, otherwise Windows
PowerShell. SSH agent login uses the Windows OpenSSH agent (`ssh-agent` service), which
1Password and Bitwarden can also provide. App shortcuts use Ctrl+Shift, as on Linux.
Data lives in `%APPDATA%\OpnTerm`. "Unlock with my computer login" and Touch ID are
Mac only.

## Moving to a new computer

1. On the old computer, unlock every Local workspace you want to take along, then
   choose **Shell > Back Up OpnTerm…** (or Settings > General > Backup > Back up…).
   Pick a passphrase of at least 12 characters and save the
   `OpnTerm-backup-YYYY-MM-DD.opnbackup` file somewhere you can reach from the new
   computer. The file is encrypted, but it holds your saved passwords and keys: keep it
   (and its passphrase) safe.
2. Install OpnTerm on the new computer and start it. In the first-run window choose
   **Restore from a backup…**, choose a master password (and store the new recovery key),
   then pick the backup file and enter its passphrase.
3. Check the preview and press **Restore**. Your Local workspaces, settings, highlighting
   profiles and skins come back; trusted host keys too, so hosts connect without asking
   again.
4. Server workspaces are not in the backup: sign in to each server account the restore
   lists (Add workspace > Connect to a server) and they sync back.

Session logs (`~/OpnTerm Logs`) and the Dashboard's history stay on the old computer.

## Android

The Android app (Android 9+) uses the same Rust core as the desktop: a vault with
fingerprint unlock, your hosts, and SSH and Telnet terminals with an extra-keys row
(Esc, Ctrl, Alt, Tab, arrows) that stay connected in the background. It is installed
from an APK on the Releases page (no Play Store) and updates itself, or through
Obtainium. Syncing hosts from your computers, and pairing a phone to your server by
scanning a QR code, come with the sync server. See
[packaging/android/README.md](../packaging/android/README.md) for installing, updates and
the release signing key.

## Verify a download

Every release's `SHA256SUMS` is signed with
[minisign](https://jedisct1.github.io/minisign/) using the release key in
[packaging/release-signing.pub](../packaging/release-signing.pub):

```
RWT7zTzCeDI2lrmdBvKX+EhIRoCP8zyHivcaZ+pRyGZYNYj9wxlnbOIg
```

Download `SHA256SUMS` and `SHA256SUMS.minisig` next to the package, then:

```sh
minisign -Vm SHA256SUMS -P RWT7zTzCeDI2lrmdBvKX+EhIRoCP8zyHivcaZ+pRyGZYNYj9wxlnbOIg
shasum -a 256 -c --ignore-missing SHA256SUMS   # sha256sum on Linux
```

The first command must print `Signature and comment signature verified` and a trusted
comment naming the release (`opnterm-release vX.Y.Z`). `rsign verify` from
[rsign2](https://crates.io/crates/rsign2) works too. The in-app updater does the same
checks with the key built into the app.
