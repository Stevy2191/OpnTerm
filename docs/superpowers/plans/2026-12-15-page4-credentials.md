<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# Page 4 (Credentials and unlock) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Credentials become a page with a list and a detail pane on the desktop and the
web, and a list → detail screen pair on Android. They are no longer a pop-up table. Add:
- **Install on a host…**, which appends the public key to the host's `authorized_keys`.
- **Generate new key**, Ed25519 or RSA 4096, made on the device.
- **Notes** on a credential (synced).
- The phone unlock screen with fingerprint first.

**Architecture:**
- Everything the three clients show comes from shared Rust in
  `opnterm_core::credentials`, so no client keeps its own copy:
  - list rows, filter, search and row subtitles;
  - the detail lines ("Signs in with", "Default for", "Used by");
  - the duplicate name;
  - the install command and how its result reads.
- The web reaches it through `opnterm-web-core`, Android through `opnterm-mobile`.
- Key generation lives in `opnterm-ssh::keys`, which all three already link (the web via
  wasm with `ring`). It replaces the phone-only Ed25519 code in `opnterm-mobile/src/keys.rs`.
- Install runs one `exec_output` on a connection opened with the host's own effective
  credential. That means the same resolve path a terminal uses, jump hosts included.

**Tech Stack:** Rust workspace (GPUI desktop, Leptos/wasm web, UniFFI + Jetpack Compose
Android), russh / ssh-key.

**Spec:** `docs/superpowers/specs/2026-12-13-pages2-6-layout-design.md`, section "Page 4:
Credentials and unlock", plus "Sync rule" and "Skins". Mockups are in
`.superpowers/sdd/2026-12-13-page1-layout/mockups/`. Copy them to
`docs/superpowers/mockups/page4/` in Task 1, as page 3 did:
- DesktopCredentials (list + detail)
- DesktopCredentialNew (new credential with Generate)
- PhoneCredentials (list)
- PhoneUnlock

## Global Constraints

- **Themes do not change.** New UI uses skin tokens and existing variants only, with no
  hex colours in code. Panels draw their edge with `border`.
- **Every existing credential feature keeps working:**
  - create, edit and delete;
  - every kind (Password, Key, SSH agent, Ask each time) and the Windows domain;
  - paste a key, and passphrase-protected keys;
  - "used by" counts and the delete warning;
  - folder and workspace defaults;
  - import and export.
  Nothing is removed; it moves into the page.
- **Sync:**
  - `notes` is a new field on the synced `Credential`: `#[serde(default)]`, always written,
    so clearing it survives the unknown-field overlay and the sync merge.
  - A credential saved by 0.5 (no `notes`) opens fine and gains `"notes":""` on its next
    save (harmless; 0.5 keeps unknown keys).
  - The merge already keeps keys it doesn't know (`opnterm-sync/src/merge.rs`).
  - Never add a variant to `CredentialKind`: an older client would fail to parse the
    record. Generated keys are plain `VaultKey`s.
- **Secrets:**
  - The private key is never shown, logged, put on the clipboard or sent to the server
    unencrypted. That covers generated keys too.
  - Copy copies only the public key.
  - The install command carries only the public key.
- **"Last used" from the mockup is left out.** OpnTerm doesn't record it, and a
  per-device value would disagree across devices. The header subtitle shows the kind
  only ("Key sign-in").
- **Copy, verbatim:**
  - the filter "All", "Passwords", "Keys", "Agent";
  - "Search credentials";
  - row subtitles like "Key · ED25519 · 11 hosts · default for Servers", "Password · 6
    hosts", "SSH agent · 3 hosts", "Asks when you connect · 1 host", "Key · RSA 2048 ·
    Not used";
  - the footer "Synced to all your devices, end-to-end encrypted.";
  - the detail labels "Username", "Signs in with", "Public key", "Default for", "Used
    by", "Notes";
  - the buttons "Edit", "Duplicate", "Delete", "Copy", "Install on a host…", "Paste from
    clipboard", "Generate new key";
  - the key types "Ed25519" and "RSA 4096";
  - the help lines from the mockup:
    - "The private key is never shown, exported plain, or sent to the server
      unencrypted."
    - "Install adds it to the host's authorized_keys, signing in once with what the host
      uses now."
    - "Hosts in this folder use it unless they pick another."
    - "Click a host to open it."
    - "Generated on this device. Copy the public key or install it on hosts afterwards."
  - phone unlock: "<Workspace> is locked", "Unlock to see your hosts and sessions.
    Sessions on your server keep running.", "Touch the sensor", "Unlock", "Use recovery
    key", "Switch workspace".
