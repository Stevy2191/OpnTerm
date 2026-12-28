# Building from source

Back to the [README](../README.md).

You need a recent stable Rust toolchain (1.100 or later; see `rust-version` in `Cargo.toml`).

```sh
git clone https://github.com/Stevy2191/OpnTerm
cd OpnTerm
cargo run -p opnterm-mac --release
```

Run the checks CI runs:

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Tests that need Docker (real SSH and Telnet servers) are ignored by default. Start the
fixtures and include them:

```sh
docker compose -f tests/fixtures/compose.yml up -d --build --wait
cargo test --workspace -- --include-ignored
```

To build the dmg yourself, on a Mac: `cargo install cargo-packager --locked` and
`cargo packager --release -p opnterm-mac --formats dmg`.

The app builds on macOS, Windows and Linux. The app crate is called `opnterm-mac` for
historical reasons; it also builds the Windows and Linux apps (the Windows installer
installs it as `OpnTerm.exe`, the Linux packages as `opnterm`). On Windows it needs the
Visual Studio C++ build tools with the Windows SDK; set `AWS_LC_SYS_PREBUILT_NASM=1` so
the crypto library doesn't need NASM. The installer is built with Inno Setup from
`packaging/windows/opnterm.iss` (see `.github/workflows/windows-packages.yml`). On Linux
it needs these development packages:

- Debian/Ubuntu: `libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libvulkan-dev
  libxcb1-dev libfontconfig-dev`
- Fedora: `libxkbcommon-devel libxkbcommon-x11-devel wayland-devel vulkan-loader-devel
  libxcb-devel fontconfig-devel`

## Contributing

Issues and pull requests are welcome. Please use conventional commit messages
(`feat:`, `fix:`, `docs:`, `chore:`), since release notes are generated from them, and
make sure the checks above pass. Every source file starts with an
`SPDX-License-Identifier: GPL-3.0-or-later` line.
