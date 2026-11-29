# Third-party patched crates

## xattr-0.2.3

Upstream: https://github.com/Stebalien/xattr (MIT OR Apache-2.0; licence files
kept in the directory). Copyright (c) Steven Allen.

Used through `[patch.crates-io]` in the workspace `Cargo.toml`. It reaches the
build via `gpui 0.2.2 -> gpui_http_client -> zed-async-tar` (default feature
`xattr`).

Change: `src/sys/mod.rs` defines `ENOATTR` as `libc::ENODATA` on Linux and
Android, because libc >= 0.2.190 no longer exports `ENOATTR` there (it was
always an alias of `ENODATA`). macOS and the BSDs are unchanged. The upstream
`tests/` directory and CI files were dropped; nothing else was modified.

Remove this patch once gpui depends on an xattr release that builds with
current libc.
