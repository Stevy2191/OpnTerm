// SPDX-License-Identifier: GPL-3.0-or-later

#[test]
fn version_matches_package() {
    assert_eq!(opnterm_core::VERSION, env!("CARGO_PKG_VERSION"));
}
