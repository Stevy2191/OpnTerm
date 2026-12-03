// SPDX-License-Identifier: GPL-3.0-or-later
//! WireGuard networks in the app: how a connection to a host gets its
//! [`Dialer`].

use opnterm_connect::Dialer;
use opnterm_state::{AppData, ConnectPlan};

/// How `plan`'s first connection is made: directly, or through its
/// network with this device's key (read from the vault now, never kept
/// in the plan).
pub fn dialer(data: &AppData, plan: &ConnectPlan) -> Dialer {
    match plan.network() {
        None => Dialer::Direct,
        Some(network) => {
            let key = data
                .network_key(plan.host.workspace, network.id)
                .ok()
                .flatten();
            Dialer::network(network.clone(), key)
        }
    }
}
