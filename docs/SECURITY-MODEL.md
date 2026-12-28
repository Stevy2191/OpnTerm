# Security model

How OpnTerm protects your secrets. To report a vulnerability, see
[SECURITY.md](../SECURITY.md). Back to the [README](../README.md).

- Secrets (passwords, private keys, passphrases) are stored only inside an encrypted
  vault. They are never written to disk as plain text, and never to logs.
- The vault key comes from your master password using **Argon2id**
  (64 MiB memory, 3 passes), and items are sealed with **XChaCha20-Poly1305**.
  Each vault also has a **personal recovery key**, shown once at setup.
- There is no way to reset a forgotten master password without the recovery key. That
  is deliberate. (A server account is the one exception, and only if its server's
  admins turned on admin account recovery and told you: see below.)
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
  [Verify a download](INSTALLING.md#verify-a-download)).
- A Local workspace stays on your computer. Apart from the server workspaces you add
  and the Dashboard's checks of your own hosts, the only network request OpnTerm makes
  by itself is a daily check for a newer GitHub release, which you can turn off in
  Settings.
- Command history (#105) is kept per device, encrypted with the vault (in the browser,
  with the account key), and never synced or sent anywhere. A typed line is kept only
  once the host echoed it back, so input typed with echo off, such as a password, is
  not kept; lines at a prompt that asks for a secret, and lines starting with a space,
  are skipped too. It can be turned off (which clears it) in Settings > Terminal.
- Dashboard status and metrics are kept on this computer only; they are never sent to
  a server or synced. Background checks never prompt and never trust an unknown or
  changed host key.
- Touch ID unlock is not in 1a; it arrives with the first signed release.

## WireGuard networks

- **Where keys live.** Each device's WireGuard private key, its preshared key and its
  tunnel address are kept in that device's encrypted vault, like a password. They are
  never written to disk as plain text or to logs, and are wiped from memory when no
  longer used. A key in an imported `.conf` is used on that device only.
- **Keys never leave the device.** They are not synced, not in `.opnterm` exports and
  not in `.opnbackup` backups. Exports, backups and sync carry a network's settings
  (the endpoint, the router's public key, what it reaches, addresses, DNS), never a
  key. A restored or second device makes its own key and is added to the router as its
  own peer; one key used on two devices at once would make the router switch between
  them.
- **The server never gets a key.** In a server workspace a network's settings (the
  endpoint, what it reaches, addresses, DNS) sync like every other record, so a server
  that was handed the workspace can read those. It never gets a private or preshared
  key. WireGuard traffic goes straight from the app to your own router; the server is
  not on that path.
- **Only OpnTerm's traffic uses the tunnel.** WireGuard runs inside the app with a UDP
  socket of its own: no system VPN, no network settings changed, no admin rights. The
  rest of the computer or phone, its browser and its DNS are not affected. Host names
  for a network with DNS servers are looked up through the tunnel, never with the
  local network's resolver, and an address outside what the network reaches is
  refused before anything is sent.
- **No new cryptography.** The WireGuard protocol comes from `gotatun`, Mullvad's
  maintained fork of Cloudflare's `boringtun`, audited in February 2026. OpnTerm only
  moves packets between it, the socket and the TCP/IP stack.
- **Only when away, safely.** With "Only when away" an SSH host is tried directly
  first, and that try counts only when the machine that answers has the host key
  already saved for the host, checked before any password or key is offered. A
  different machine at the same address on someone else's network is never signed in
  to, and the connection quietly goes through the network instead. Hosts with no saved
  key and Telnet hosts always go through the network, so the first trust is made on
  the trusted path.
- **Lines in a `.conf` that could run commands** (`PostUp`, `PreDown` and the like) are
  listed as not used and never run.

## PowerShell hosts (WinRM)

- **The certificate is what you trusted.** The first HTTPS connection reads the
  machine's certificate before anything is sent and shows its SHA-256 fingerprint; the
  sign-in then accepts that certificate only. Another one, also between the check and the
  sign-in, is refused with no password sent. Trust is saved and synced like an SSH host
  key, and names and issuers are not checked: a self-signed certificate is as good as
  any other once you compared it. There is no "accept any certificate".
- **NTLM sign-in only, for now.** The password itself is never sent, and Basic sign-in is
  not offered. NTLM is an old protocol: whoever can take part in a sign-in can try to
  guess a weak password from it. Over HTTPS that is only the machine you trusted.
  Kerberos is planned. A refused sign-in is not tried again, so OpnTerm doesn't lock an
  account out.
- **HTTP proves nothing about the machine.** The session is still encrypted with the
  sign-in's keys, and unencrypted messages are refused, but nothing shows which machine
  answered, and someone on the network could attack the sign-in or pass it on. OpnTerm
  asks before a host is set to HTTP and never changes to it by itself.
- **A private proxy on the same machine.** The library that speaks WinRM connects by
  address, so OpnTerm gives each session a SOCKS proxy on `127.0.0.1` to go through its
  own jump hosts, networks and rules. It has a random password, reaches that one host and
  port only, and ends with the session.
- **Your sign-in stays there.** It is not passed on from the Windows machine to others
  (no CredSSP). Passwords, answers to hidden questions and script parameters are never
  logged and never part of an error.
- **From the web page the server does it all.** It makes the connection and reads the
  session, as for any [session on the server](#the-server-and-its-workspaces); a new
  certificate is asked about on the page, and a run nobody watches never trusts one.

## Server workspaces

- **One password, two keys.** On your computer the master password goes through
  Argon2id once, and two separate keys are derived from the result: one unlocks your
  vault, the other proves to the server that you know the password. Only the second
  one is sent, and the server stores only a slow hash of it. It cannot be turned back
  into the vault key or the password.
- **The server can read its workspaces, and only those.** From 0.7.0 each server
  workspace has a key of its own. Your devices keep it sealed with your account key,
  and hand the server a copy sealed to the server's own key, so that it can run
  sessions, tunnels, checks and scheduled snippets for you
  (see [The server and its workspaces](#the-server-and-its-workspaces)).
  - Someone who takes over the running server, or gets its database **and** its
    sessions key together, can read every host and credential in those workspaces.
  - The database or a backup alone holds them only encrypted.
  - **Local workspaces never reach the server.**
  - The server never gets your master password or your account key. Your preferences,
    run history and approval details stay sealed with keys it does not have (with
    admin account recovery or **Unlock with the account** on it can get at those too:
    see below).
- **What else it keeps for you:** your email, the hash above and your encrypted vault
  header (so another computer can sign in and unlock). The header is useless without
  your master password or recovery key.
- **Run history (from 0.5.0).** What you ran (scripts, snippets, Docker and Services
  actions, tunnels), with its output, is sealed on your device with a key derived
  from the account key (HKDF-SHA256, its own key, so an entry can never pass for a
  vault item) and bound to the entry's id. The server keeps only the id, when the run
  started, the size and the ciphertext, drops entries after the admin's limit (90
  days by default), and gives each account only its own. Sudo passwords and other
  secrets are never put in an entry.
- **Notifications (from 0.5.0).** Unlike run history, the server writes these itself,
  so it can read them: a short title per event (a new sign-in and the device name it
  gave, two-factor, passkey, unlock and master password changes, a failed scheduled
  snippet's name, a host it checks needing attention), with the host's address where
  there is one. Never output, commands or credentials. It keeps each user's last 200
  for 30 days. With **Push with ntfy** on (off by default), each one a user chose also
  goes to the admin's ntfy server, in plain text, to the user's topic: anyone who knows
  a topic on a public ntfy server can read it, so the server makes a long random one,
  and **privacy mode** sends only "Something needs your attention in OpnTerm". The ntfy
  token or password is sealed with a key derived from the server's secret key and never
  shown again or logged. A phone's UnifiedPush address is taken only when it is on the
  admin's ntfy server, so a user can't make the server post anywhere else.
- **OpnTerm refuses weak settings.** If a server asks for weaker password hashing
  than OpnTerm's default, the app stops before sending anything.
- **Forgot master password (from 0.4.0).** A server account's recovery key sets a new
  master password, in the app or the web page, before sign-in. The server keeps a copy
  of your account key sealed by the recovery key (useless without the key, which is
  256 bits; an address without an account gets a decoy) and a hash of a proof derived
  from the account key. The recovery key opens the sealed copy on your device, which
  sends the proof and the new password's derived key; the server never sees the
  recovery key, the account key or either password. Two-factor still applies, every
  session ends, and you get a new recovery key (the old one stops working). Accounts
  made before 0.4.0 can use their recovery key once they have signed in or unlocked
  with the master password after the server was updated; that step needs the
  password-derived key, so an access token alone cannot plant a recovery check.
- **Admin account recovery (from 0.4.0, off by default).** When an admin turns it
  on, their device makes the server's recovery key pair (X25519). The server keeps
  the public key and, for each admin, the private key sealed to that admin's own
  key pair, whose private half is sealed by the admin's account key; admins who hold
  it pass it on from their own devices. **With it on, admins can read the vault of
  every account that takes part.** Each person is told, with the public key's
  fingerprint, at their next sign-in or unlock; only then does their device seal
  their account key to the public key (an ephemeral X25519 key, HKDF-SHA256,
  XChaCha20-Poly1305, bound to the account's id). That upload must carry the
  account's recovery proof, so an access token alone cannot plant one. To restore
  someone, they ask from the sign-in screen and an admin approves after checking it
  is them: the admin's device opens the sealed copy and seals the account key under
  a fresh one-time code (as the personal recovery key does), and the server checks
  that the copy holds this account's key (by its recovery proof) before keeping it.
  The person types the code where the recovery key goes; it works once, for 24
  hours, two-factor still applies, and every session ends. The server never holds a
  private key or an account key in the clear. **What it does not protect against:**
  a server that is taken over could hand out its own public key to accounts not yet
  enrolled; comparing the fingerprint people are shown with the one admins see
  (the web page's Settings > Recovery) catches that. Turning it off deletes the key, every copy and
  every account's sealed key.
- **Two-factor sign-in** with an authenticator app (TOTP), plus 10 one-time recovery
  codes. The server stores the two-factor secrets encrypted with its own secret key,
  and recovery codes only as hashes.
- **Sessions:** each computer gets a short-lived access token (15 minutes) and a
  refresh token that changes on every use. A refresh token used twice ends that
  computer's session, and the app keeps it inside the vault, so it is usable only
  while the workspace is unlocked. Changing the master password signs out your other
  computers; **Sign out** in Settings ends this one.
- Sign-in attempts are rate-limited per address and per account, and at sign-in
  unknown email addresses and user names get the same answers as real ones, so
  signing in doesn't reveal who has an account. A user name and its email count
  toward the same account limit.
- **The installer's admin account (from 0.4.4).** `opnterm-server create-admin`, run
  by the installer on the server's machine, makes the first admin with a user name,
  an email and a temporary password (20 characters from a set without look-alikes,
  about 115 bits), printed once to the terminal and never logged. The server derives
  the auth key from it as the apps do and keeps only the slow hash; there is no vault
  and no key yet. Signing in with it gives no session, only a one-time step to choose
  the master password: the browser makes the vault and the recovery key, and the
  temporary password stops working. It expires after 24 hours; `opnterm-server
  reset-admin-password` (or re-running the installer) replaces it while the account
  waits, and is refused once the account is in use. Anyone who can run commands in
  the server's container could already replace its database, so this gives them
  nothing new.
- Use the server over `https://`. OpnTerm warns before using plain `http://` on a
  local network and refuses it for public addresses.

## The web client

The web client (see [Web client](SERVER.md#web-client)) keeps the same rules as the
apps, with the limits of a page served by the server:

- **Encryption happens in the tab.** The master password, the vault keys and the SSH
  keys exist only in the browser tab's memory. Items are decrypted in the tab, SSH
  sessions are encrypted from the tab to the host, and host keys are checked in the
  tab. The browser's storage holds only encrypted copies of the vault's items and of
  changes not yet sent, and signing out clears them.
- **The server delivers the code.** This is the weakness of every web app: a hacked
  or dishonest server could send a page that reads the master password as it is
  typed. The apps don't have this weakness. Releases sign the list of the page's
  files, and `deploy/check-web.sh` compares what a server sends with that list (see
  [Checking the page your server serves](SERVER.md#checking-the-page-your-server-serves)),
  but a server can send a different page to someone else. The page has no service
  worker, so a page the server once sent can't stay in the browser after the server
  is fixed. If you don't need the web client, leave it off: it is off by default.
- **Strict page rules.** The page's Content Security Policy allows only scripts and
  styles from the server itself, no inline scripts, and connections only back to the
  server, so a script injected through, say, a host name can't run or send anything
  elsewhere.
- **The server sees where you connect.** The server opens the TCP connections for the
  browser, so it sees the address, port, time and amount of traffic of each session,
  and an admin can read that log. It does not see what an SSH session carries. Telnet
  is not encrypted, so a Telnet session through the server can be read by it; the page
  warns first, and Telnet through an SSH jump host is encrypted up to the jump host.
- **Passkeys** (optional) let a browser unlock without the master password. Setting
  one up asks for the master password, then seals the vault keys with a key that
  only the passkey can produce (the WebAuthn PRF extension), and stores the sealed
  keys in that browser. Unlocking needs the passkey itself (a fingerprint, face or
  PIN on the device, or a security key); a copy of the browser's storage without the
  passkey opens nothing. The server never sees the sealed keys or the passkey's
  output. A passkey is tied to the server's address and to one browser. It does not
  protect against a hacked server (which could ask the passkey for its key, as it
  could read a typed password), and anyone who can unlock your device's passkeys can
  unlock the vault in that browser. Changing the master password turns it off; signing
  out removes it.
- **Sign-in passkeys** (optional, from 0.4.4) sign in to the server from any passkey
  manager, Bitwarden included, with no PRF. The server keeps the passkey's public key
  (never a secret), makes a random single-use challenge good for 5 minutes, and checks
  the signature, the site (the host of the server's public address), the page's
  origin, the signature counter, and that the person was verified (fingerprint, face
  or PIN). A sign-in with it counts as two factors, so no code is asked. It opens
  nothing in the vault: the browser ends signed in and locked, and the master
  password (or an unlock passkey) still opens the vault, so a stolen passkey without
  the password gets a session, its encrypted items and what the server would do for
  the account (server sessions: a terminal on the hosts of
  its server workspaces), not the vault. Adding one asks for the master password, so a browser left signed in
  can't add a lasting way in. They use their own WebAuthn user id, so a passkey
  manager doesn't replace the browser's unlock passkey with one. They need the
  server's address to be `https://` (or `localhost`); losing them all locks nobody
  out, as the master password still signs in. The desktop and Android apps don't use
  them: an app can't offer passkeys for a self-hosted address it doesn't know.
- **Passkey unlock with a sign-in passkey** (optional, from 0.4.6, #91) is for passkey
  managers without PRF, such as Bitwarden, which can't turn a passkey into a key.
  Turned on per browser in Settings, Account and security, with the master password and one of
  the account's sign-in passkeys. The browser seals the vault keys (the two the
  master password stands for) under a random 32-byte part that the server makes and
  keeps for that browser, then seals the result again under an AES-GCM key that the
  browser makes and keeps as non-extractable (WebCrypto, in IndexedDB). The server
  hands its part out only with a valid answer from that same passkey (fingerprint,
  face or PIN checked, as for a sign-in): at a passkey sign-in that names the
  browser, or on the lock screen to a session already signed in. So:
  - **The server alone opens nothing.** It never sees the sealed keys, only its own
    random part. A copy of the server's database holds no vault keys.
  - **The browser alone opens nothing.** Its storage holds the doubly sealed keys
    and a key it can't export, never the server's part. A copy of that storage
    without a live session and the passkey is no use.
  - **What it trusts.** Unlike PRF unlock, it trusts the server not to hand its part
    out without the passkey, and the browser not to give up its key. A hacked server
    together with the browser's own key (malware on that computer, or someone using
    it) could open the vault; a hacked server can already read a master password
    typed into a page it serves, so the page's own trust doesn't change. Anyone who
    can use the passkey in that browser can open the vault there, so turn it on
    only in a browser you trust.
  - **Removed** when it is turned off, when signing out of that browser, when the
    passkey it was set up with is removed, when the master password changes
    (changed or reset with the recovery key), and for every browser when an admin
    turns it off (Sign-in and security). Removing it deletes the server's part, so
    the browser's copy can't be opened again.
- **Unlock with the account** (optional, off unless an admin allows it, from 0.4.6)
  gives up zero knowledge for one account, as most web apps (Termix among them) do
  for everyone: any passkey sign-in, on any browser, opens the vault, with no master
  password after the one time it is turned on. It needs the server's sessions key
  (`OPNTERM_SESSIONS_KEY`); an admin allows it in Settings, Sign-in and security,
  and each person turns it on in Settings, Account and security with the master
  password. The browser seals the vault keys under a random 32-byte part it makes
  and sends both; the server keeps the sealed keys and the part sealed under its
  sessions key, and hands both out at any passkey sign-in to the account, or to a
  passkey's answer on the lock screen. So:
  - **The server can open that vault.** Whoever runs it, or anyone with its database
    together with its sessions key (kept apart from the database and its backups),
    can read that account's hosts, passwords and keys. The database alone still
    opens nothing.
  - **A passkey is the whole way in.** Anyone who can use one of the account's
    sign-in passkeys can open the vault, from any browser. A password sign-in still
    asks for the master password.
  - **Removed** when its owner turns it off, when the master password changes
    (changed or reset with the recovery key), and for every account when an admin
    turns it off. Changing the sessions key seals the part again, as for kept
    credentials.
- **In the desktop app** there is no passkey sign-in (see above), so the master
  password unlocks it each time it starts or locks. Unlocking with the system's
  keychain (Touch ID, Windows Hello) needs a signed app and comes with the first
  signed release; until then, set the auto-lock to how often you want to type it.
- **Locking** forgets the keys and hides the terminals; open sessions stay connected
  until the tab closes or you sign out. Closing the tab ends every session.
- **Reloading** keeps you signed in, locked. After signing in, the server gives the
  browser a cookie holding a refresh token of its own for that session: `HttpOnly`
  (the page's scripts can't read it), `SameSite=Strict` (requests from other sites
  don't carry it), sent only to the one address that resumes the session, `Secure`
  when the server's address is `https://`, and gone when the browser closes, unless
  **Remember me** was ticked: then it lasts for the admin's period (30 days unless
  changed, at most 365, 0 turns it off), the server checks that period again at each
  reload, so lowering it shortens browsers already remembered, and once it is over
  the server ends the session. A remembered browser is one anyone using that
  computer's account can bring back to the lock screen, so leave it unticked on
  shared computers. A reload
  trades it for new tokens and a new cookie, then asks for the master password (or
  the passkey) to unlock: it skips the email, the password check and two-factor, but
  the cookie opens nothing in the vault. Anyone who can use your unlocked computer's
  browser before it closes can reach the lock screen, not the vault. Signing out ends
  the session and clears the cookie; a password change made elsewhere, or an admin
  turning the account off, makes the cookie useless.
- **Not yet reviewed by an outside party.** The web client is a preview until it has
  had an external security review.

## The server and its workspaces

From 0.7.0 the server is the hub: after you unlock once, it runs sessions, tunnels,
Dashboard checks and scheduled snippets from a server workspace's own hosts and
credentials, also with all your devices off. Before 0.7.0 you chose this per host.

- **What the server gets.** Everything in your server workspaces: hosts, folders,
  credentials (passwords and private keys), snippets, trusted host keys and settings.
  Local workspaces never reach it. Keep hosts it must not have in a Local workspace.
- **Asked once.** Before the first hand-over the app asks and shows the fingerprint of
  the server's key. **Not now** keeps everything as it was, and what the server would
  run stays off until you switch over in Settings.
- **Sealed to the server's own key.** Each workspace key is sealed to the server's
  sessions key (X25519, HKDF-SHA256 and XChaCha20-Poly1305, bound to your account and
  the workspace), so a proxy or a copy of the traffic can't read it, and a key for one
  account or workspace can't be passed off as another's. Each item is bound to its id,
  version and workspace.
- **Opened in memory only.** The server opens an item when it needs it. It never
  writes one out readable and never logs one.
- **The database and backups stay encrypted.** The sessions key lives in the server's
  `.env` (or a key file), never in its database or its backups, and the admin keeps a
  copy apart from them. A stolen backup, even with its backup key, can't open the
  workspaces. Snippet output the server keeps is encrypted with a key derived from the
  sessions key.
- **The key is pinned.** Your device remembers the server's sessions key the first
  time it sees it and shows its fingerprint in **Settings > Workspaces**. If the
  server shows another key later, the app hands it nothing and says so, with both
  fingerprints. Only trust a new key after the admin confirms they changed it.
- **While a session runs.** The server opens the SSH connection itself, so it sees
  everything the session shows and everything you type, as a jump host would. It keeps
  the terminal's screen and scrollback in its memory (never on disk) so you can attach
  again from any of your devices. Only your account can see, attach to or end your
  sessions. They end when the program in them exits, when you end them, when nobody
  attached for the time the admin set (8 hours by default, 24 with tmux), on a
  restart, and at once when the admin disables your account.
- **Tunnels the server runs** listen on the server's container network only,
  unless the admin publishes one on a port of the server's host. A published
  tunnel has no sign-in of its own: anyone who reaches that port reaches the
  service behind it, as with `ssh -L` on a shared machine. The server only makes
  local forwards to the address you give; no SOCKS proxy and no remote forwards.
- **Host keys stay your decision.** The server connects only to hosts whose key
  your workspace already trusts. For a session you open, a new key is shown to you in
  the app first. Tunnels, checks and scheduled snippets never trust a new key: they
  stop and send you a notice. A changed key is refused.
- **Accounts are separate, not limited.** Every account may use what the server does, for
  its own workspaces only. Nobody, an admin included, sees another account's hosts, scans
  or switches in the apps. An admin can disable an account.
- **Hosts of a server workspace go through the server.** Keep a host in a Local workspace
  if the server should not connect to it. A login asked for when connecting, an SSH
  agent, a proxy command and port forwards always run from your device, and so does
  every host while the server can't be reached. With the server down the apps unlock,
  edit and connect from their own copy.
- **The web client.** The browser pins the key too, but a page sent by a hacked
  server could skip that check (see [The web client](#the-web-client)).
- **Not yet reviewed by an outside party.** This needs an external security review
  before it is used on servers other than the project's own.

## Shared workspaces

- **Members hold everything in the workspace.** A member's devices get the workspace's key,
  sealed by the server to that person's own key pair (X25519), and with it every host and
  saved login, whatever the role. A role limits what a person may change and run, not what
  they can read. Share with people you would give the passwords to.
- **The server checks every request.** Membership and role are looked up each time for
  items, sessions, tunnels, schedules, checks and notices. A User's changes are refused by
  the server, not only hidden in the apps.
- **Removing someone** ends their access and their sessions on its hosts at once, and their
  apps delete their copy at the next sync. A device that was changed to keep it, or that
  never connects again, still has what it had. The workspace's key is not changed. So change
  the passwords and keys that person could see; the app lists them.
- **An app deletes its copy only when the server names the workspace as gone**, never because
  of an error or an entry that is missing.
- **Inviting tells nothing about accounts.** An unknown name gets the same answer as a known
  one and is listed the same, and invitations are rate limited.
- **Admins are not members.** They can only name a member as Owner when no Owner can sign in
  any more; it is logged and every member is told. (Whoever runs the server can still read
  its workspaces: see [above](#the-server-and-its-workspaces).)
- **Sharing one host gives no login.** The other person gets a copy with only the host's
  name, address and how it looks. The server connects for them and looks up the original each
  time, their devices refuse to connect to it themselves, and they can't trust a host key for
  it. **It does not limit what they do on the host:** they have a shell and files as the user
  the login signs in as, and could read or change whatever that user can, including its
  `authorized_keys`. When a share ends, their sessions on the host end.

## Approvals

Approvals (#110) are rules on the server that hold actions until people say yes.

- **A guard against mistakes, not against a determined user.** Snippets, Docker and
  Service actions, tunnels, terminals and Files run from your device straight to the
  host, so only the OpnTerm apps hold them. Someone with the credentials and another
  SSH client, or a changed app, is not stopped. What the server runs itself (scheduled
  snippets, server tunnels, server sessions) the server blocks until a
  request under the holding rule is approved; each approval is used once, and only
  until the rule's wait runs out.
- **The details are end to end.** What a request would run (the host's name, the
  snippet's or script's text, the action) is sealed on the asking device under a
  random key. That key is sealed with the account key for the asker's own devices and
  to each approver's identity key (X25519; the private half is sealed by their account
  key, the same pair an admin uses for admin recovery). The server can't read it. A
  scheduled run's details are sealed by the server, which runs it and knows them
  anyway. An app shows a request only if its sealed host and action match what the
  server holds the asker to.
- **What the server sees:** the rules in plain text (names, kinds, tag names, folder
  and workspace ids, people, counts), and for each request who asked, the device name
  of the sign-in, the rule, the kind of action, the host's id, the times, who voted,
  how, from which device and the reason (in plain text), and how it ended. Requests
  are kept 90 days.
- **The rules are checked by the apps.** For the hosts of server workspaces, the apps
  tell the server which tag rules hold each host so it can hold its own actions. A server rule the apps reported stays on
  that host until an admin changes or deletes the rule, but until the first report a
  tag rule does not hold the server's own actions. A rule for all hosts needs no
  report. When a device can't read the rules, the last ones it read still hold.
- **Votes:** only the approvers fixed when the request was made can vote, each once;
  one No denies it. The person who asked votes only when the rule allows it, and
  when the rule asks for another device, only from another sign-in. Notification
  buttons on the phone vote only with a one-time code the app made, after unlocking.
- **Approvers' keys are pinned.** The apps take approvers' public keys from the
  server, so each device keeps the first key it sees for each approver, like an SSH
  host key, and never seals a request to another one: when the server shows a
  different key, nothing is sent until the person compares fingerprints with the
  approver and trusts the new key (Approvals > Keys, which also shows your own key's
  fingerprint and lets you mark keys you compared). A hacked server can still hand out
  its own key to a device that never saw the real one, so compare fingerprints once,
  and it can mark any request approved or denied: approvals depend on the server
  being honest.

## Network discovery

Discovery runs in the server, on the server's own network, for every account.

- **What the server keeps.** Scan results are kept in its database, not end to end
  encrypted: addresses, MAC addresses, manufacturers, names, open ports, the guessed
  type, your own names and notes for devices, and when each was seen. Each
  account sees only what its own scans found. The admin's log says who scanned which range, and when.
- **Only what the relay may reach.** Scans, Wake-on-LAN packets and switch polls go
  only to addresses the relay's rules allow.
- **Your hosts stay in your vault.** Which devices are already hosts in your
  workspaces is worked out in the browser; the server never learns it.
- **Managed switches.** For the Map, the server polls the switches an admin added,
  over SNMP (read-only access is enough). Their community or SNMPv3 passwords are
  sealed with a key derived from the server's secret key (`OPNTERM_SECRET_KEY`;
  XChaCha20-Poly1305, bound to the switch), opened only in memory to poll, never
  sent back to a browser, never logged and never part of an error. A copy of the
  database holds them only sealed; a backup with its backup key also holds the
  secret key, so it opens them, as it opens the two-factor secrets. SNMPv2c sends
  the community in the clear on the network, as it always does: prefer SNMPv3 with
  SHA and AES (MD5 and DES are not offered).

- **The Windows questions send no login.** To name a Windows computer, discovery
  starts a file-sharing sign-in and stops after the server's challenge: it reads the
  computer's name, domain, build and clock, and hangs up. No account or password is
  tried or sent. What a device answers is untrusted: its size and time are capped,
  its text is cleaned, and it is never logged. These questions go only to addresses
  the relay allows.
- **SNMP strings for "Ask the router".** The community typed there is kept in memory
  only: in the browser tab until OpnTerm locks or the tab closes (in the desktop app,
  until it locks or quits), and in the server only for the ask. It is never stored or
  logged; the ask's log entry holds no community. SNMPv2c sends it in the clear on the
  network, to the devices found and to the server's gateways, so use a read-only
  string that is not reused. Only the scan's owner may ask.
- **What "Old file sharing" means.** The label says a device answered an SMBv1
  question with "yes, I accept it". That protocol is old and has had serious flaws.
  It does not say the device is vulnerable, and no exploit is tried. A missing label
  does not make a device safe: the question may have gone unanswered or been blocked.
  It is the only security check discovery makes.

## The Nmap page

On the desktop app only. OpnTerm does not include, download or install nmap: it runs the
copy you installed, on this computer or on an SSH host.

- **Nothing runs until you press Run.** Opening the page from a device or a host only
  fills in the target.
- **With whose rights.** The command is typed into a terminal and runs as you, or as the
  user the host signs in. For scans that need admin rights it starts with `sudo`, which
  asks in the terminal; the page never asks for or keeps that password. The terminal's own
  "Fill sudo password" works there as in any SSH tab, when it is on.
- **What you type stays an argument.** Targets may hold only the characters of addresses,
  names and networks and cannot start with `-`; ports and script names are checked; every
  other value and extra flag is quoted for the shell. A command you edit by hand is typed
  as you wrote it, on one line without control characters.
- **On a host** the command goes to a new login shell, never to its tmux, a running session
  or after its startup snippet, and only once a look (`command -v nmap`) found nmap there.
  An approval rule for opening terminals holds it too.
- **Nothing is kept.** The page stores no targets, commands or results; saved scans leave
  the target out, but keep any other address you typed in the command or the extra
  flags; the page says so when it sees an IP address there. A session log or command history you turned on records the
  terminal like any other.

## Updating the server

- **The server can't act on its host.** "Update to X.Y.Z" on the web page only makes
  the server write a file in `data/update/`. A systemd unit on the host reads it and
  runs `opnterm-server apply-update` as root, which takes nothing from the file but a
  version `X.Y.Z` newer than the one running, and then pulls the project's image at
  that tag. A taken-over server can at most ask for a newer official release.
- **The image is not checked against the release signature.** Like
  `opnterm-server upgrade` and `docker compose pull`, the updater trusts
  `ghcr.io/stevy2191/opnterm-server` over HTTPS. To pin an image you built or checked
  yourself, set `OPNTERM_IMAGE`; the updater then refuses to run.
- **The backup taken before an update is not encrypted.** It holds `.env` (the
  secret and sessions keys) next to `data/`, so it is written only to `backups/` in
  the install folder, readable by root only (0600), and only the newest 5 are kept.

## If the server is taken over

What someone gets who takes over an OpnTerm server, per setting of your hosts. A
**copy** means the database or a backup (with the backup key) without the
server's `.env`; **the running server** means they can run code on it, read its
`.env` and its memory, and change what it sends. Each line adds to the ones
above it.

| | A copy of the database or a backup | The running server |
|---|---|---|
| **Every account** | Emails, the slow hash of each sign-in key, encrypted vault headers and items (sizes and times, not contents), the relay and server sessions logs (addresses, ports, times), each user's notifications (titles such as new sign-ins and their device names) and ntfy topic, the approval rules and, for each request, who asked and voted, from which device, the rule, the kind of action, the times and the reasons (not what would run). With a backup and its backup key, also the server's secret key and so the two-factor secrets and the ntfy token or password. A weak master password can be guessed offline from the hash or the header; a strong one can't. | The same, and it can refuse or delete what it stores, send any notification to your topic, mark approval requests approved or denied, and hand out its own key instead of an approver's to a device that never pinned the real one, to read the details of that device's requests. It never gets your master password or vault keys from the apps. **The web client** is the exception: a hacked server can send a page that reads the master password as it is typed, and with it the whole vault (see [The web client](#the-web-client)). |
| **A moved account** (its server workspaces handed over, from 0.7.0) | Which items belong to which workspace, and each workspace's key only sealed. Its tunnels (which host's id, where they go, which ports), Dashboard samples (status, OS, uptime, load, memory, disks, containers), the names and timing of its scheduled snippets, and when each run was, its exit status or why it failed. The hosts, credentials, snippets and run output stay encrypted: they open only with the sessions key, which is in `.env`, never in the database or backups. A copy of the whole disk with `.env` opens them all. | Every host and credential in every server workspace, at any time, with none of your devices on. It can sign in to those hosts whenever it wants, run anything, reach whatever their tunnels reach, and see everything server sessions show and everything typed in them. |
| **Local workspaces** | Nothing. | Nothing from the apps. |
| **An account that did not switch over** | Nothing about its hosts beyond its encrypted items (and, for the web client, the relay log). | Nothing from the apps. Through the web client, the address, port, time and amount of traffic of each connection, and what a Telnet session carries. |

So: keep `.env` (the sessions key) apart from the database and its backups. Keep hosts
the server must not have in a Local workspace. On hosts it runs tunnels, checks and
snippets on, prefer a dedicated user with only the rights those need. If the server may
have been taken over, change the passwords and keys of the hosts in your server
workspaces.
