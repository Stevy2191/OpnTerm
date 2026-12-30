# Security Policy

## Supported versions

OpnTerm is pre-1.0. Only the most recent release on the
[Releases](https://github.com/Stevy2191/OpnTerm/releases) page and the `main` branch
are supported; there is no backport policy at this stage. If you are running an older
release, please update to the latest one (Settings > General > **Check now**) before
reporting an issue that may already be fixed.

## Reporting a vulnerability

Please do not open a public GitHub issue for a security vulnerability.

- Use **GitHub's private security advisory** feature (Security tab -> "Report a
  vulnerability") if it is enabled for this repository.
- Otherwise, email **sstevens117@protonmail.com** with a description of the issue, steps
  to reproduce it, and its potential impact.

This is a small project, so response times are best-effort, not covered by an SLA. You
will get an acknowledgment as soon as it's seen, and a fix or mitigation plan
communicated once the report has been triaged. Please give a reasonable amount of time
to address a report before any public disclosure.

## Scope

In scope:

- The Rust code in this repository (`crates/*`, `apps/opnterm-mac`): the vault and its
  cryptography, SSH and Telnet clients, SFTP, host key checking, the terminal emulator
  and its handling of escape sequences from a remote host, and the parsers for files
  you may receive from someone else (`.opnterm` exports, `.opnskin` skins,
  highlighting profiles).
- The self-hosted server and its web page (`apps/opnterm-server`, `apps/opnterm-web`,
  `crates/opnterm-web-core`) and its installer and updater (`deploy/`): account and
  sync security, two-factor sign-in, account recovery, the relay and server sessions,
  and anything that lets the server's container act on its host.
- The in-app updater and the release tooling (`.github/workflows/*`, `packaging/*`), to
  the extent a flaw there would let someone other than the maintainers ship code to
  users, or would leave a default installation insecure.

Out of scope:

- Vulnerabilities in third-party dependencies (please report those upstream; a
  `Cargo.lock` bump here to pick up a fix is still welcome via a normal PR).
- Attacks that need code already running as your user on your computer. Such code can
  read the app's memory while the vault is unlocked, or log your keystrokes; no
  desktop app can defend against that.
- Weaknesses of protocols or algorithms you turned on yourself: Telnet, and the legacy
  SSH algorithms (SHA-1 key exchange, `ssh-rsa`, `ssh-dss`, CBC ciphers) that are off
  by default and enabled per host or folder.

## Security model

- **Secrets live only in the encrypted vault.** Passwords, private keys and passphrases
  are sealed with **XChaCha20-Poly1305** under a random account key. The account key
  is wrapped twice: under a key derived from your master password with **Argon2id**
  (64 MiB, 3 passes), and under a random **recovery key** shown once at setup
  (`crates/opnterm-vault`). Each record is bound to its id and version as associated
  data, so ciphertexts cannot be swapped between records. There is no way back in
  without the master password or the recovery key, by design. The one exception is a
  server workspace on a server whose admins turned on admin account recovery: they
  can then restore your access, and read your vault, after you were told
  (`docs/SECURITY-MODEL.md`).
- **Keys and secrets are wiped from memory** when dropped (`zeroize`), and their
  `Debug` output is redacted (`Secret(***)`, `Key32(<redacted>)`) as a backstop
  against accidental logging.
- **Locking forgets the keys.** Locking drops the account key and every decrypted
  record. It happens on request, after 15 minutes without keyboard or mouse input
  (changeable in Settings), and when the computer is about to sleep or its screen
  locks (on by default; Settings > Security). A sleep is also noticed on wake from
  the gap between the wall clock and the monotonic clock, so the vault locks even if
  the system's sleep notification never arrived. Open sessions and local terminals
  keep running; they hold no vault data.
- **SSH host keys are trust-on-first-use, and changes fail closed.** A changed key for
  a known host stops the connection and shows both fingerprints. A known host that
  suddenly shows a key of a *different type* gets a red "Host key type changed"
  warning, not a first-connection prompt, and OpnTerm asks servers for the key type
  it already trusts first, as OpenSSH does. Trusting a key needs a deliberate click or
  Cmd/Ctrl+Enter after a short delay, so a stray keystroke cannot accept it.
- **Files from other people are untrusted input.** Imports never replace a saved host
  key, never add a key of a new type for a host you already trust, and only trust a
  file's other host keys if you tick the box for it. A key file another app's export
  names is read only from this computer, never from a network share, and only kept if it
  is a private key. Encrypted exports use Argon2id
  and XChaCha20-Poly1305 with a passphrase of at least 12 characters. Skin packages
  are size- and file-count-limited, refuse links, absolute paths and `..`, and may
  only contain TOML, license texts and fonts. Highlighting patterns use a linear-time
  regex engine with a size limit.
- **The remote end is untrusted too.** Programs on a server may write to your
  clipboard (OSC 52) but never read it, and multi-line pastes ask first. Commands
  OpnTerm runs on a server (tmux session handling) are built from fixed templates
  with every user-supplied part shell-quoted.
- **A jump host is checked like any other host.** Going through a jump host
  ("Connect through"), OpnTerm signs in to each host on the way with that host's own
  credential and checks each host key against the saved keys, asking about a new one
  and refusing a changed one, before it asks the jump host to connect onward. The
  final host's key is checked the same way, end to end: the jump host only carries
  the encrypted SSH connection and cannot read it. A Telnet host behind a jump host
  is reached through an SSH channel to the jump host, but Telnet itself is not
  encrypted between the jump host and the device.
- **A proxy command never runs unseen.** A host or folder can reach its hosts through
  a command run on this computer (like OpenSSH's `ProxyCommand`). Hosts can come from
  export files and other devices, so a command runs only after you approve it on this
  computer: OpnTerm shows the command and asks (Cancel is the default, and Run is
  only active after a moment, like the host key question), and asks again whenever the
  command changes. Approvals are kept in `approvals.json` in the data directory as
  SHA-256 hashes (not the command text), are never exported or synced, and importing
  a host or an SSH config never approves its command. A tunnel that
  reconnects runs an approved command and stops at one that is not. The values put
  into `%h` and `%r` (a host's address and user name) may only hold letters, digits
  and `.` `-` `_` `:` (and `@` `+` in a user name), and may not start with `-`, so a
  host's address cannot add shell commands or options of its own. The host key is
  checked as always: the command only carries the encrypted SSH connection.
- **Port forwards stay on this computer and only run when you start them.** A
  forward listens on 127.0.0.1 (and ::1) unless you allow other computers for that
  local forward, which shows a warning, like OpenSSH's `GatewayPorts`; SOCKS forwards
  can never listen for other computers, since anyone reaching an unauthenticated SOCKS
  port could use the server's network. Forwards run only while their host's terminal
  tab is open, or as a tunnel you started (from the host's menu, or the host's own
  "Start as a tunnel when OpnTerm opens" setting): importing a host or a workspace
  never starts one and always turns that setting off, and closing the tab (after a
  confirmation), stopping the tunnel or losing the connection stops them and closes
  their connections. They are channels on an SSH connection that passed the host key
  check, and running forwards and tunnels are always shown in the status bar. A
  tunnel that reconnects asks nothing: it never accepts an unknown or changed host
  key and never shows a password prompt; it stops instead. It keeps no password or
  key between attempts, so after the vault locks it waits for an unlock to sign in
  again (an SSH agent sign-in, which holds no secret, can reconnect while locked).
  A remote forward (`ssh -R`) asks the server to listen on the server's loopback only,
  unless you allow other computers for it (which shows a warning, and only works if
  the server allows it with `GatewayPorts`). The server may only open channels for the
  ports this connection asked for: any other forwarded connection it tries to open is
  refused. Connections that arrive are passed on to the destination you set, from this
  computer, and stop with the forward.
- **Forwards that open your network are approved on this computer first.** A remote
  forward (the server's side reaches what this computer reaches) and a local forward
  that allows other computers both open a way into the networks this computer is on.
  Hosts can come from export files, SSH configs and other devices, so the first time
  such a forward of a host starts here, OpnTerm lists it and asks (Cancel is the
  default, and Start is only active after a moment). The answer is kept for that host
  and that exact forward on this computer only, in `approvals.json` as SHA-256 hashes,
  so a changed forward asks again. A refused forward does not start ("not approved on
  this computer") while the host's other forwards and its terminal work as usual. A
  tunnel that reconnects starts only approved ones and never asks.
- **Local files are private.** The data directory is mode `0700`, so nothing in it is
  readable by other users; the database (with its `-wal` and `-shm` files),
  highlighting profiles and session logs are also `0600` themselves.
- **Almost no `unsafe` code.** Every OpnTerm crate forbids it
  (`#![forbid(unsafe_code)]`) except `opnterm-sysevents` on macOS, where registering
  for the sleep and screen-lock notifications needs two calls into AppKit that the
  bindings mark `unsafe`. They live in one file (`crates/opnterm-sysevents/src/macos.rs`)
  with the reasons they are sound written next to them.
- **The only network request OpnTerm makes on its own** is a daily check of GitHub's
  public releases API for a newer version, which you can turn off in Settings. It
  sends no credentials and no data about your hosts.
- **Updates are signed.** "Update now" installs a release only when its `SHA256SUMS`
  carries a valid [minisign](https://jedisct1.github.io/minisign/) signature from the
  release key built into the app (`packaging/release-signing.pub`), with a trusted
  comment naming that exact release, and the download matches it. Someone who can
  publish a GitHub release but does not hold the signing key cannot ship an update.
  The README explains how to check a download by hand.
- **The release pipeline is hardened.** GitHub Actions are pinned to commit SHAs
  (kept current by Dependabot), workflows run with read-only permissions except the
  job that publishes, release builds use no shared build cache, and CI fails on any
  known vulnerability in the dependency tree (`cargo deny check advisories`).

## Known limitations

These are documented tradeoffs, not something you need to report:

- **The macOS app is ad-hoc signed and not notarized** until an Apple Developer ID is
  available. macOS therefore cannot vouch for who built it; the signed `SHA256SUMS`
  (see above) is what ties a download to this project.
- **Typing in a terminal tab counts as activity** for the inactivity timer, so the
  vault stays unlocked while you work in a terminal. Locking the screen still locks
  it (unless you turned that off).
- **Screen-lock detection on Linux depends on the desktop.** OpnTerm listens to
  logind; GNOME, KDE and `loginctl lock-session` report locks there, but some
  standalone screen lockers do not. Sleep is always noticed.
- **Some metadata is not encrypted.** Workspace names, the kind of each record (host,
  folder, credential...), how many there are and when they changed are stored in
  plain text in the database; everything inside a record is encrypted.
- **Argon2's working memory is not wiped** after key derivation (a limitation of the
  `argon2` crate); the derived key itself is.
- **Session logs record everything the terminal shows**, including anything a server
  echoes back. They are off by default and private to your user (`0600`) when on.
- **The first connection to a host is a trust decision.** OpnTerm shows the
  fingerprint, but cannot know whether it is right; check it with the host's owner.
- **There is no in-app updater on Linux**; packages are updated with the system
  package manager (or the AUR), whose own signatures apply.
