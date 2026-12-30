# Hosting a server

Back to the [README](../README.md).

The OpnTerm server holds accounts for you and the people you invite. Each account is a
server workspace in the sidebar, which unlocks with its own master password on any
computer and syncs its hosts, folders and credentials between your devices, encrypted.
From 0.7.0 the server is the hub: it runs sessions, tunnels, checks and scheduled
snippets for the hosts of those workspaces, also with your devices off. The server also
serves a web page for using OpnTerm in a browser.

The server never sees your master password, but **it can read the server workspaces you
hand to it**, passwords and keys included. Local workspaces never reach it. Read
[Security model](SECURITY-MODEL.md#the-server-and-its-workspaces) before you put hosts
on a server. With [admin account recovery](#good-to-know) on, its admins can also read
the vaults of the accounts that take part.

It runs in Docker (Compose v2) on any Linux machine, amd64 or arm64, for example a
home server or a Raspberry Pi. The image is
`ghcr.io/stevy2191/opnterm-server`, published with each release from 0.2.6 on.

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/stevy2191/opnterm/main/deploy/install.sh | bash
```

The script checks for Docker and Compose (and explains how to install them if they
are missing; it never installs them itself), then asks **where to install** it
(offering `opnterm/` in the folder you run it from, so running it in `/srv/docker`
offers `/srv/docker/opnterm`; a folder holding another app's `compose.yml` or `.env`
is refused), **how people will reach this server**, the **port** (8740, or the next
free one), and only what the answer needs:

1. **Through my own reverse proxy** (Nginx Proxy Manager, Traefik, Cloudflare Tunnel,
   …), which does HTTPS: the public `https://` address. At the end it prints what to
   point the proxy at: `http://<this machine>:<port>`, with WebSockets on.
2. **Set up HTTPS for me (Caddy):** the domain. It checks that the domain's DNS
   points at this machine (only a warning when it can't tell, for example behind a
   router) and that ports 80 and 443 are free. Caddy gets and renews a Let's Encrypt
   certificate by itself; the server's own port is then published on `127.0.0.1`
   only, so everything goes through Caddy (the port is therefore not asked, unless
   `--advanced`).
3. **Only on my local network:** nothing more. The address is
   `http://<this machine's LAN address>:8740`, plain HTTP, so use it only on a
   network you trust.

**Host networking and firewalls.** If you answer yes to "Let discovery see this
network fully?", the server listens on the machine itself, and the machine's firewall
applies to it. Your other containers can work without a rule because Docker's
published ports skip `ufw`; this one can't. The sign of a missing rule is a page that
hangs for some seconds and then times out (a 502 or 504 from the proxy), while
`http://localhost:8740/healthz` answers on the server itself. The installer prints the
rule when it sees that `ufw` is on. With a proxy on another machine (its address here is
`192.0.2.30`):

```sh
sudo ufw allow from 192.0.2.30 to any port 8740 proto tcp
```

- **A proxy in Docker on the same machine:** its requests come from its Docker network,
  so allow that network (often `172.16.0.0/12`) instead.
- **Only on your local network:** `sudo ufw allow 8740/tcp`. **Caddy set up here:**
  `sudo ufw allow 80,443/tcp`.
- **firewalld:** `sudo firewall-cmd --permanent --add-port=8740/tcp`, then
  `sudo firewall-cmd --reload` (this opens the port to everyone who can reach the machine).
- **What to forward to:** `http://<the machine's address>:8740`. The container name
  `opnterm-server` does not work with host networking, and `localhost` inside the
  proxy's container is that container.

To go back to Docker's network, re-run the installer with `--discovery-network bridge`.

If the port you enter is taken, it says what is using it, suggests the next free one
and asks again. **Which proxy addresses to trust** for visitors' addresses is not asked
unless you run it with `--advanced` (see
[Behind your own reverse proxy](#behind-your-own-reverse-proxy), step 3).

Before writing anything it shows what it will do ("This will: create /srv/docker/opnterm …,
run … on port 8740, make it reachable at …") and asks **Continue? [Y/n]**.

**Re-running it upgrades** the install in place without asking anything but that
confirmation. It finds the install by itself (the folder Docker Compose runs the
server from, `/opt/opnterm`, the current folder or its `opnterm/`), wherever you run
it from; to install a second server elsewhere, give `--dir`. It keeps `data/`, `.env`
with the secret and sessions keys, the backups and the published tunnel ports, and
says so. To change how the server is reached or its port, run it with `--reconfigure`
(the current answers are the defaults), or give the option on the command line. Everything else is set up in the app afterwards (see
[Where settings live](#where-settings-live)).

It writes `.env` in the install folder (mode 0600, with a newly generated
`OPNTERM_SECRET_KEY` and `OPNTERM_SESSIONS_KEY`, see
[Server sessions](#server-sessions)), `compose.yml`, the
[`opnterm-server` command](#the-opnterm-server-command) and the data directory
`data/`, starts the container, waits until it is healthy and prints the
URL. On a first install it then asks for the **admin account's user name and email**,
makes the account and prints its **temporary password** (see [First run](#first-run));
with `--yes` and no `--admin-user`, it prints a one-time **setup link** instead. The examples below use `/opt/opnterm`, the folder
`--yes` installs to when no `--dir` is given; use your own folder instead. It uses
`sudo` only where it must (creating the install folder when your user can't, giving
`data/` to the server's user, linking `/usr/local/bin/opnterm-server`, and running
`sudo docker` when your user can't reach the Docker daemon) and says so first.

Options, for scripts or a second run:

| Option | Meaning |
|---|---|
| `--proxy own\|caddy\|local` | How people reach the server (default `own` with `--yes`; `http` is the same as `local`) |
| `--url URL` | Public address (required with `--yes` on a first install behind your own proxy) |
| `--domain NAME` | Domain for `--proxy caddy` |
| `--dir PATH` | Install folder (asked on a first install, offering `opnterm/` in the current folder; `/opt/opnterm` with `--yes`) |
| `--port N` | Port on this machine (asked on a first install; default 8740, or the next free one) |
| `--discovery-network host\|bridge` | Asked on a first install: "Let discovery see this network fully?" `host` runs the server (and the bundled Caddy) with host networking (Linux), so [network discovery](#network-discovery) finds MAC addresses, manufacturers and Bonjour names; `bridge` (the default) keeps Docker's own network. Kept on a re-run |
| `--admin-user NAME`, `--admin-email ADDRESS` | The admin account, made once the server runs (asked on a first install). The user name is 1 to 32 letters, digits, `.`, `_` or `-`, starting with a letter or a digit. Without them and with `--yes`, the installer prints the setup link |
| `--capture yes\|no` | Never asked. With host networking, `yes` lets the capture helper hear ARP and DHCP between scans; it only adds to devices a scan already found, needs the `NET_RAW` right and gives up `no-new-privileges` for the container (default `no`; kept on a re-run) |
| `--trusted-proxies LIST\|docker\|private` | Your own proxy's IPs or CIDRs, comma-separated (`OPNTERM_TRUSTED_PROXIES`); `docker`: the gateway of the server's Docker network; `private`: any private address (the server's default) |
| `--advanced` | Also ask which proxy addresses to trust (and the port on an upgrade or with Caddy) |
| `--reconfigure` | On an existing install, ask the questions again |
| `--yes` | Ask nothing; take the options and the existing settings |
| `--image REF` | Run this image instead of the one on GHCR (saved in `.env` as `OPNTERM_IMAGE`; delete that line to go back) |
| `--no-pull` | Don't pull the image; use one that is already on this machine |
| `--backup-dir PATH`, `--restore FILE` | See [Upgrade, back up and restore](#upgrade-back-up-and-restore) |
| `--publish-ports RANGE\|none` | Older scripts only: ports for published tunnels. Use [`opnterm-server publish`](#the-opnterm-server-command) instead |

To pass options through the pipe: `curl -fsSL … | bash -s -- --url https://opnterm.example.net --yes`.

> **First release with the server:** GitHub creates the `opnterm-server` package as
> private. Until the owner of this repository makes it public (GitHub → Packages →
> opnterm-server → Package settings → Change visibility → Public), pulling it needs a
> `docker login ghcr.io`. If you publish your own fork, do the same for your package.

## The opnterm-server command

The installer puts a small command next to `compose.yml`
(`/opt/opnterm/opnterm-server`) and links it as `/usr/local/bin/opnterm-server`
(when it can't, run it by its full path). Run it on the server's machine:

| Command | What it does |
|---|---|
| `opnterm-server publish PORT` or `publish A-B` | Lets server tunnels be published on these ports of this machine, then restarts the server (a few seconds) |
| `opnterm-server unpublish PORT`, `A-B` or `all` | Stops publishing them, then restarts the server |
| `opnterm-server ports` | Lists the published ports |
| `opnterm-server status` | The server's address, ports and container state |
| `opnterm-server reset-admin-password` | A new temporary password for the admin account the installer made, while it still waits for its first sign-in (good for 24 hours again). Printed here only, never logged |
| `opnterm-server upgrade` | Backs up, then runs the installer again with `--yes` (other options are passed on; with `--reconfigure` it asks) |
| `opnterm-server apply-update` | Carries out an update an admin asked for on the web page (the `opnterm-update` systemd unit runs it; see [Upgrade](#upgrade-back-up-and-restore)) |
| `opnterm-server rollback [FILE] [--yes]` | Goes back to the state before the last update (or `FILE`, an `opnterm-pre-update-*.tar.gz`) |

Publishing is done here because Docker can't add a port of this machine from inside
the container. Ports must be 1024 or above, free on this machine, outside the
server's own tunnel ports (`OPNTERM_TUNNELS_PORTS`, `20000-20999`) and not the
server's port; at most 100. The server takes **one range** of published ports
(`OPNTERM_TUNNELS_PUBLISHED_PORTS` in `.env`, mapped in `compose.yml`), so publishing a
port away from it widens the range, mapping the ports in between too, and
unpublishing takes ports off either end (or `all`). Nothing listens on a published
port until an admin publishes a tunnel on it in OpnTerm. If the files belong to
another user, it re-runs itself with `sudo`. Re-running the installer keeps the
published ports.

## Where settings live

Only what Docker or the server needs before anyone can sign in is set in the
terminal (by `install.sh`, recorded in `.env`). Everything else is set on the
server's web page, signed in as the admin, under **Settings** (Users and invites,
Push notifications, Activity & limits, Server & updates), and takes effect at once
with no restart. In the desktop app, **Settings > Workspaces > your server workspace >
Manage server…** opens that page. A server older than 0.3.1 has no admin area on its
web page; the app keeps its own admin controls for it.

| On the web page (admin, Settings) | In the terminal (`install.sh`, `.env`) |
|---|---|
| Registration open or by invite, invite links | Install directory, public URL, port |
| Requiring two-factor | How the server is reached (your own proxy, Caddy, local network), Caddy's domain, trusted proxies |
| | Secret key and sessions key (generated once; never shown in the app) |
| How many sessions each person may have open, and when an unused one ends | Ports for published tunnels (`opnterm-server publish`, a Docker port mapping) |
| How long run history is kept | Backup folder on this machine (`--backup-dir`) |
| Disabling and enabling accounts | Relay rules and limits, server sessions limits, tunnel port range (`.env` only, see below) |
| Push notifications (ntfy) | Host networking and passive capture for discovery (`install.sh`), discovery limits (`.env`) |
| Backups: on or off, when, where (this machine's folder or an SFTP server), the backup key | Restoring a backup (`--restore`) |
| Publishing and unpublishing tunnels | Changing the sessions key (`OPNTERM_SESSIONS_KEY_PREVIOUS`) |

The web client has no admin screens yet: the admin settings are in the desktop
app only.

## Behind your own reverse proxy

The server speaks plain HTTP inside your network. Put TLS in front of it with the
proxy you already run (Nginx Proxy Manager, Traefik, Cloudflare Tunnel, …), answer
**1) Through my own reverse proxy** in the installer, and use the public `https://`
address everywhere:

1. **Point the proxy at the server:** `http://<server-host>:8740` (the installer
   prints the exact address at the end), with WebSockets on. If the server uses host
   networking and the page hangs, see
   [Host networking and firewalls](#install). For example:
   - **Cloudflare Tunnel:** in the Cloudflare dashboard (Zero Trust → Networks →
     Tunnels → your tunnel → Public Hostname, called "Published application routes"
     in newer dashboards), add a hostname such as `opnterm.example.net` with service
     type **HTTP** and URL `<server-host>:8740` (`localhost:8740` when cloudflared
     runs on the same machine).
   - **Nginx Proxy Manager in between** (the tunnel already points at NPM): add a
     proxy host in NPM for `opnterm.example.net` forwarding to
     `http://<server-host>:8740`, and add the hostname to the tunnel the same way as
     your other NPM sites. Turn on NPM's "Websockets Support": the web client's
     terminals need it (Cloudflare Tunnel passes WebSockets on by itself). Leave NPM's
     "Cache Assets" off: the server already tells browsers when its files change,
     and a proxy cache can mix files of two releases after an update (servers
     before 0.4.0 then show a blank page; a hard refresh after turning it off fixes
     it).
2. **Public address.** The installer asks for it (or `--url
   https://opnterm.example.net`). It must be the exact public address: the server
   puts it in setup and invite links. To change it later, re-run the installer with
   `--reconfigure` or `--url`.
3. **Trusted proxies.** The server limits sign-in attempts per client address. Behind
   a proxy every request comes from the proxy, so the server takes the real address
   from `CF-Connecting-IP` or `X-Forwarded-For`, but only when the request comes from
   a trusted proxy. By default every private address (10/8, 172.16/12, 192.168/16,
   loopback, fc00::/7) is trusted, which means anyone on your network who can reach
   port 8740 directly could claim to be any address and get around the per-address
   limit (people coming in through the proxy can't: the server only reads the
   address the proxy added). That is fine on a home network you trust. To trust
   only your proxy, run the installer with `--advanced`: it asks where the proxy runs
   and writes only its address as `OPNTERM_TRUSTED_PROXIES` in `.env`, for example:

   ```sh
   OPNTERM_TRUSTED_PROXIES=192.168.1.20
   ```

   - **Somewhere else:** enter the LAN address of the machine running the proxy
     (cloudflared, NPM, Traefik). Several entries are separated by commas; CIDRs such
     as `192.168.1.0/24` work too.
   - **In Docker on this machine:** connections arrive from the Docker gateway of the
     server's network, which the installer finds once the network exists. By hand:
     `docker network inspect opnterm_default` shows it (`<install-dir-name>_default`
     if you chose another `--dir`), for example `172.18.0.1`.

   Without questions: `--trusted-proxies 192.168.1.20` (or `docker`, or `private` to
   go back to the default). You can also edit the line yourself and apply it with
   `docker compose up -d` in `/opt/opnterm` (with `sudo` if the installer needed
   `sudo docker`); re-running the installer keeps the line.

**Other reverse proxies** (for the web client's terminals and files): the browser
opens a WebSocket at `/v1/relay`, so the proxy must pass the `Upgrade` and
`Connection` headers on and must not close a connection that is quiet for a while.
The server pings every 30 seconds, so any idle timeout above a minute is enough.

- **Cloudflare Tunnel:** nothing to do; WebSockets pass on by themselves (100 seconds
  idle limit, which the pings keep clear of).
- **Nginx:**

  ```nginx
  location / {
      proxy_pass http://<server-host>:8740;
      proxy_http_version 1.1;
      proxy_set_header Upgrade $http_upgrade;
      proxy_set_header Connection $http_connection;
      proxy_set_header Host $host;
      proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
      proxy_read_timeout 3600s;
      client_max_body_size 16m;  # sync sends up to 6 MiB at once
  }
  ```

- **Caddy:** `reverse_proxy <server-host>:8740` passes WebSockets on as it is.
- **Traefik:** a plain HTTP router and service for the server pass WebSockets on;
  nothing extra to set.
- **Nginx Proxy Manager:** turn on "Websockets Support" for the proxy host.

## First run

### With the installer's admin account

The installer asked for the admin's user name and email and printed a temporary
password (20 characters, good for 24 hours):

1. Open the server's address in a browser and sign in with the user name (or the
   email) and the temporary password.
2. Choose your **master password**. The vault is made in the browser; the server
   never sees the password. The temporary password stops working now.
3. Store the **recovery key** shown once. If the server requires two-factor, set it
   up next; otherwise it is offered once the vault opens.
4. Go on from step 4 below. The apps sign in with the user name or the email.

The server keeps only a slow hash of the temporary password, never the password, and
never logs it. Lost or expired before the first sign-in: run
`opnterm-server reset-admin-password` on the server's machine (re-running the
installer does the same). Once the master password is chosen there is nothing to
reset: a forgotten master password takes the recovery key. The desktop apps don't
take the temporary password; they ask you to finish in a browser first.

Without a terminal (`--yes`), give `--admin-user` and `--admin-email`, or use the
setup link below. In the container the commands are
`opnterm-server create-admin --username NAME --email ADDRESS` and
`opnterm-server reset-admin-password`; `create-admin` is refused once an account is in
use.

### With the setup link

1. Open the **setup link** the installer printed (`https://<your server>/#setup=…`) in
   a browser. It works once, and only while the server has no accounts.
2. Create the admin account there: your email, a master password, and the recovery
   key it shows once. The vault is made in the browser; the server never sees the
   password.
3. Turn on two-factor sign-in when the page offers it (or later in **Settings →
   Account**). Scan the QR code with an authenticator app, enter a code, and store the
   10 recovery codes (each works once, instead of a code).
4. Invite people: on the web page, **Settings → Users and invites → Create invite
   link**. The link works for one new account, once, for 7 days. The other person
   opens it in a browser, or pastes it into the app's **Add workspace… → Connect to a
   server**, and creates their own account (**Join with an invite**).
5. The same section has **Allow new users to register** (off by default; then only
   invite links work) and **Require two-factor for everyone** (people without it set
   it up at their next sign-in), plus the user list, where you can disable an
   account.
6. In the desktop app: on first launch choose **Connect to a server instead**;
   otherwise open the workspace menu at the top of the sidebar and choose **Add
   workspace… → Connect to a server**. Enter the server's address, then **Sign in**
   with your email (or user name), master password and a code.

From 0.4.4 the app no longer makes a server's first account: pasting the address of
a server with no accounts offers **Open the web page** instead. A server older than
0.3.1 has no set-up page, and the app still makes its first account with the setup
link.

Every account has a **user name**, which signs in like the email. Accounts get one
from their email (the part before `@`, with a number added when it is taken),
including accounts made before 0.4.4. Change it on the web page in **Settings →
Account → User name**.

## Upgrade, back up and restore

- **Upgrade:** `opnterm-server upgrade`, or run the same one-liner again (it asks
  only to confirm; `--yes` for no questions). It keeps `data/`, `.env` (including the
  secret key) and the published tunnel ports, moves to the newest release (never
  back to an older one), pulls its image and restarts the server. You can go straight
  to the newest release from any older one. `--version X.Y.Z` runs that release instead.
  When the version changes, it first stops the server for a moment and backs up
  `data/`, `.env` and `compose.yml` to `backups/opnterm-pre-update-…tar.gz` in the
  install folder, as an update from the web page does: `opnterm-server rollback` goes
  back to it. If that backup cannot be written, nothing is upgraded (`--no-backup`
  upgrades without one). With `minisign` installed on the host
  (`apt install minisign`), the image is pinned to its signed digest. By hand:
  `docker compose pull && docker compose up -d` in `/opt/opnterm`.
  To stay on one version, set `OPNTERM_VERSION=X.Y.Z` in `.env` (the default is
  `latest`).
- **From any older version:** go straight to the newest one; no steps in between. The
  server brings its data up to date when it starts. Back up first
  (`opnterm-server upgrade` makes no backup itself): an older version refuses data a
  newer one has opened. From before 0.7.0 use `opnterm-server upgrade`, which adds the
  sessions key the server now needs, and update every app at the same time.
- **Update from the web page:** with **Tell me when a newer server is out** on
  (the web page's Settings > Server and updates), the server asks GitHub at most once an hour, or at once with
  **Check now**. The server's version shows beside the OpnTerm name at the top of
  the sidebar; for an admin it reads `v0.4.4 -> v0.4.5` when a newer release is out,
  and clicking it opens Server and updates. There **Update to X.Y.Z** asks the host
  to update. The server itself never touches Docker: it only writes
  `data/update/request`. The installer sets up a systemd path unit
  (`opnterm-update.path`) that sees it and runs `opnterm-server apply-update` as
  root, which:
  1. takes only a newer `X.Y.Z` than the running server (nothing else in the
     request is read), and refuses when `OPNTERM_IMAGE` names your own image;
  2. runs only an image whose digest the release signed: the server (before it
     asks) and the updater (again, on the host, with `opnterm-server
     verify-release` from the running image, in a container with no network)
     download the release's `server-image.json` and `server-image.json.minisig`
     and check them against the release key (`packaging/release-signing.pub`) and
     the release's version. A release without them (before 0.6.2), a bad
     signature, another release's manifest, or `latest` is refused, with nothing
     changed. Also refused: a `compose.yml` from before pinning (run `opnterm-server
     upgrade` once);
  3. stops the server and writes a backup,
     `backups/opnterm-pre-update-<old>-to-<new>-<UTC time>.tar.gz` in the install
     folder (`data/`, `.env` and `compose.yml`; 0600, the newest 5 kept). It is not
     encrypted, since it holds `.env` with the secret key, so it always stays in
     the install folder on this machine, never on a share set in
     `OPNTERM_BACKUP_DIR`;
  4. sets `OPNTERM_VERSION` and `OPNTERM_PINNED=ghcr.io/stevy2191/opnterm-server@sha256:…`
     in `.env` (so the server runs that exact image, not a tag that could be moved),
     pulls it and starts it. If the pull fails, the old version is started again;
     if the new server does not answer within 2 minutes, it goes back to the
     version and the data from before by itself, and the page says so. A missing
     `OPNTERM_SESSIONS_KEY` is made first (the server does not start without one
     from 0.7.0 on).

  With `minisign` on the host, the updater checks the signature with it rather than
  with the running server, so a server from before 0.6.2 (which cannot check it)
  can still be updated from the web page.

  The installer pins the same way when `minisign` is installed on the host
  (`latest` is resolved to the newest release); without it, or for a release from
  before 0.6.2, it runs the tag and says so. The release workflow publishes the
  signed `server-image.json` (version, image digest, per-platform digests, source
  commit) after the image, with the release key, so it is not part of `SHA256SUMS`.

  The page shows the progress and reloads once the new server answers.

- **Undo an update:** **Go back to X.Y.Z** on the web page (from 0.7.2, Settings >
  Server & updates), or `opnterm-server rollback` on the host, puts the server back
  to how it was before the last update: the version **and** the data (`data/`, `.env` and
  `compose.yml` from the backup made then). Anything changed since (accounts, synced
  items) is undone; the data from after the update is kept aside as
  `data.before-rollback-<time>`, so delete that once all is well. The host goes back only
  to the backup it made itself: its checksum is in `.before-update` in the install
  folder, which the server's container cannot write. The button needs the host's helper
  from 0.7.2: run `opnterm-server upgrade` once if you came from an older version.

  The devices follow. From 0.7.2 on, the desktop and Android apps notice that the server
  was put back and ask first: **Use the server's data** undoes on that device what was
  changed since, after keeping a copy (`before-rollback/` in OpnTerm's data folder, the
  newest 3). With **Not now** the account does not sync, and nothing is sent, until you
  choose. The web page follows by itself; Local workspaces are never touched. Update the
  apps to 0.7.2 before you undo a server update: an older app does not ask, and its
  newer items can stay out of step with the server. Some devices may have to sign in again.

  Without systemd (or with `OPNTERM_NO_UPDATER=1` while installing) there is no button; the page
  says to run `opnterm-server upgrade`. Installs from before 0.4.0 get the updater
  by running the installer (or `opnterm-server upgrade`) once.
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

  **Backups do not hold the server sessions key** (`OPNTERM_SESSIONS_KEY` in
  `.env`). Keep a copy of that line apart from your backups, like the backup key: in
  a password manager, not next to the `.obak` files. Someone who gets a backup and
  its backup key then still can't read anyone's workspaces.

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
  The apps ask before they follow, as after [undoing an update](#upgrade-back-up-and-restore).

  **On a new machine, put your saved `OPNTERM_SESSIONS_KEY` line back yourself.**
  The restore doesn't touch it (the backup doesn't have it), and the installer on a
  new machine generates a new one. Replace that line in `.env` with your saved one,
  then `docker compose up -d`. With a new key instead, see
  [If the sessions key is lost](#if-the-sessions-key-is-lost).

  To only check that a backup and key are good:
  `docker compose run --rm opnterm-server restore --check /backups/<file>`.

  Backing up by hand still works: stop the server and copy **both** `data/` and
  `.env` (`.env` holds the sessions key too, so keep that copy as safe as the key). Never lose or change `OPNTERM_SECRET_KEY`: it seals everyone's two-factor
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
- **Encrypted:** each item is encrypted on your computer before it is sent, with its
  workspace's own key. The database holds an id, the workspace's id, a version number
  and the ciphertext. The server has the workspace's key too, sealed to its sessions
  key, and opens items in memory to connect for you.
- **Works offline:** every computer keeps a full encrypted copy. With the server down
  you can still unlock, browse, connect and edit; the dot next to the account turns
  grey and your changes sync when the server is back.
- **Conflicts:** when two computers change the same host, changes to different fields
  are combined. If both changed the same field, the later change wins and the other
  version is kept as a conflict notice in Settings > Workspaces, where **Restore** puts
  it back. An edit beats a delete.
- **Workspaces:** an account can hold several workspaces (Home, Lab, ...). For a new
  one, click the workspace's name at the top left and choose **+ New workspace** (or
  **Add workspace…** in Settings > Workspaces), then **New workspace in** your account; use a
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
- **Known limitation:** a server someone has taken over can read and change the items
  of the workspaces it was handed, hold some back, or give a newly signed-in computer
  an older version of an item.

## Shared workspaces

A workspace of your account can be shared with other accounts of the same server. Every
account may share its own; an admin has nothing to turn on and is in no workspace nobody
invited them to.

- **Share it:** open the workspace's menu, choose **Members...**, type a user name or an
  email and pick a role. Before the first invitation the app says how many saved logins the
  members will see. The answer is the same whether or not the server knows the name.
- **Join:** the other person gets the invitation in the app, the web page or on the phone
  and accepts or declines it. The workspace then syncs like their own.
- **Always one private workspace:** you keep at least one that is not shared. Local
  workspaces can't be shared.

| | Owner | Editor | User |
|---|---|---|---|
| Connect, use Files, run snippets and scripts | Yes | Yes | Yes |
| See saved logins | Yes | Yes | Yes |
| Run an existing schedule now | Yes | Yes | Yes |
| Add, change and delete hosts, logins and snippets | Yes | Yes | No |
| Make and change tunnels and schedules | Yes | Yes | No |
| Trust a new host key for everyone | Yes | Yes | Only for that session |
| Invite, remove, change roles, delete the workspace | Yes | No | No |

- **What belongs to the workspace:** its tunnels, schedules and checks run once for
  everyone, and go on when the person who made them leaves. Every member sees a schedule's
  runs. Sessions and each person's own run history stay private.
- **Notices** about its hosts and schedules go to Owners and Editors. Each can turn them
  off for that workspace in **Members...**.
- **Leaving and removing:** the server stops giving a removed person anything at once and
  ends their sessions on its hosts, and their apps delete their copy at the next sync.
  **Change the passwords they could see:** the app lists the logins.
- **No Owner left:** when nobody who can still sign in is an Owner, an admin can make a
  member one. Every member is told, and the admin sees neither its name nor what is in it.
- **Limits:** 100 members, 50 open invitations, and the room an account has.

**One host instead of a workspace.** **Share host...** in a host's menu (Owners) lets
someone use just that host. They find it under **Shared with me** with its name, address,
status and metrics, and open its terminals, files, containers and services through the
server. They can't change it, and their devices never get its login, notes, folder or jump
hosts. It needs a host the server can connect to by itself; otherwise **Share host...** says
why not. Changes to the host show there too, and deleting it ends the share, as does
**Stop** in **Share host...** or **Remove from Shared with me...** on their side.

The apps and the server must be on the same version for this: update the server and the
apps together.

## Run history

What an account ran (scripts, snippets, Docker and Services actions, tunnels) is kept
by the server so the phone, the desktop app and the web page show the same list.

- **End-to-end encrypted:** each device encrypts an entry with the account key before
  sending it. The server stores the entry's id, when the run started, its size and the
  ciphertext; it can't see hosts, commands or output. Each account sees only its own
  runs.
- **How long:** 90 days unless changed in the admin's settings (1 to 365 days).
  Lowering it drops older entries at once; the rest go in an hourly sweep.
- **Limits:** one entry is at most 256 KB. An account keeps at most 50 MB and 20 000
  entries; past either, the oldest go first.
- **Scheduled snippets** keep their own runs on the server (above, the last 20 per
  schedule for 7 days) and show in the run history from there.
- **Without a server,** each computer and phone keeps the history of what it ran.

## Web client

People can use OpnTerm in a browser at `https://<your server>/app/`. Connecting to
hosts from it works for every account. It can sign in, open SSH and Telnet
terminals side by side, send snippets, highlight terminal output, browse and copy
files over SFTP, and add, change and delete hosts, folders, saved credentials,
snippets and workspace defaults. From 0.4.2 a team can start and run OpnTerm from the
browser alone: importing hosts, backups and restores, and
[network discovery](#network-discovery) need no app.

**It looks and works like the desktop app** (from 0.4.1), so someone who knows one
finds their way in the other:

<table>
  <tr>
    <td width="70%"><a href="screenshots/web.png"><img src="screenshots/web.png" alt="The web page: two terminals side by side and the snippets panel"></a><br><sub>The web page, Default Dark</sub></td>
    <td width="30%"><a href="screenshots/web-phone.png"><img src="screenshots/web-phone.png" alt="The web page on a phone: one terminal and the extra keys"></a><br><sub>On a phone</sub></td>
  </tr>
</table>

- **The menu**, on the left, names each place: **Hosts**, **Dashboard**, **Scripts**,
  **Runs**, **Discovery**, **Credentials**, **Server** (with the number of running
  sessions) and **Settings**. **Collapse** leaves only the icons; the browser
  remembers it.
- **Hosts** opens the host list (search, the workspace's host tree and **+ New
  host**) over the page. Its pin keeps it open beside the page.
- **The title bar** has the workspace, the connect box, notifications, the version and
  your **account** menu: Security, **Lock** and **Sign out**, and for an admin **Users &
  invites** and **Server & updates**. Under it are the tabs (**Dashboard** first, a
  host's **Metrics**, then the terminals and Files) and **Snippets**; the status bar is
  at the bottom.
- **Host rows** show the protocol, and a terminal and a Files button on hover; a
  right-click (a long press on a touch screen) opens the app's menus: Open terminal,
  Open files, Open metrics, Edit, Copy (the address, username, password or private
  key), Rename and Delete, and New host and New folder on a folder or a workspace.
- **Dialogs** are the app's: the editor of hosts and folders, saved
  credentials, snippets, and confirmations.
- **Settings** (in the menu, or Ctrl+Shift+comma) has the app's sections: **General**
  (lock after inactivity, Sync now, passkey, Plain wording, Backup), **Appearance** (skin,
  interface and terminal size), **Account**, **Workspace**, and for an admin the
  server's: **Users and invites**, **Features**, **Sessions**, **Backups**,
  **Recovery**, **Server and updates**. A change not yet saved (the Workspace
  defaults) is saved when you go to another section or click **Done**.
- **Shortcuts** are the app's, with Ctrl+Shift (Cmd+Shift on a Mac): K searches the
  hosts, D and E split right and down, [ and ] go to the previous and next tab, 0
  shows the Dashboard, comma opens Settings, B opens and closes the host list, L locks;
  Ctrl+Alt+S shows the snippets. The browser keeps Ctrl+W and Ctrl+Shift+W, so a
  tab's x or its menu closes it.
- **Signing in and unlocking** show the form on the left and, beside it, the
  logo's torn edge in moving characters, in the skin's colours. The tear shuts while you
  type your master password and runs over the page once you are in (on Cursed, Real
  blood plays instead, as in the desktop app; a click or a key ends it). **Off** (Settings >
  General, and the admin's default on the Sign-in tab of the server's settings) skips
  that last part, and a browser set to reduce motion shows the tear standing still. **Reloading the page** keeps you
  signed in but locked: the master password (or the passkey) opens it again, with no
  email or two-factor code, until the browser closes or you sign out (see
  [the security model](SECURITY-MODEL.md)). Tick **Remember me** when signing in to
  stay signed in after the browser closes too, for as long as the admin allows (30
  days unless changed in **Settings → Users and invites**; 0 there turns it off, and
  a shorter period also applies to browsers already remembered). The vault still
  opens only with the master password or the passkey. After unlocking, the page offers
  the tabs and splits you had (**Open again**): sessions kept on the server and tmux
  sessions go on, others connect anew. Before a reload or closing the page ends a
  terminal, the browser asks.

- **Encryption still happens in the browser.** The master password, the vault and the
  SSH keys exist only in the browser tab, and SSH sessions are encrypted from the tab
  to the host. Host keys are checked in the tab against the known host keys that
  sync, and a key you trust there syncs to your other devices.
- **The weakness of any web app:** the server delivers the page's code, so a hacked
  server could serve a page that steals the master password. For the strongest
  guarantee use the apps; leave the web client off if you don't need it.
- **The server connects for the browser.** A web page can't open a TCP connection, so
  the server opens it and passes the bytes on through a WebSocket. The server sees
  which address and port each session goes to, when, for how long and how many bytes,
  but not what is typed or shown, except for **Telnet, which is not encrypted**: the
  page warns before a Telnet session. Jump hosts are reached from inside the tab's SSH
  session, so the server sees only the first host.
- **Changes sync like the apps'.** A change made in the browser reaches your other
  devices within a minute, and theirs reach the browser. When two devices change the
  same field, the later change wins and the other is kept as a conflict notice
  (Workspace tab), where **Restore** puts it back. A change the server has not taken
  yet stays in the browser, encrypted, until it has; signing out warns before it
  would be lost. A host's port forwards are kept as the apps set them (see the
  host editor below).
- **Getting hosts in** (from 0.4.2): **Import SSH config…** in a workspace's or a
  folder's menu reads an SSH config file (`~/.ssh/config`), and **Import…** an
  OpnTerm export from the apps or a browser, or a file from PuTTY, Termix or Remote
  Desktop Manager ([what comes over](FEATURES.md#hosts-from-other-apps)), in the tab; both show what they would
  add first. `Include` lines are listed but not followed, and a browser can't read
  key files, so imported hosts ask for their password until a key is added under
  Credentials. From a workspace's menu an import can go into a new workspace. **Export workspace…** writes the apps' export file, with or
  without secrets, and **Duplicate…** in a host's menu opens a copy in the editor.
- **Backups** (from 0.4.2): **Back up OpnTerm…** in Settings > General writes an
  `.opnbackup` of every workspace of the account, encrypted in the tab with a
  password of your choosing, which the apps can restore too. **Restore from
  backup…** reads one made by the apps or a browser and makes new workspaces from
  it, all ticked (untick any you don't want); a name already taken gets
  " (restored)" added, so nothing is overwritten. Highlighting profiles, skins and
  settings in a backup are skipped.
- **The host editor** has the apps' tabs. **Advanced** sets the SSH algorithms,
  including **Choose each one** for the apps' legacy sets. **Terminal** edits
  scrollback, font size, session logging and filling the sudo password, which the
  apps use; the page's own terminal keeps 5000 lines and the skin's font size, and
  does not log or fill sudo passwords. **Forwarding** shows the host's
  [tunnels on the server](#server-sessions), with **New tunnel** and Remove, since
  a page can't listen on a port.
- **When a host can't be opened**, the error says why and offers the fix: **Choose
  a credential** for a deleted credential or the SSH agent, **Choose a jump host**
  for a proxy command, and **Replace saved key…** for a changed host key.
- **Sessions end when the tab closes** (or on sign-out). Hosts set to start in tmux
  pick up where they left off on the next connection.
- **Files** (SSH hosts): a host's **Files** button opens a tab on a connection of its
  own, so it works without a terminal open. Browse with the folder tree, create,
  rename and delete files and folders, upload with **Upload** or by dropping files on
  the listing, and download. Downloads in Chrome and Edge are written straight to the
  file you pick, whatever their size; other browsers keep the file in memory first,
  so they stop at 256 MiB. The browser uploads files, not whole folders.
- **Panes and snippets:** **Split right** and **Split down** in a tab's menu (or
  Ctrl+Shift+D and E) open the same host (or its files) beside it or below it, and a
  tab can be dragged to another pane. The **Snippets** panel sends a snippet to
  **This tab**, to the panes of the **Shared** keyboard group, or to
  **All**, and asks first before reaching more than one.
- **Highlighting and skins:** terminals are highlighted with the apps' built-in device
  profiles (Cisco IOS, Junos, Linux), picked by the **Device type** setting of a host,
  folder or workspace, or detected from the first lines of output. The apps' built-in
  skins are in **Settings > Appearance** ("Match system" follows the browser), with
  their fonts, tab shapes, buttons, frames and wording as in the app (Copper
  Circuit's connector tabs, Cursed's "Summon host"; **Plain wording** in Settings > General turns the
  wording off). The choice stays in that browser and does not sync. Profiles and
  skins you made yourself in the apps are not in the browser yet.
- **Phones and tablets:** on a narrow screen (up to 700 px wide) the sidebar is a
  drawer that the title bar's sidebar button opens and that closes when a host
  opens, with the menu's pages as tiles at its top; one terminal shows at a time, with every open tab in the strip above it
  (the current one scrolled into view); the snippets open as a sheet; and a row of
  extra keys (Esc, Ctrl, Alt, Tab, the
  arrows, Home, End, Page Up and Down, and `| ~ / - :`) sits under the terminal. Tap
  Ctrl or Alt once for the next key, twice to keep it on, and a third time to turn it
  off.
- **Install it as an app:** browsers that install web apps (Chrome, Edge, Safari's
  "Add to Home Screen") offer to install OpnTerm, which then opens in a window of its
  own. It is the same page: it still needs the server, and nothing is kept offline.
- **Passkeys:** after signing in, **Passkey** in Settings > General sets up a passkey that
  unlocks this browser without typing the master password, and signs in again after
  the tab was closed (a two-step code is still asked for when the account has one).
  The passkey keeps the vault's keys sealed in that browser only, so set it up in each
  browser you use. It needs a passkey that supports the PRF extension (recent
  Chrome, Edge and Safari with a platform passkey or a recent security key; Firefox's
  support depends on the version) and the page at an `https://` address (or
  `localhost`). Changing the master password elsewhere turns it off; signing out
  removes it.
  - **Passkeys that work:** the browser's or device's own passkeys (Google Password
    Manager, iCloud Keychain, Windows Hello) and recent security keys.
  - **Passkey managers without PRF**, such as Bitwarden today, can't unlock OpnTerm.
    They still save the passkey when you try, so delete the "OpnTerm" passkey from the
    manager afterwards. When the manager offers to save the passkey, choose the browser
    or device instead, or turn its passkey prompts off for now.
- **Sign-in passkeys** (from 0.4.4): **Settings > Account > Sign-in passkeys > Add…**
  adds a passkey from any passkey manager (Bitwarden, a phone, a security key; no PRF
  needed) after the master password. Then **Sign in with a passkey** on the sign-in
  screen signs in with no email, password or two-step code: the passkey manager asks
  for your fingerprint, face or PIN. The vault is still locked: the master password
  (or an unlock passkey) opens it. Each passkey is listed with when it was added and
  last used, and **Remove** takes it off the server (delete it in the passkey manager
  too). Admins see how many each user has in **Users and invites**. They need the
  server's address to be `https://` (or `localhost`), and work in the browser only.
- **Dashboard and Metrics:** the **Dashboard** tab shows every host of the
  workspace the server monitors (see Monitoring above): its status, CPU, memory and
  disk, uptime and Docker, with what needs attention and since when. A host's
  **Metrics** (from the Dashboard or the host's menu, in a tab of its own) shows what
  needs attention first, then cards for CPU (with the load and the number of cores),
  memory, the fullest disk, uptime and Docker, then graphs of CPU, memory and all
  disks for 1 hour to 30 days (point at one for the figure and the time), then each
  disk with a bar, fullest first, and the containers, problems first, with a filter
  box when there are many. All from the server's samples. A browser can't check hosts
  itself, so hosts the server does not monitor are only counted; both refresh every
  minute while shown.
- **Your account:** **Settings > Account** changes the master password (in the
  browser: the server never sees the old or the new one, and your other devices and
  browsers are signed out) and turns two-factor sign-in off. A forgotten master
  password is reset from the sign-in page (see [Good to know](#good-to-know)).
- **Not in a browser:** port forwards on your own computer (use a tunnel on the
  server), folder uploads and downloads, the SSH agent, proxy commands, key files,
  and serial, RDP and VNC hosts.

### Checking the page your server serves

Each release lists the web client's files and their SHA-256 hashes in its signed
`SHA256SUMS` (`opnterm-web-X.Y.Z.tar.gz` and `opnterm-web-X.Y.Z.files.sha256`), and
the release's server image serves exactly those files. The web page links here
(**Check this page** on the sign-in screen and in the status bar), and **Settings →
Server and updates** shows the command for that server. To check what a server is
actually sending browsers:

```sh
deploy/check-web.sh https://opnterm.example.net
```

It asks the server for its version, downloads that release's signed list, checks the
signature against `packaging/release-signing.pub` (with `minisign` or `rsign`), then
fetches every file under `/app/` and compares it. It prints `PASS` or names each file
that differs. `--version X.Y.Z` checks against another release. A check from your
machine shows what the server sends you at that moment; it can't prove what it sent
someone else.

The bundle is built reproducibly: to build it yourself and compare,
`docker build --target web-files -o out -f deploy/Dockerfile .` (with BuildKit) at the
release's tag gives the same files.

### Relay settings

Any signed-in user can ask the server to connect somewhere, so by default it refuses
addresses only the server itself can reach: loopback, link-local (which holds the
cloud metadata service at 169.254.169.254), multicast and reserved ranges, the
server's own addresses (except over SSH, below) and, in Docker, the container's
networks (and with them the Docker host's gateway address). An IPv6 address that carries an IPv4 one (NAT64,
6to4) is checked as that IPv4 address too. Everything else, your LAN included, is
allowed: users can reach any machine the server can.

The machine the server runs on can be a host like any other: its own address is
reached on port 22, so you can add it, open a terminal on it and see its metrics. It
still asks for a login. Its other ports stay refused, because a service that listens
only for the machine itself may trust whoever reaches it. If its SSH is on another
port, list its address in `OPNTERM_RELAY_ALLOW`.

**On a cloud server or a shared
network, set `OPNTERM_RELAY_ALLOW`** to the networks your hosts are on, so nobody can
reach the provider's or your other internal services through it. Change these with
lines in `/opt/opnterm/.env`, then `docker compose up -d` in `/opt/opnterm`:

| Setting | Default | What it does |
|---|---|---|
| `OPNTERM_RELAY_ALLOW` | empty | Networks to allow, such as `192.168.1.0/24, 10.0.5.0/24`. When set, only these, and the built-in rules no longer apply (the server's own machine is then reached only if its address is listed). |
| `OPNTERM_RELAY_DENY` | empty | Networks never to connect to; wins over the allow list. |
| `OPNTERM_RELAY_PORTS` | any | Ports to allow, such as `22, 23, 2200-2299`. |
| `OPNTERM_RELAY_TELNET` | `true` | `false` turns Telnet off in the browser. |
| `OPNTERM_RELAY_MAX_PER_USER` | `10` | Open connections per account. |
| `OPNTERM_RELAY_MAX_TOTAL` | `200` | Open connections on the whole server. |
| `OPNTERM_RELAY_IDLE_MINUTES` | `30` | Closes a connection with no traffic either way for this long. |
| `OPNTERM_RELAY_RATE_KBPS` | `0` (off) | Bandwidth per account, in KB/s, both ways together. |

A host name is looked up by the server and every address it resolves to is checked.
Each connection, and each refused attempt, goes into a log of metadata only (account,
address, port, start and end, bytes), kept for 90 days and included in backups; an
admin can read it through the server's API (`/v1/admin/relay-log`). A connection
ends when its account is signed out, disabled or deleted.

### Server sessions

Every account has everything the server offers: sessions, tunnels, Dashboard checks,
scheduled snippets and network discovery. There is nothing to turn on or allow. Each
account sees only its own hosts, sessions, scans and switches; people share a workspace
when they choose to. An admin sets how much may run at once and disables an account.

An account's hosts run on the server once its workspaces are handed over. The first app
to unlock after the update asks: "Hand your server workspaces to this server?" with the
server's key. Until then the apps, the web page and the admin's user list say "Unlock
once in the app to switch over.", and sync works as before.

From then on the hosts of a server workspace **go through the server**, so a session keeps running when the app or tab closes
and can be picked up from another device. The apps never depend on the server to
connect: when it can't be reached, they connect directly.
Read [The server and its workspaces](SECURITY-MODEL.md#the-server-and-its-workspaces)
first. This needs an outside security review before it is used on servers other than the
project's own.

- **The key is required.** The server does not start without `OPNTERM_SESSIONS_KEY`
  in `.env` (32 random bytes, base64). The installer adds one, also when it is run
  again on an older install. To make one by hand:

  ```sh
  echo "OPNTERM_SESSIONS_KEY=$(openssl rand -base64 32)" | sudo tee -a /opt/opnterm/.env >/dev/null
  ```

  Instead of the line, `OPNTERM_SESSIONS_KEY_FILE` can name a file holding it (a Docker
  secret). It must differ from `OPNTERM_SECRET_KEY`, and it is never in the database
  or in backups. **Keep a copy of `.env` apart from your backups** (see
  [Back up](#upgrade-back-up-and-restore)). Apps remember the matching public key the
  first time and hand nothing over if it changes, like an SSH host key.
- **Changing it.** Put the old key in `OPNTERM_SESSIONS_KEY_PREVIOUS` next to the new
  `OPNTERM_SESSIONS_KEY` and restart. At start the server seals everything it keeps
  under the old key again to the new one: the workspaces' keys, scheduled snippets, their
  run output and what **Unlock with the account** needs ("sealed N kept item(s)
  again"). Then remove the line. Devices see the new key and hand it nothing until each
  user confirms it (they pinned the old one).

- **Running sessions.** The server connects to the host itself (SSH, also through
  jump hosts, or Telnet) and keeps each terminal's screen and scrollback in memory.
  Closing a tab or the app ends the session, keeps it running or asks, as set in
  Settings > Terminal > **When I close a server tab** (a session that runs tmux keeps
  running). The **Server** page (the
  web page's **Server** menu item, which counts the running sessions;
  the **Server** tab in the apps, from the tab bar or View > Server) lists a
  session kept running under **Running sessions** with **Attach** and **End** (the
  phone: **Sessions** > **On the server**), and a host with a
  session running shows a dot in the web page's sidebar and **Attach to the
  session on the server** in its menu. Several devices can be attached to one
  session at once; the last one to resize sets its size. The Files tab of such
  a host runs SFTP through the server too. Sessions end with the program
  in them, with **End**, when the server stops, and when the account loses the
  permission. Nothing of a session is written to disk.
- **What the server checks.** The relay's rules apply to the first connection
  (`OPNTERM_RELAY_ALLOW`, `OPNTERM_RELAY_DENY`, `OPNTERM_RELAY_PORTS`, Telnet).
  The server only connects to hosts whose key the workspace already trusts: a new
  key is checked by you on your device first, and a changed one is refused.
- **Limits**, in `.env`:

  | Variable | Default | |
  |---|---|---|
  | `OPNTERM_SESSIONS_MAX_PER_USER` | `20` | sessions an account can have running (1–1000) |
  | `OPNTERM_SESSIONS_MAX_TOTAL` | `200` | sessions on the whole server (1–10000) |
  | `OPNTERM_SESSIONS_IDLE_HOURS` | `8` | a terminal nobody attaches to or types in for this long ends |
  | `OPNTERM_SESSIONS_IDLE_TMUX_HOURS` | `24` | the same for a terminal that runs tmux (Start in tmux) |
  | `OPNTERM_SESSIONS_SCROLLBACK` | `2000` | lines of scrollback kept per terminal |

  An admin can change the first four on the web page, **Settings** > **Activity & limits**, without a restart; what is saved there wins over `.env` from
  then on. Each person sees their own count ("4 of 20 running"). At the limit, a
  tab lists that person's sessions to end one (it doesn't connect from the device
  instead).

  At most 8 devices attach to one session. A Files session ends a minute after
  its tab closes.
- **Known gap.** Attaching to a terminal that shows a full-screen program (vim,
  top, less) draws that program's screen; when it exits, the shell's earlier
  output above it is not drawn again on that device.
- **Tunnels on the server.** An SSH host can have up to 16 tunnels (like
  `ssh -L`: **Tunnels** on the **Server** page; on the phone, the host's page), which the server runs on one
  connection, with no device on and again after a restart; a failed one is tried
  again after 30 seconds, then less often (at most every 5 minutes). Each listens
  on a port the server picks from `OPNTERM_TUNNELS_PORTS`, on the container's
  network only: other containers on its Docker network and the Docker host can
  reach it, nothing outside. No SOCKS and no remote forwards.
  An admin can **Publish** one (**Settings > Workspaces**, Tunnels on the server):
  it moves to a free port of the published range. That range is mapped to the
  server's machine by Docker, so it is the one part set in the terminal, on the
  server: `opnterm-server publish 21100-21109` (see
  [The opnterm-server command](#the-opnterm-server-command)) records it as
  `OPNTERM_TUNNELS_PUBLISHED_PORTS`, maps it in `compose.yml` and restarts the
  server; `opnterm-server unpublish all` takes it away. The installer no longer
  asks for it, and keeps it on a re-run. Nothing
  listens on those ports until an admin publishes a tunnel. A published tunnel is
  reachable by anyone who can reach that port, with no sign-in of its own: put it
  behind a firewall or VPN unless the service behind it has its own.
- **Monitoring.** For hosts with **Collect metrics** on, the server runs the
  Dashboard's check every minute (SSH: status and metrics; Telnet: up or down),
  keeps the samples 30 days (every one for a day, then one per 15 minutes) and
  serves them to the apps, which show the server's sample when they haven't
  checked the host themselves in the last 3 minutes. A host's Metrics page fills
  the holes in its own history (time the app was closed) with the server's
  samples, for CPU, memory and disk. What needs attention is
  shown in the apps as before. The Dashboard says why for each host the server does
  not check: the account did not switch over,
  refused by the relay's rules, a login the server can't use by itself (asked for when
  connecting, an SSH agent, a proxy command), or waiting for the first check.
- **Scheduled snippets.** Up to 20 per account, each on an SSH host, every so
  many minutes (at least 5, at most a week) or daily at a time. Each run is one
  command without a terminal, stopped after 5 minutes. A schedule points at a snippet of
  the workspace, so editing the snippet changes what runs. A deleted host or snippet
  turns the schedule off and says so. Each
  run's output (the last 64 KiB, the last 20 runs, 7 days) is encrypted in the
  database with a key derived from the sessions key. **Run now** and **Runs** are
  on each row.
- **More settings**, in `.env`:

  | Variable | Default | |
  |---|---|---|
  | `OPNTERM_TUNNELS_PORTS` | `20000-20999` | ports tunnels listen on (container network only) |
  | `OPNTERM_TUNNELS_PUBLISHED_PORTS` | none | ports for published tunnels (set it with `opnterm-server publish`, which maps them too). Must not overlap the above |
  | `OPNTERM_TUNNELS_LOOPBACK_ONLY` | `false` | listen on 127.0.0.1 only (a server not in Docker) |
  | `OPNTERM_SESSIONS_KEY_PREVIOUS` | none | the old sessions key, for one restart after changing it |
- **The log.** Each session started, failed, refused and ended, and each scheduled
  run, goes into a log of metadata only (account, host id, address,
  port, time; never a credential or what a session shows), kept for 90 days or
  10,000 entries and included in backups. An admin reads it through the API
  (`/v1/admin/server-sessions-log`).

#### If the sessions key is lost

Nothing is lost for good: your apps still have everything, and the items on the server
are untouched. But the server can no longer open the workspaces, so sessions, tunnels,
checks and schedules stop, and the apps say "Unlock once in the app to switch over."

1. Put your saved `OPNTERM_SESSIONS_KEY` line back in `.env` and run
   `docker compose up -d`. Everything goes on.
2. Without a copy, make a new key (the command above) and start the server. Each
   person's app then says the server's key changed, with both fingerprints. Once they
   trust the new one, the next unlock hands the workspaces over again.

What only the server had is gone with the old key: the output of past scheduled runs,
and **Unlock with the account**, which each person turns on again.

## Network discovery

The web page's Discovery tab scans from the server, with the same scanner, device
types and inventory as the apps' Discovery. Every account can use it, and sees only
what its own scans found and the switches it added; an admin too.

**The Discovery tab** opens with **Scan network…** in a workspace's or a folder's
menu (hosts added from it go there), for people allowed to scan:

- **The scan bar:** one box for the network, then **Scan**, **Options…** and a status
  line. Nothing else needs filling in: press **Scan**. The box lists the server's own
  networks and the ones it remembers, and takes anything typed (a network, a range or
  an address), including a network the server is not on. A mistyped address gets a
  plain message under the box.
- **The address map:** one square for each address, filling in as the scan runs:
  green answered, amber was found but ignores ping, grey nothing there. A larger scan
  shows one labelled block for each 256 addresses. A click on a square selects that
  device. Beside it, a chip for each type found; a click lists only that type. (On
  the Map of the switches, this grid is called **Addresses**.)
- **The devices,** grouped by network: type, name, system (the Windows version,
  say), maker, address, group (the Windows domain) and what it offers, in plain
  words such as Web page, File sharing, Remote Desktop and Printing. A device shows
  "Identifying…" until the scan knows more. **Running for** appears only when a
  device reports it. MAC, response time, first seen and last seen are there under
  Columns. Status (new, changed, gone) sits beside the name. Sorting, a filter and
  grouping stay. A device that is already one of your hosts shows its name; that match
  is made in the tab, since the server can't read the vault.
- **The details:** what the device is and why the scan thinks so, everything known,
  the history, notes and the type (changed for everyone who sees the network),
  where the device is plugged in when a switch says so, and your hosts at that
  address. Open ports show with their numbers, and **Check all ports** checks that
  one device on every port, with progress and **Stop**. A Windows device or file
  server that still accepts the old file sharing (SMBv1) gets a small **Old file
  sharing** label and a short explanation. It is the only security check, and it
  says "is on", never "is vulnerable".
- **Actions:** **Add as host** (into your vault, in the tab), **Connect** (SSH or
  Telnet through the relay, adding the host first if there is none), **Open in
  browser** for web ports, **Copy IP** and **Copy MAC**, **Wake** (a Wake-on-LAN
  packet sent by the server, to an address the relay may reach), and **Export CSV**
  or **Export JSON** of the network, made in the tab.
- **Scheduled scans** are made, paused and removed in the tab.
- On Docker's network the tab says what scans can't find there (see below).

**How a scan works.** It has two steps. First, **find**: every address is pinged and
tried on a few common ports (22, 23, 80, 135, 443, 445, 3389, 8080, 9100), and the
server's own neighbour table is read. Second, **identify**, as each device is found:
only the devices that answered are tried on the rest of one list of about 40 useful
ports (remote access, file sharing, web, printing, cameras, media, databases and
management pages), and asked for names, web page titles and Windows details. The
list and its plain words are the same on the desktop app and the web page. In
**Options**, "My own ports" uses only the ports typed, in both steps; typing every
port keeps the limit of 16 addresses. Anyone who had Custom ports keeps them.

**Windows details.** A Windows computer answers the first step of a file-sharing
sign-in before any login. The server asks, reads the answer (the computer's name,
domain, build number and clock) and hangs up. No account is tried and no password is
sent. A second short question finds out whether the old file sharing (SMBv1) is
accepted. These questions go only to addresses the relay's rules allow, like the rest
of the scan. Remote Desktop open on its own no longer makes a device a Windows PC.

**Networks the server is not on.** Ping, ports, web pages and Windows details work
if the firewalls in between allow them. The server reports `attached`, whether it
is on the scanned network. When it is not, the tab says how many devices have no MAC
address, and offers **Ask the router (SNMP)**. The tab asks for the community and
keeps it until OpnTerm locks or the tab closes; it is never saved. The button calls:

`POST /v1/discovery/scans/{id}/snmp` with `{ "snmp_community": "…" }`

- Only the scan's owner may call it; anyone else gets 404, an admin included.
- It gets 400 while the scan is still running, and when the community is empty or
  over 64 characters.
- It asks the server's own gateways, but only those the relay's address rules
  allow, and looks up the missing details. It does not scan again.
- The community is used and dropped: never logged, never stored. The ask has its
  own entry in the admin's scan log.

**The map of the switches.** Where the network has managed switches, the tab's
**Devices | Map** choice shows them: switches, routers, access points and phones as
boxes, the links between them labelled with their ports, and each device under the
port it is plugged into. Drawn in the page, in the skin's colours.

- **You add your switches** (**Add switch…** on the map): a name, the IP
  address and SNMP port, and SNMPv2c with a community or SNMPv3 with a user, SHA-1
  or SHA-256 authentication and AES-128 privacy (MD5 and DES are not offered). The
  address must be one the relay may reach.
- **The server polls each switch** when it is saved, on **Poll now**, and every 15
  minutes. It reads the LLDP and CDP neighbours and
  the forwarding table (Q-BRIDGE-MIB, else BRIDGE-MIB), and puts each address on a
  port that is not a link to another switch or router.
- **Members see** the devices of the inventory they see, and only a count of the
  others; admins see every address on every port.
- **The SNMP secrets** (community, passwords) are kept encrypted with a key made
  from `OPNTERM_SECRET_KEY`, opened only in memory to poll, never sent back to a
  browser (the form says "Saved; type a new one to change it") and never logged.
  Backups hold them only encrypted. See the
  [security model](SECURITY-MODEL.md#network-discovery).

- **What it may scan** is what the relay may reach: the
  [relay settings](#relay-settings) (`OPNTERM_RELAY_ALLOW`, `OPNTERM_RELAY_DENY`,
  `OPNTERM_RELAY_PORTS`) apply to every address and port of a scan, and what they
  refuse is left out (the scan says how many). A disabled account can't scan.
- **One scan at a time** per account, and three at once on the server. A scan
  covers at most `OPNTERM_DISCOVERY_MAX_ADDRESSES` addresses (1024, a /22).
- **What is kept.** A finished scan is remembered per network, as in the apps: new,
  changed and gone devices, the names, types and notes people give them, and when
  each was first and last seen. A network is the server's own subnet that holds the
  address, else the subnet typed in the scan, else the address's /24. The inventory
  is in the database, so backups include it. Running scans are in memory only.
- **On Docker's network** (the default) the server reaches your LAN through
  Docker's NAT: scans find addresses, open ports, ping, and the names DNS, NetBIOS,
  SNMP and UPnP give, but no MAC addresses or manufacturers, and Bonjour does not
  cross the NAT. The server sees only its container's networks, so it cannot tell
  when a network is its own; the tab says so in a note. **With host networking** (`install.sh --discovery-network host`)
  the server is on the machine's own networks: it finds MAC addresses and
  manufacturers too, and listens for Bonjour announcements between scans, which
  mark remembered devices as heard. The server then listens on `OPNTERM_PORT` of
  the machine itself (on 127.0.0.1 behind the bundled Caddy, which runs with host
  networking too), tunnels on the server listen on 127.0.0.1 only, and tunnels
  can't be published. The relay then refuses only the machine's own addresses
  (except its SSH, port 22), not the networks they are on.
- **Passive capture** (`install.sh --capture yes`, host networking only): a small
  helper, `opnterm-capture`, hears ARP and DHCP requests (not in promiscuous
  mode), so devices are noticed between scans, with the hostname and vendor a DHCP
  request gives. It is the only part that opens a raw socket. The image gives it,
  and only it, the `NET_RAW` file capability; the installer adds `NET_RAW` to the
  container and lifts `no-new-privileges` for the server's container (Caddy keeps
  it). The server itself runs without any capability. Without them the helper
  can't open its socket, the server logs why, and capture shows as off.
- **Scheduled scans**: up to 20 per account, every 15 minutes to once a day.
- **The log.** Each scan (who, which range, when, how many devices found, how it
  ended, and whether a schedule ran it) is logged; never names, banners or what a
  device said. An admin reads it through the API (`/v1/admin/discovery/log`); it
  keeps a year or 10,000 scans.
- **Settings**, in `.env` (`install.sh` sets the first two):

  | Variable | Default | |
  |---|---|---|
  | `OPNTERM_DISCOVERY_NETWORK` | `bridge` | `host` when the container has host networking |
  | `OPNTERM_DISCOVERY_CAPTURE` | `false` | run the passive ARP and DHCP capture (needs `host` and `NET_RAW`) |
  | `OPNTERM_DISCOVERY_MAX_ADDRESSES` | `1024` | the most addresses one scan covers (1 to 1024) |
  | `OPNTERM_DISCOVERY` | `true` | `false` turns discovery off for everyone |
  | `OPNTERM_BIND` | all addresses | the address the server listens on (host networking: `OPNTERM_HTTP_BIND`) |

## Good to know

- **Account lockout:** after 5 wrong sign-ins an account is locked for 1, then 5, 15
  and at most 60 minutes. Anyone who knows an email address can trigger this; it is
  the price of slowing down password guessing.
- **Keep registration closed** and use invite links. Open registration has no limit on
  how many accounts one address can create, and sign-up says when an email already has
  an account.
- **A forgotten master password** is reset with the recovery key shown when the
  account was created: on the server's web page, **Sign in > Forgot master password?**,
  or in the app, **Forgot master password?** when unlocking the server workspace or
  signing in (with a two-factor code if it is on). Every session ends and a new
  recovery key is shown once; the app then signs in again with the new password.
  Accounts made before 0.4.0 can do this once they have signed in or unlocked with
  their master password after the server was updated. Without the recovery key a
  forgotten password can't be reset (the server can't read the vault), unless admin
  account recovery is on.
- **Admin account recovery** (from 0.4.0, **off** by default): with it on, the
  server's admins can restore the access of someone who lost both their master
  password and their recovery key, and so **can read the vault of every account
  that takes part**. Turn it on in the web page, **Settings > Recovery**, with your
  master password. Everyone is told at their next sign-in or unlock (web page or
  app), with the recovery key's fingerprint, before their vault takes part. Someone
  locked out presses **Forgot master password? > Ask an admin**; an admin checks it
  is really them (in person, or on a call you trust), then **Approve** in Settings >
  Recovery gives a one-time code, usable once within 24 hours, which they type where
  the recovery key goes. Two-factor still applies (an admin can reset it in
  Users and invites). Other admins get the key when an admin who holds it opens that
  section.
  Turning it off deletes the key and every account's sealed copy. Each step is
  logged, with account ids only. See [Security model](SECURITY-MODEL.md).
- The server is **AGPL-3.0-or-later** (see
  [apps/opnterm-server/LICENSE](../apps/opnterm-server/LICENSE)): if you run a modified
  version for others, you must offer them its source.
