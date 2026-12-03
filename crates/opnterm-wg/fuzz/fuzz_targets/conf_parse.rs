// SPDX-License-Identifier: GPL-3.0-or-later
//! Any text given to the `.conf` parser: it must never panic, and a file it
//! accepts must, once made into a network and written out, parse again to
//! the same network.
#![no_main]

use libfuzzer_sys::fuzz_target;
use opnterm_core::ids::WorkspaceId;
use opnterm_wg::config;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let Ok(conf) = config::parse(text) else {
        return;
    };
    let workspace = WorkspaceId::new();
    let (network, key) = conf.into_network(workspace, "Fuzz");
    let written = config::write(&network, key.as_ref());
    let again = config::parse(&written).expect("a written file parses");
    let (back, back_key) = again.into_network(workspace, "Fuzz");
    assert_eq!(back.addresses, network.addresses);
    assert_eq!(back.dns, network.dns);
    assert_eq!(back.mtu, network.mtu);
    assert_eq!(back.peer, network.peer);
    assert_eq!(back_key.map(|k| k.private_key), key.map(|k| k.private_key));
});
