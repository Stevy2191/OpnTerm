# Release notes: the server is the hub (0.7.0)

Text for the top of the GitHub Release. The list of changes under it is made by the
release workflow.

---

## Read this before you update

**Update the server and every app together.** Old apps stop syncing with a new server,
and new apps with an old one. An old app says to update the app or the server, a new one
says "Update OpnTerm to keep syncing." Both mean the same: update. Nothing on your
devices is lost meanwhile.

**1. The server.** It no longer starts without a sessions key. On the server, run

```sh
opnterm-server upgrade
```

It makes the key if there is none. If you update another way (the web page's button,
`docker compose pull`), check first that `.env` has an `OPNTERM_SESSIONS_KEY` line. To
make one (use your own install folder):

```sh
echo "OPNTERM_SESSIONS_KEY=$(openssl rand -base64 32)" | sudo tee -a /opt/opnterm/.env >/dev/null
```

Keep a copy of `.env` apart from your backups. Backups do not hold this key.

**2. Every app:** desktop, phone, and the browser page (reload it).

**3. Unlock once in each account** and answer the question "Hand your server workspaces
to this server?". Compare the key it shows with your admin if you are not sure. Until
then sync works, but the server runs nothing for that account and the apps say "Unlock
once in the app to switch over."

## What changes

- **The server can read its workspaces.** This is new: it was only the hosts you chose
  before. Someone who takes over the running server, or gets its database and its
  sessions key together, can read every host, password and key in them. The database or
  a backup alone holds them only encrypted. **Local workspaces never reach the server**:
  keep hosts there that it must not have.
- **Nothing to set up per host any more.** Sessions, tunnels, Dashboard checks and
  scheduled snippets use the workspace's own hosts, also with all your devices off. The
  "Server sessions" setting of a host and "Kept" hosts are gone.
- **Hosts in a server workspace run on the server** unless their **Connect from** says
  otherwise. Set it to **This device** to connect directly. With the server down, the
  apps connect directly by themselves.
- **One admin switch**, Server sessions, instead of two levels. A server that had either
  level on has it on after the update. Existing tunnels and history go on after you
  unlock.
- **Check your scheduled snippets after you unlock.** A schedule now runs a snippet of
  the workspace. One whose name and commands match a snippet exactly goes on by itself.
  Any other is turned off, and you get a notice. Edit it to see the commands it ran, make
  a snippet with them and choose it. A run missed during the update is not made up: the
  schedule waits for its next time.
- **Editing a snippet changes its schedule too:** a schedule now runs the snippet as it
  is in the workspace.

## Also in this release

- Android: the Dashboard label on the bottom bar is no longer cut off.
- Routers and switches have the usual network symbols.