- Commit to `main` as `Stevy2191 <sstevens117@protonmail.com>`, with conventional
  messages and no Claude trailers. SPDX headers on new files. `cargo fmt --check`,
  workspace clippy with `-D warnings`, and the tests must pass. Locally, GPUI crates need
  `--features gpui_platform/runtime_shaders`.
- Update `tests/web` and the Android `EndToEndTest` in the same task that changes the UI
  they drive. Grep them for "Credentials" and every label you move.

## Review Focus

1. **A 0.5 credential round-trips:** it opens, is edited, and saves gaining only
   `"notes":""` (always written, `#[serde(default)]`, so clearing notes survives the
   overlay) and no other change to its payload. (Task 1 test.)
2. **Install on a host is idempotent and safe:**
   - Running it twice leaves one line in `authorized_keys`.
   - A missing `~/.ssh` is created 700 and the file 600.
   - A key comment with spaces, quotes or `$` is quoted correctly.
   - A host whose credential is "Ask each time" prompts once.
   - A failure shows the host's stderr in one line.
   (Task 1 command tests, and Task 2 with a test server where one exists.)
3. **Generate:**
   - Ed25519 and RSA 4096 keys parse back with `public_key_of`.
   - Two runs differ.
   - The passphrase, if given, encrypts the saved key.
   - On the web, RSA 4096 shows "Generating…" and never freezes the tab for more than one
     frame without feedback (run it off the UI path, or chunked).
4. **Delete a credential that is a folder default and used by hosts:** the warning names
   both, as today, and the page moves to the next row afterwards.
5. **Phone unlock:**
   - With fingerprint off or unavailable, the password field is focused and "Touch the
     sensor" is hidden.
   - A cancelled prompt leaves the password path usable.
   - "Switch workspace" lists only workspaces on this phone.

---

### Task 1: Shared credentials model, key generation, install command

**Files:**
- Modify: `crates/opnterm-core/src/model.rs` (`Credential.notes`).
- Modify: `crates/opnterm-core/src/credentials.rs` (rows, filter, detail, duplicate,
  draft notes).
- Modify: `crates/opnterm-ssh/src/keys.rs` (`generate_key`, `fingerprint_of`).
- Modify: `crates/opnterm-mobile/src/keys.rs` (use `generate_key`; new UniFFI records),
  and the `opnterm-web-core` exports.
- Test: `crates/opnterm-core/tests/credentials.rs`, the `opnterm-ssh` key tests, and the
  record round-trip test.

**Produces:**
- `CredentialFilter { All, Passwords, Keys, Agent }`. Ask each time and other kinds
  appear only under All.
- `credential_rows(snap, ws, filter, query) -> Vec<CredentialRow { id, name, subtitle }>`,
  sorted by name. The query matches name or username, case-insensitive.
- `credential_detail(snap, ws, id) -> CredentialDetail`, with:
  - `username`;
  - `signs_in_with`: for example "ED25519 SHA256:k9Qe…2mWx · passphrase saved", or
    "Password saved", "SSH agent · Bitwarden", "Asks when you connect";
  - `public_key: Option<String>`;
  - `default_for: Vec<(FolderId | Workspace, name)>`;
  - `used_by: Vec<(HostId, name)>`, with the first 8 shown plus "+N more";
  - `notes`.
- `duplicate_name(existing, name)`: "X copy", then "X copy 2" and so on.
- `opnterm_ssh::keys::generate_key(KeyType::{Ed25519, Rsa4096}, comment, passphrase: Option<&str>) -> GeneratedKey { private_key, public_key, fingerprint }`.
  It uses the `ssh-key` crate already in the tree through russh.
- `opnterm_ssh::keys::fingerprint_of(public_key) -> String` (SHA256, shortened as in the
  mockup).
- `install_command(public_key) -> String`. This is a POSIX `sh` one-liner that:
  - makes `~/.ssh` (700);
  - touches `authorized_keys` (600);
  - appends the key only if the exact line isn't there (`grep -qxF`);
  - prints `added` or `present`.
  The key is single-quoted with `'` escaped.
- `install_result(ExecOutput) -> Result<InstallOutcome { Added, AlreadyThere }, String>`.

- [ ] Write failing tests for each item above, including a 0.5 record fixture without
  `notes`.
- [ ] Implement, export through `opnterm-web-core` and `opnterm-mobile`, and regenerate
  the UniFFI Kotlin bindings.
- [ ] Copy the four mockups into `docs/superpowers/mockups/page4/`.
- [ ] Commit: `feat: shared credentials page model, key generation and install command`.

### Task 2: Desktop Credentials page

**Files:**
- Modify: `crates/opnterm-ui/src/credentials.rs` (rewrite `CredentialsView` as a page;
  keep `CredentialDialog` for New and Edit).
