// SPDX-License-Identifier: GPL-3.0-or-later
//! Finds SSH agent sockets (system agent, Bitwarden, 1Password).

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentSocket {
    pub label: String,
    pub path: PathBuf,
}

/// Returns the agent sockets that exist, in priority order.
pub fn detect_agent_sockets(env_sock: Option<&str>, home: &Path) -> Vec<AgentSocket> {
    let mut candidates: Vec<(&str, PathBuf)> = Vec::new();
    if let Some(s) = env_sock.filter(|s| !s.is_empty()) {
        candidates.push(("System SSH agent", PathBuf::from(s)));
    }
    candidates.push((
        "Bitwarden (App Store)",
        home.join("Library/Containers/com.bitwarden.desktop/Data/.bitwarden-ssh-agent.sock"),
    ));
    candidates.push(("Bitwarden", home.join(".bitwarden-ssh-agent.sock")));
    candidates.push((
        "1Password",
        home.join("Library/Group Containers/2BUA8C4S2C.com.1password/t/agent.sock"),
    ));
    candidates
        .into_iter()
        .filter(|(_, p)| p.exists())
        .map(|(label, path)| AgentSocket {
            label: label.to_string(),
            path,
        })
        .collect()
}
