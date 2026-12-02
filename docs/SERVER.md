# Hosting a server

Back to the [README](../README.md).

The OpnTerm server holds accounts for you and the people you invite. In this release
it does sign-in only: a server workspace appears in the sidebar, unlocks with its own
master password on any computer, and is empty. Syncing hosts, folders and credentials
through it comes in the next update. The server never sees your master password or
anything in your vault (see [Security model](SECURITY-MODEL.md#server-workspaces)).

It runs in Docker (Compose v2) on any Linux machine, amd64 or arm64, for example a
home server or a Raspberry Pi. The image is
`ghcr.io/stevy2191/opnterm-server`, published with each release from 0.2.6 on.

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/stevy2191/opnterm/main/deploy/install.sh | bash
```

The script checks for Docker and Compose (and explains how to install them if they
are missing; it never installs them itself), then asks:

- the install directory (default `/opt/opnterm`),
- the public URL people will use, for example `https://opnterm.example.net`,
- the port to publish on this machine (default 8740). If the port is taken, it says
  what is using it, suggests the next free one and asks again.

It writes `/opt/opnterm/.env` (mode 0600, with a newly generated
`OPNTERM_SECRET_KEY`), `/opt/opnterm/compose.yml` and the data directory
`/opt/opnterm/data/`, starts the container, waits until it is healthy and prints the
URL and a one-time **setup link**. It uses `sudo` only where it must (creating
`/opt/opnterm`, giving `data/` to the server's user, and running `sudo docker` when
your user can't reach the Docker daemon) and says so first.

Options, for scripts or a second run:

| Option | Meaning |
|---|---|
| `--url URL` | Public URL (required with `--yes` on a first install) |
| `--port N` | Port to publish on this machine |
| `--dir PATH` | Install directory |
| `--yes` | Ask nothing; take the options and the existing settings |
| `--image REF` | Run this image instead of the one on GHCR (saved in `.env` as `OPNTERM_IMAGE`; delete that line to go back) |
| `--no-pull` | Don't pull the image; use one that is already on this machine |

To pass options through the pipe: `curl -fsSL … | bash -s -- --url https://opnterm.example.net --yes`.

> **First release with the server:** GitHub creates the `opnterm-server` package as
> private. Until the owner of this repository makes it public (GitHub → Packages →
> opnterm-server → Package settings → Change visibility → Public), pulling it needs a
> `docker login ghcr.io`. If you publish your own fork, do the same for your package.

## Behind Cloudflare Tunnel (or another reverse proxy)

The server speaks plain HTTP inside your network. Put TLS in front of it, and use
the public `https://` address everywhere:

1. **Tunnel.** In the Cloudflare dashboard (Zero Trust → Networks → Tunnels → your
   tunnel → Public Hostname, called "Published application routes" in newer
   dashboards), add a hostname such as `opnterm.example.net` with
   service type **HTTP** and URL `<server-host>:8740` (`localhost:8740` when
   cloudflared runs on the same machine).
   **With Nginx Proxy Manager in between** (the tunnel already points at NPM): add a
   proxy host in NPM for `opnterm.example.net` forwarding to `http://<server-host>:8740`,
   and add the hostname to the tunnel the same way as your other NPM sites. NPM's
   "Websockets Support" switch can stay on; the server doesn't use WebSockets yet but
   it does no harm.
2. **Public URL.** Install with `--url https://opnterm.example.net` (or answer that at
   the prompt). It must be the exact public address: the server puts it in setup and
   invite links. To change it later, re-run the installer with `--url`.
3. **Trusted proxies.** The server limits sign-in attempts per client address. Behind
   a proxy every request comes from the proxy, so the server takes the real address
   from `CF-Connecting-IP` or `X-Forwarded-For`, but only when the request comes from
   a trusted proxy. By default every private address (10/8, 172.16/12, 192.168/16,
   loopback, fc00::/7) is trusted, which means anyone on your network who can reach
   port 8740 directly could claim to be any address and get around the per-address
   limit. Narrow it to the address the proxy connects from by adding a line to
   `/opt/opnterm/.env`:

   ```sh
   OPNTERM_TRUSTED_PROXIES=192.168.1.20/32
   ```

   Use the LAN address of the machine running cloudflared or NPM. If they run in
   Docker on the same machine as the server, connections arrive from the Docker
   gateway of the server's network: `docker network inspect opnterm_default` shows it
   (`<install-dir-name>_default` if you chose another `--dir`)
   (for example `172.18.0.1`). Several entries are separated by commas. Apply the
   change with `docker compose up -d` in `/opt/opnterm` (with `sudo` if the installer
   needed `sudo docker`; re-running the installer
   keeps the line).

## First run

1. Open OpnTerm. On first launch choose **Connect to a server instead**; otherwise
   open the workspace menu at the top of the sidebar and choose **Add workspace…** →
   **Connect to a server**.
2. Paste the **setup link** the installer printed. It works once, and only while the
   server has no accounts (opening it in a browser just shows these steps). OpnTerm
   checks the server and opens **Create account** with the setup token filled in.
3. Enter your email and a master password, and store the recovery key it shows
   once. This first account is the server's admin.
4. Turn on two-factor sign-in: **Settings → Workspaces**, your server workspace,
   **Two-factor sign-in → Set up…**. Scan the QR code with an authenticator app, enter
   a code, and store the 10 recovery codes (each works once, instead of a code).
5. Invite people: in **Settings → Workspaces**, the admin section of your server has
   **Create invite link**. The link works for one new account, once, for 7 days. The
   other person pastes it into **Add workspace… → Connect to a server** and creates
   their own account.
6. The admin section also has **Allow new users to register** (off by default; then
   only invite links work) and **Require two-factor for everyone** (people without it
   set it up at their next sign-in), plus the user list, where you can disable an
   account.
7. On your other computers: **Add workspace… → Connect to a server**, the server URL,
   then **Sign in** with your email, master password and a code.

## Upgrade, back up and restore

- **Upgrade:** run the same one-liner again (or `--yes` for no questions). It keeps
  `data/` and `.env`, including the secret key, pulls the new image and restarts the
  server. By hand: `docker compose pull && docker compose up -d` in `/opt/opnterm`.
  To stay on one version, set `OPNTERM_VERSION=X.Y.Z` in `.env` (the default is
  `latest`).
- **Back up:** the server backs itself up. In OpnTerm, as an admin, open
  **Settings > Workspaces > Backups**:
  1. **Create the backup key** and store it somewhere safe, apart from the backups
     (a password manager is ideal). It is shown once. Every backup is encrypted with
     it, and no backup can be restored without it.
  2. **Set up** where and when: the server's backup folder or an SFTP server, daily
     or weekly at an hour you choose (UTC), and how many backups to keep. Changing
     this asks for your master password.
  3. **Back up now** makes one at once; the list shows the backups kept.

  Each backup is one file (`opnterm-backup-<date>.obak`) holding a consistent copy
  of the database **and** the server's secret key, encrypted (XChaCha20-Poly1305) so
  that the NAS or SFTP server it is kept on can't read it. The server keeps running
  while it backs up.

  **Where backups go:**
  - **The server's backup folder**, `backups/` in the install directory by default.
    To keep them on a NAS, mount its SMB or NFS share on the server's machine and
    point the installer at it, for example:

    ```sh
    sudo mount -t cifs //nas.lan/backups /mnt/nas-opnterm \
      -o credentials=/root/.nas-credentials,uid=10001,gid=10001,dir_mode=0700,file_mode=0600
    deploy/install.sh --backup-dir /mnt/nas-opnterm
    ```

    (Add it to `/etc/fstab` so it is mounted after a reboot.) The container itself
    can't mount shares; it stays read-only with no capabilities.
  - **An SFTP server.** The OpnTerm server signs in with its own SSH key: copy the
    public key shown in the backup settings into that account's
    `~/.ssh/authorized_keys`. Press **Check host key**, compare the fingerprint with
    the SFTP server's own (`ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub`), then
    save; backups stop if that key ever changes. No password is stored. (SCP is not
    offered: OpenSSH itself has moved to SFTP.)

- **Restore** (on the same machine or a new one; on a new one, run the installer
  first). Copy the backup file to the machine, then:

  ```sh
  deploy/install.sh --restore /path/to/opnterm-backup-20261201T030000Z.obak
  ```

  It stops the server, asks for the backup key, checks the whole backup before
  changing anything, replaces the database (the old one is kept next to it in
  `data/`), puts the backup's secret key into `.env` and starts the server again.
  To only check that a backup and key are good:
  `docker compose run --rm opnterm-server restore --check /backups/<file>`.

  Backing up by hand still works: stop the server and copy **both** `data/` and
  `.env`. Never lose or change `OPNTERM_SECRET_KEY`: it seals everyone's two-factor
  secrets, and with another key nobody with two-factor turned on can sign in.

## Sync

Sign in to the same account on each computer and its server workspaces sync between
them by themselves. There is no button to press: a change is sent about 2 seconds
after you make it, and the other computers pick it up within a minute (on unlock,
and every 60 seconds while unlocked). **Sync now** in Settings > Workspaces is there
if you don't want to wait.

- **What syncs:** folders, hosts, credentials (passwords and keys included), snippets,
  known host keys, workspace defaults and workspace names. An account can hold several
  workspaces; they all unlock with the account's master password.
- **What never leaves the computer:** the master password and the keys derived from
  it, the recovery key, the sign-in (refresh token), conflict notices, and anything in
  a Local workspace.
- **End-to-end encrypted:** each item is encrypted on your computer with the account
  key before it is sent. The server stores only an id, a version number and the
  ciphertext; it can't see names, addresses, usernames or even what kind of item it
  is.
- **Works offline:** every computer keeps a full encrypted copy. With the server down
  you can still unlock, browse, connect and edit; the dot next to the account turns
  grey and your changes sync when the server is back.
- **Conflicts:** when two computers change the same host, changes to different fields
  are combined. If both changed the same field, the later change wins and the other
  version is kept as a conflict notice in Settings > Workspaces, where **Restore** puts
  it back. An edit beats a delete.
- **Workspaces:** an account can hold several workspaces (Home, Lab, ...). Use the
  **+** next to an account in the sidebar (or **Add workspace**) for a new one, and a
  workspace's menu to rename or delete it: that happens on every computer of the
  account. Local workspaces can be created, renamed and deleted the same way and never
  leave the computer. **Remove from this computer** in Settings > Workspaces takes an
  account off one computer only; the server keeps everything.
- **Copy from Local:** Settings > Workspaces > your server workspace > **Copy from
  Local** copies the folders, hosts, credentials, snippets and host keys of a Local
  workspace into the server workspace (new copies; the Local workspace is left as it
  is, so delete it when you are happy).
- **Limits:** one item can be at most 256 KB (a host is about 1 KB, a credential with
  a key about 5 KB). An account can hold 50 000 items and 200 MB. An item over a limit
  stays on your computer, unsynced, and Settings says why.
- **Status dot** next to each account in the sidebar: green synced, amber syncing,
  grey offline, red signed out or an error (hover it for details).
- **Known limitation:** the server can't read or change your items, but a malicious
  server could hold some back, or give a newly signed-in computer an older (genuine)
  version of an item.

## Good to know

- **Account lockout:** after 5 wrong sign-ins an account is locked for 1, then 5, 15
  and at most 60 minutes. Anyone who knows an email address can trigger this; it is
  the price of slowing down password guessing.
- **Keep registration closed** and use invite links. Open registration has no limit on
  how many accounts one address can create, and sign-up says when an email already has
  an account.
- **A forgotten master password can't be recovered** for a server workspace yet: in
  this release the recovery key shown when you created the account can't be used to
  unlock it (it does unlock Local workspaces). Account recovery is planned (phase 3.4).
- The server is **AGPL-3.0-or-later** (see
  [apps/opnterm-server/LICENSE](../apps/opnterm-server/LICENSE)): if you run a modified
  version for others, you must offer them its source.
