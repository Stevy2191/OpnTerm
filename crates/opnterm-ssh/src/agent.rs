// SPDX-License-Identifier: GPL-3.0-or-later
//! Finds SSH agent sockets (system agent, Bitwarden, 1Password).

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentSocket {
    pub label: String,
    pub path: PathBuf,
}

/// The OpenSSH agent's pipe on Windows.
pub const WINDOWS_AGENT_PIPE: &str = r"\\.\pipe\openssh-ssh-agent";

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
    let mut found: Vec<AgentSocket> = candidates
        .into_iter()
        .filter(|(_, p)| p.exists())
        .map(|(label, path)| AgentSocket {
            label: label.to_string(),
            path,
        })
        .collect();
    // Windows: the OpenSSH agent's named pipe, which 1Password and
    // Bitwarden also serve. A pipe can't be checked for beforehand.
    if cfg!(windows)
        && !found
            .iter()
            .any(|s| s.path.as_os_str() == WINDOWS_AGENT_PIPE)
    {
        found.push(AgentSocket {
            label: "Windows SSH agent".to_string(),
            path: PathBuf::from(WINDOWS_AGENT_PIPE),
        });
    }
    found
}
