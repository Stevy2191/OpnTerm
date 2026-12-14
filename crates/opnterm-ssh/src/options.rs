// SPDX-License-Identifier: GPL-3.0-or-later
//! What a host's SSH settings (keepalive misses, signing in with the
//! agent, agent forwarding, environment variables) become for a
//! connection. One mapping for every client that opens SSH from
//! [`EffectiveSettings`].

use std::path::{Path, PathBuf};
use std::time::Duration;

use opnterm_core::inherit::EffectiveSettings;

use crate::auth::SshAuth;

/// Unanswered keepalives russh allows when a setting gives none.
pub const DEFAULT_KEEPALIVE_MISSES: usize = 2;

/// The SSH settings beyond host, port, credential and algorithms.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SshExtras {
    /// Missed keepalive replies before the connection counts as dropped
    /// (0: russh's default).
    pub keepalive_max_misses: u32,
    /// Sign in with the identities of the agent at this socket before the
    /// saved credential.
    pub agent_sign_in: Option<PathBuf>,
    /// Ask the server to forward its agent channel, answered from this
    /// local agent socket. `None`: agent forwarding is not requested.
    pub forward_agent: Option<PathBuf>,
    /// Variables to set on the shell, in order.
    pub env: Vec<(String, String)>,
}

impl SshExtras {
    /// The extras of a host. `local_agent` is this device's agent socket
    /// (`None` where there is none: the settings that need it do nothing).
    pub fn from_settings(
        settings: &EffectiveSettings,
        env: &[(String, String)],
        local_agent: Option<PathBuf>,
    ) -> Self {
        SshExtras {
            keepalive_max_misses: settings.keepalive_max_misses.value,
            agent_sign_in: local_agent.clone().filter(|_| settings.use_agent.value),
            forward_agent: local_agent.filter(|_| settings.agent_forwarding.value),
            // A synced record can hold a name an editor would refuse (an
            // import, a backup, another client): such a name is never sent.
            env: env
                .iter()
                .filter(|(name, _)| opnterm_core::forms::valid_env_name(name))
                .cloned()
                .collect(),
        }
    }
}

/// russh's keepalive interval and unanswered-keepalive limit.
pub fn keepalive(secs: u32, misses: u32) -> (Option<Duration>, usize) {
    let max = if misses == 0 {
        DEFAULT_KEEPALIVE_MISSES
    } else {
        misses as usize
    };
    (
        (secs > 0).then(|| Duration::from_secs(u64::from(secs))),
        max,
    )
}

/// The credentials to try, in order: the agent's identities (when asked
/// for and the credential is not itself the agent), then the credential.
pub fn auth_order(auth: SshAuth, agent: Option<&Path>) -> Vec<SshAuth> {
    match (agent, &auth) {
        (Some(socket), a) if !matches!(a, SshAuth::Agent { .. }) => vec![
            SshAuth::Agent {
                socket: socket.to_path_buf(),
            },
            auth,
        ],
        _ => vec![auth],
    }
}

/// What the tab shows once for a variable the server would not set.
pub fn env_refused_notice(name: &str) -> String {
    format!("Server refused environment variable {name}")
}

/// A notice as the line the terminal shows (dim, on its own line).
pub fn notice_line(text: &str) -> Vec<u8> {
    // The text can hold a name from a synced record: no control characters
    // reach the terminal.
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    format!("\x1b[2m[{text}]\x1b[0m\r\n").into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_core::ids::{HostId, WorkspaceId};
    use opnterm_core::inherit::resolve;
    use opnterm_core::model::{
        Host, HostSettings, Inheritable, Protocol, Workspace, WorkspaceKind,
    };
    use opnterm_core::order::OrderKey;

    #[test]
    fn keepalive_options_map() {
        assert_eq!(keepalive(30, 5), (Some(Duration::from_secs(30)), 5));
        assert_eq!(keepalive(0, 3), (None, 3));
        assert_eq!(keepalive(15, 0), (Some(Duration::from_secs(15)), 2));
    }

    fn extras_for(s: HostSettings, agent: Option<&str>) -> SshExtras {
        let ws = Workspace {
            id: WorkspaceId::new(),
            name: "w".into(),
            kind: WorkspaceKind::Local,
            defaults: HostSettings::default(),
        };
        let host = Host {
            id: HostId::new(),
            workspace: ws.id,
            folder: None,
            name: "h".into(),
            protocol: Protocol::Ssh,
            address: "h.example".into(),
            port: None,
            order_key: OrderKey::first(),
            settings: s,
        };
        let eff = resolve(&host, &[], &ws, &[]);
        SshExtras::from_settings(&eff, &host.settings.env, agent.map(PathBuf::from))
    }

    #[test]
    fn a_bad_env_name_is_never_sent_or_printed() {
        let s = HostSettings {
            env: vec![
                ("LANG".into(), "C".into()),
                ("X\x1b]0;pwned\x07".into(), "1".into()),
                ("1BAD".into(), "1".into()),
            ],
            ..HostSettings::default()
        };
        let x = extras_for(s, None);
        assert_eq!(x.env, vec![("LANG".to_string(), "C".to_string())]);
        let line = notice_line(&env_refused_notice("A\x1b[31mB"));
        assert_eq!(
            String::from_utf8(line).unwrap(),
            "\x1b[2m[Server refused environment variable A[31mB]\x1b[0m\r\n"
        );
    }

    #[test]
    fn settings_reach_the_extras() {
        let s = HostSettings {
            keepalive_max_misses: Inheritable::Value(7),
            use_agent: Inheritable::Value(true),
            agent_forwarding: Inheritable::Value(true),
            env: vec![("LANG".into(), "C".into())],
            ..HostSettings::default()
        };
        let x = extras_for(s, Some("/run/agent"));
        assert_eq!(x.keepalive_max_misses, 7);
        assert_eq!(x.agent_sign_in, Some(PathBuf::from("/run/agent")));
        assert_eq!(x.forward_agent, Some(PathBuf::from("/run/agent")));
        assert_eq!(x.env, vec![("LANG".to_string(), "C".to_string())]);
    }

    #[test]
    fn agent_forwarding_requested_only_when_on() {
        let s = HostSettings {
            agent_forwarding: Inheritable::Value(false),
            use_agent: Inheritable::Value(false),
            ..HostSettings::default()
        };
        let x = extras_for(s, Some("/run/agent"));
        assert_eq!(x.forward_agent, None);
        assert_eq!(x.agent_sign_in, None);
        let s = HostSettings {
            agent_forwarding: Inheritable::Value(true),
            ..HostSettings::default()
        };
        // No local agent on this device: nothing to forward.
        assert_eq!(extras_for(s, None).forward_agent, None);
    }

    #[test]
    fn agent_first_then_credential() {
        let pw = || SshAuth::Password(opnterm_core::secret::Secret::from("pw"));
        let order = auth_order(pw(), Some(Path::new("/run/agent")));
        assert!(matches!(order[0], SshAuth::Agent { .. }));
        assert!(matches!(order[1], SshAuth::Password(_)));
        assert_eq!(order.len(), 2);
        // Without the setting, or when the credential is the agent: one step.
        assert_eq!(auth_order(pw(), None).len(), 1);
        let agent = SshAuth::Agent {
            socket: "/a".into(),
        };
        assert_eq!(auth_order(agent, Some(Path::new("/b"))).len(), 1);
    }

    #[test]
    fn env_refused_text() {
        assert_eq!(
            env_refused_notice("LANG"),
            "Server refused environment variable LANG"
        );
    }
}
