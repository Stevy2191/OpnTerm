// SPDX-License-Identifier: GPL-3.0-or-later
//! A pretend switch for the browser tests: answers SNMP v2c on
//! 127.0.0.1:`port` with community `community` from a recorded walk
//! (`snmpwalk -On` output).
//!
//!     fake_snmp_agent <walk file> <port> <community>

use opnterm_scan::snmp::{agent::Agent, parse_walk_text};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, file, port, community] = args.as_slice() else {
        eprintln!("usage: fake_snmp_agent <walk file> <port> <community>");
        std::process::exit(2);
    };
    let walk = parse_walk_text(&std::fs::read_to_string(file).expect("the walk file"));
    let port: u16 = port.parse().expect("a port");
    let sock = tokio::net::UdpSocket::bind(("127.0.0.1", port))
        .await
        .expect("the agent's port");
    println!("answering {} rows on 127.0.0.1:{port}", walk.len());
    Agent::new(walk, Some(community.clone()), None)
        .serve(sock)
        .await;
}
