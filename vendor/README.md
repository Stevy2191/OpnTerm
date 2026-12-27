<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# Changed copies of other projects' crates

`[patch.crates-io]` in the root `Cargo.toml` uses these instead of the ones on
crates.io. Each keeps its own licence.

## rustls-platform-verifier 0.7.1 (MIT or Apache-2.0)

`winrm-rs` 3.1.0 (PowerShell hosts) calls `Verifier::new_with_extra_roots`,
which this crate has everywhere but on Android, so the phone app would not
compile. The only change is that function in `src/verification/android.rs`,
marked `OpnTerm:`. OpnTerm itself never verifies through it: PowerShell hosts
are checked against the one certificate the user trusted. The tests and
examples are left out.

Remove it once a `winrm-rs` that compiles for Android is out.
