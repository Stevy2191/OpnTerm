# `.opnterm` export format (version 1)

## File layout

| Offset | Size | Meaning |
|--------|------|---------|
| 0 | 8 | Magic `OPNTERM\0` |
| 8 | 2 | Format version, `u16` big-endian (currently `1`) |
| 10 | 1 | Flags. bit0 = payload is encrypted. Other bits are reserved (written as 0, ignored on read) |
| 11 | rest | Payload |

The payload is the UTF-8 JSON `ExportBundle`. When bit0 is set it is wrapped by
`opnterm_vault::seal_with_passphrase`: `salt(16) || m_kib,t,p (3 x u32 BE) || XChaCha20-Poly1305 sealed(JSON)`,
keyed by Argon2id over the export passphrase (header bound as AAD).

A file whose format is greater than the version this build supports is refused with
`NewerFormat { found, supported }`. Older formats must always keep importing; the test
`v1_fixture_still_imports` guards this with `tests/fixtures/export-v1-plain.opnterm`.

## Secrets and passphrases

- Without a passphrase the file is plain JSON and **contains no secrets**: `VaultPassword.password`,
  `VaultKey.private_key` and `VaultKey.passphrase` are emptied (also for credentials embedded in
  host/folder settings as `Own`), and the affected credential ids are listed in `needs_secret`.
- Including secrets requires a passphrase.
- Any passphrase must be at least 12 characters (counted as Unicode scalar values).
- Reading: wrong passphrase or tampering gives `WrongPassphrase`; a malformed envelope gives
  `NotAnOpntermFile`; an encrypted file without a passphrase gives `PassphraseRequired`.

## JSON schema (`ExportBundle`)

```json
{
  "format": 1,
  "app_version": "0.1.0",
  "folders":     [ Folder ],
  "hosts":       [ Host ],
  "credentials": [ Credential ],
  "known_hosts": [ { "host": "...", "port": 22, "algorithm": "ssh-ed25519", "fingerprint_sha256": "..." } ],
  "needs_secret": [ "<credential uuid>" ],
  "snippets":    [ Snippet ],
  "networks":    [ Network ],
  "scripts":     [ Script ]
}
```

`Folder`, `Host`, `Credential` and `HostSettings` use the serde representation of the types in
`crates/opnterm-core/src/model.rs` (ids are UUID strings, enums are externally tagged, `Secret` is a
plain string, `order_key` is a fractional-index hex string). `HostSettings` is written as
`HostSettingsRecord`: remote forwards (`ssh -R`) are in their own `remote_forwards` list (always
written, empty when there are none), not in `forwards`, so an older OpnTerm that does not know them still reads the file and
skips them. `proxy_command` is the host's or folder's proxy command. Whether a proxy command, a remote
forward or a local forward that allows other computers may run is decided on each computer (it
asks first) and is never part of a file.

`networks` (added with WireGuard networks; older files have none) uses the serde representation of
`Network` in `crates/opnterm-core/src/network.rs`. It never holds a private or preshared key, even in
an export or backup with secrets: each device makes its own key for a network, and keys are not part
of the workspace snapshot at all. `HostSettings.network` is a network id (or `null` for none).