- Modify: `crates/opnterm-ui/src/sidebar.rs`, `apps/opnterm-mac/src/app.rs` (new
  `TabKind::Credentials`; the rail opens or focuses it and shows it as current).

**Steps:**
- [ ] The rail's key icon opens a "Credentials" tab, or focuses it if it's open. Build:
  - the left column, 300px: search, filter chips, rows, the footer line;
  - the right pane: header (name, kind, Edit, Duplicate, Delete) and rows per the
    mockup;
  - a scroll in each column.
- [ ] Clicking a "Used by" host opens its host editor. A "Default for" folder opens its
  folder settings.
- [ ] "+ New" and Edit open `CredentialDialog`, with:
  - the Signs in with segmented control;
  - for Key: Paste from clipboard, or Generate new key (type Ed25519 / RSA 4096; the ✓
    line shows the fingerprint);
  - Passphrase and Notes.
- [ ] Install on a host… opens a host picker. It lists this workspace's SSH hosts, and
  those already using this credential sort last.
  - It connects with the host's effective credential through `opnterm-connect` and runs
    `install_command`.
  - It shows a toast: "Key added to web-01", "Key was already on web-01", or the error.
  - It's one at a time, with Cancel while it runs.
- [ ] Delete keeps today's warning and moves selection to the next row. An empty
  workspace shows "No credentials yet" with "+ New".
- [ ] Run the app (`cargo run -p opnterm-mac --features gpui_platform/runtime_shaders`)
  and check it by eye against DesktopCredentials and DesktopCredentialNew in Nord,
  Default Light and Cursed. Save screenshots in the sdd folder.
- [ ] Commit: `feat: credentials page with install on a host and generated keys on the desktop`.

### Task 3: Web Credentials page

**Files:**
- Modify: `apps/opnterm-web/src/editors.rs` (move the `Credentials` dialog into a page
  component).
- Modify: `apps/opnterm-web/src/frame.rs` (new `Pane::Credentials`; the rail and the
  phone drawer open it), `apps/opnterm-web/src/palette.rs` and `static/style.css`.
- Test: `tests/web` (the credentials specs).

**Steps:**
- [ ] Build the same page as Task 2, from the web-core exports.
  - On a narrow screen it is list → detail with a back arrow, as on the phone.
- [ ] Generate runs in wasm. RSA 4096 shows "Generating…" on the button and yields to
  the event loop (`spawn_local` with a timeout tick) before it starts.
- [ ] Install uses the web's existing SSH session path (the same one a web terminal
  opens), then the toast copy from Task 2.
- [ ] Update `tests/web` for the page, the filter, Generate (Ed25519 only, for speed),
  and Copy.
- [ ] Commit: `feat(web): credentials page with install on a host and generated keys`.

### Task 4: Android Credentials and unlock

**Files:**
- Modify: `apps/opnterm-android/.../ui/QuickAndCredentials.kt` (replace
  `CredentialsDialog` with `CredentialsScreen` and `CredentialDetailScreen`; the editor
  gets Generate with a type and Notes).
- Modify: `.../Screen` (new `Screen.Credentials` and `Screen.Credential(id)`),
  `AppRoot.kt`, `HostsScreen.kt` (its menu item opens the screen), `TabScreens.kt` (a
  "Credentials" row in Settings) and `HomeScreen.kt` (`tabOf` maps both screens to the
  Settings tab, like Servers).
- Modify: `.../ui/VaultScreens.kt` (`UnlockScreen`).
- Test: `EndToEndTest.kt`.

**Steps:**
- [ ] Build the list per PhoneCredentials: top bar "‹ Credentials" with +, the filter
  chips, rows with subtitle and ›, and the footer line. The detail screen has the same
  rows as the desktop pane, and Install on a host… uses a bottom-sheet host picker.
- [ ] Rework `UnlockScreen` per PhoneUnlock:
  - the title and help copy;
  - the fingerprint button "Touch the sensor" first, which auto-prompts once as today;
  - the master password and Unlock;
  - Use recovery key;
  - Switch workspace, opening `WorkspaceSwitch`.
- [ ] Update `EndToEndTest` for the new screens. Render previews on the AVD
  "Medium_Phone_API_37.0" (JBR from Android Studio for Gradle) in Nord and Default Light
  and put them in front of Sean.
- [ ] Commit: `feat(android): credentials screens and fingerprint-first unlock`.

### Task 5: Page review and CI

- [ ] One review of the page's whole diff with the top model, against this plan and the
  Review Focus list.
- [ ] Fix what it finds, in one commit.
- [ ] Push to `main` and wait for CI to go green.
- [ ] Update `.superpowers/sdd/2026-12-15-page4-credentials/progress.md` and the
  memory note.
