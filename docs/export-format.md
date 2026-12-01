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
  "needs_secret": [ "<credential uuid>" ]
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

Selection: an empty selection exports the whole workspace. Selecting a folder includes all descendant
folders and hosts. Items whose parent is not exported become top-level. Credentials are included when
referenced via `Saved` by exported items; known hosts when their host matches an exported host address.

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