`scripts` (added with the script library, #18; left out when empty, and older files have none)
uses the serde representation of `Script` in `crates/opnterm-core/src/scripts.rs`: the text
without a byte order mark, and `encoding` (`utf8`, `utf8_bom`, `utf16_le` or `utf16_be`), so the
file can be written back byte-for-byte. Scripts are exported with the whole workspace only, not
with a selection. On import, a script with the same name (case ignored) and text as one already
there is skipped.

Selection: an empty selection exports the whole workspace. Selecting a folder includes all descendant
folders and hosts. Items whose parent is not exported become top-level. Credentials are included when
referenced via `Saved` by exported items; known hosts when their host matches an exported host address;
networks when an exported folder or host is set to use them.

## Import rules

- Every folder, host and credential id (including embedded `Own` credentials) is replaced by a fresh UUID
  and all references (`parent`, `folder`, `Saved`) are rewritten. A `Saved` reference to a credential not
  in the bundle becomes `Inherit`.
- `workspace` is set to the target workspace on every record.
- Top-level items go under the chosen target folder, with order keys appended after its existing children.
- Conflict: an incoming host with the same name (case-insensitive) and same address as an existing host.
  `Skip` ignores it; `Replace` overwrites the existing host's content, keeping its id, folder and position;
  `KeepBoth` imports it as `<name> (imported)`.
- Known hosts are imported as-is; the repository de-duplicates them.
- A network with the same peer public key, endpoint and addresses as one already in the workspace is
  not added again: settings that pointed at it use the existing one. Other networks get fresh ids.
  A `network` setting naming a network that is neither in the file nor already there becomes `Inherit`.

## `.opnbackup` app backup format (version 1.0)

"Back up OpnTerm…" writes one file with everything needed to set OpnTerm up again on
another computer. It is always encrypted.

### File layout

| Offset | Size | Meaning |
|--------|------|---------|
| 0 | 8 | Magic `OPNBKUP\0` |
| 8 | 2 | Major version, `u16` big-endian (currently `1`) |
| 10 | 2 | Minor version, `u16` big-endian (currently `0`) |
| 12 | 1 | Flags. bit0 = encrypted, always set (a file without it is refused). Other bits reserved |
| 13 | rest | `opnterm_vault::seal_with_passphrase_aad(passphrase, header, JSON)` |

The body is sealed as an `.opnterm` file with secrets (`salt(16) || m_kib,t,p (3 x u32 BE)
|| XChaCha20-Poly1305 ciphertext`, Argon2id key), except that the AAD is the 13-byte
file header followed by the salt and parameters. Changing any header byte (version,
flags) therefore makes decryption fail like a wrong passphrase.

The passphrase must be at least 12 characters. Wrong passphrase or tampering gives
`WrongPassphrase`; an `.opnterm` export given instead is recognised (`IsExportFile`).

### Versions

- A **newer minor** version only adds fields; readers ignore fields they do not know, and
  missing optional fields take their defaults. Such a backup restores.
- A **newer major** version is refused before asking for the passphrase (from the
  header) and again after decrypting (from `format.major`), with "made by a newer
  version of OpnTerm; update OpnTerm".
- Each workspace's `bundle` is an `ExportBundle` (above); a bundle with a newer export
  `format` is refused the same way.

### JSON schema (`AppBackup`)

```json
{
  "format": { "major": 1, "minor": 0 },
  "app_version": "0.2.10",
  "created_at": 1764633600,
  "workspaces": [
    { "name": "Home", "defaults": HostSettings, "bundle": ExportBundle }
  ],
  "server_accounts": [
    { "email": "me@example.com", "server_url": "https://opnterm.example.com", "workspaces": ["Team"] }
  ],
  "settings": "<the settings.json text>",
  "highlight_profiles": [ { "id": "my-switch", "toml": "<profile TOML>" } ],
  "skins": [ { "id": "neon", "files": [ { "path": "skin.toml", "data": "<base64>" } ] } ]
}
```

- `workspaces`: every **unlocked Local** workspace. `bundle` is the whole-workspace
  export bundle **with secrets** (`needs_secret` is empty); `defaults` is the workspace's
  default host settings (its references point at ids inside `bundle`).
- `server_accounts`: server workspaces are not stored, only where to sign in again
  (no tokens, no data).
- `settings`: the settings file as JSON text (optional).
- `highlight_profiles`: the user's own profiles (`<data>/highlight/*.toml`), not the
  built-ins.
- `skins`: each imported skin folder (`<data>/skins/<id>/`), every regular file by its
  `/`-separated path relative to that folder, contents base64. A folder that breaks the
  `.opnskin` package rules (at most 32 files, 10 MiB per file and 20 MiB in all, only
  `skin.toml`, `strings.toml`, `LICENSE*` and `fonts/*.ttf|otf`, a valid `skin.toml`) is
  left out, and the Back up dialog names it.
- Never included: the vault master password, recovery key, vault headers, server
  refresh tokens or sessions, Dashboard samples and activity, session logs.

### Restore rules

- A file over 512 MiB is refused before it is read.
- Each workspace becomes a **new** Local workspace, imported with the rules above into
  the empty workspace (new ids). If its contents cannot be imported, the new workspace
  is deleted again and the error is shown; nothing half-filled is kept. A name already used here (ignoring case) becomes
  `Name (restored)`, then `Name (restored 2)`, …; nothing is merged or overwritten.
- The restored workspaces share one master password (one vault key and recovery key):
  on a first launch (or when no Local workspace is unlocked) the one chosen for the
  restore, otherwise that of an unlocked Local workspace. Changing the master password
  of any of them changes it for all workspaces that share it, so the old password
  unlocks none of them.
- Host keys in the backup are trusted, in the restored workspaces only.
- `defaults` are rewritten to the new credential and host ids (a reference to something
  not in the bundle inherits again); forwards never start on their own.
- A profile or skin whose id is already here is skipped (identical or not); a different
  one with the same id is kept as it is here. Every skin is checked with the `.opnskin`
  package rules (above; paths that are absolute, contain `..`, `\`, `:` or control
  characters are refused) and installed like a package: a temporary folder renamed into
  place, folders 0700, files 0600, never over an existing skin.
- Settings are replaced only when the user ticks it (default on for a first launch). The
  preview lists the security settings that would change (lock after inactivity, lock on
  sleep, update check, automatic updates).
