# Security model

How OpnTerm protects your secrets. To report a vulnerability, see
[SECURITY.md](../SECURITY.md). Back to the [README](../README.md).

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
  [Verify a download](INSTALLING.md#verify-a-download)).
- A Local workspace stays on your computer. Apart from the server workspaces you add
  and the Dashboard's checks of your own hosts, the only network request OpnTerm makes
  by itself is a daily check for a newer GitHub release, which you can turn off in
  Settings.
- Dashboard status and metrics are kept on this computer only; they are never sent to
  a server or synced. Background checks never prompt and never trust an unknown or
  changed host key.
- Touch ID unlock is not in 1a; it arrives with the first signed release.

## Server workspaces

- **One password, two keys.** On your computer the master password goes through
  Argon2id once, and two separate keys are derived from the result: one unlocks your
  vault, the other proves to the server that you know the password. Only the second
  one is sent, and the server stores only a slow hash of it. It cannot be turned back
  into the vault key or the password.
- **The server can't read your vault.** It keeps your email, that hash and your
  encrypted vault header (so another computer can sign in and unlock). The header is
  useless without your master password or recovery key.
- **OpnTerm refuses weak settings.** If a server asks for weaker password hashing
  than OpnTerm's default, the app stops before sending anything.
- **Two-factor sign-in** with an authenticator app (TOTP), plus 10 one-time recovery
  codes. The server stores the two-factor secrets encrypted with its own secret key,
  and recovery codes only as hashes.
- **Sessions:** each computer gets a short-lived access token (15 minutes) and a
  refresh token that changes on every use. A refresh token used twice ends that
  computer's session, and the app keeps it inside the vault, so it is usable only
  while the workspace is unlocked. Changing the master password signs out your other
  computers; **Sign out** in Settings ends this one.
- Sign-in attempts are rate-limited per address and per account, and at sign-in
  unknown email addresses get the same answers as real ones, so signing in doesn't
  reveal who has an account.
- Use the server over `https://`. OpnTerm warns before using plain `http://` on a
  local network and refuses it for public addresses.
