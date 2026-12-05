// SPDX-License-Identifier: GPL-3.0-or-later
//! The server's sessions key, pinned like an SSH host key.
//!
//! A device pins the key the server publishes when it first signs in (or,
//! for an account signed in before server sessions, the first time it asks
//! about them), and keeps it in the account's vault-encrypted sign-in
//! record. Before handing the server anything, [`seal_for`] checks that the
//! key the server shows now is still that one: a server whose key was
//! swapped gets nothing until the person compares fingerprints and trusts
//! the new key.

use opnterm_proto::server_sessions::{self as ss, Level, SealedBundle, Target};
use uuid::Uuid;

use crate::SyncError;

/// How the key a server shows compares with the pinned one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PinState {
    /// The server has no sessions key (or predates server sessions).
    NoKey,
    /// Nothing pinned yet: pin this one.
    New { key: [u8; 32], fingerprint: String },
    /// The pinned key.
    Matches { fingerprint: String },
    /// Another key than the pinned one.
    Changed {
        pinned: String,
        key: [u8; 32],
        fingerprint: String,
    },
}

/// Why nothing was sealed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyProblem {
    /// The server offers no sessions key.
    NoKey,
    /// No key is pinned yet on this device.
    NotPinned,
    /// The server shows another key than the pinned one.
    Changed { pinned: String, served: String },
    /// The key cannot be used.
    Unusable,
}

impl KeyProblem {
    pub fn user_message(&self) -> String {
        match self {
            Self::NoKey => "This server has no sessions key, so it can\u{2019}t run sessions \
                 for you. Ask its admin."
                .into(),
            Self::NotPinned => "This device has not seen the server\u{2019}s sessions key yet. \
                 Open the workspace\u{2019}s settings (Settings \u{203a} Workspace in the web \
                 page) to check it."
                .into(),
            Self::Changed { pinned, served } => format!(
                "The server\u{2019}s sessions key changed, so nothing was handed to it. It was \
                 {pinned} and is now {served}. If the admin did not change it on purpose, the \
                 server may be compromised. Compare with the admin, then trust the new key in \
                 Settings."
            ),
            Self::Unusable => "The server\u{2019}s sessions key can\u{2019}t be used.".into(),
        }
    }
}

fn key32(served: &[u8]) -> Option<[u8; 32]> {
    served.try_into().ok()
}

/// Compares the key a server shows (`/v1/info` or `/v1/server-sessions`)
/// with the pinned one.
pub fn check(pinned: Option<&[u8; 32]>, served: Option<&[u8]>) -> PinState {
    let Some(served) = served.and_then(key32) else {
        return PinState::NoKey;
    };
    let fingerprint = ss::fingerprint(&served);
    match pinned {
        None => PinState::New {
            key: served,
            fingerprint,
        },
        Some(p) if *p == served => PinState::Matches { fingerprint },
        Some(p) => PinState::Changed {
            pinned: ss::fingerprint(p),
            key: served,
            fingerprint,
        },
    }
}

/// The fingerprint people compare (`SHA256:...`).
pub fn fingerprint(key: &[u8; 32]) -> String {
    ss::fingerprint(key)
}

/// Seals `target` for the server, only when the key it shows is the pinned
/// one. `now` is Unix seconds.
pub fn seal_for(
    pinned: Option<&[u8; 32]>,
    served: Option<&[u8]>,
    user: Uuid,
    host: Uuid,
    level: Level,
    now: i64,
    target: &Target,
) -> Result<SealedBundle, SyncError> {
    let key = match check(pinned, served) {
        PinState::Matches { .. } => *pinned.expect("matches a pinned key"),
        PinState::NoKey => return Err(SyncError::SessionsKey(KeyProblem::NoKey)),
        PinState::New { .. } => return Err(SyncError::SessionsKey(KeyProblem::NotPinned)),
        PinState::Changed {
            pinned,
            fingerprint,
            ..
        } => {
            return Err(SyncError::SessionsKey(KeyProblem::Changed {
                pinned,
                served: fingerprint,
            }));
        }
    };
    ss::seal(&key, user, host, level, now, target)
        .map_err(|_| SyncError::SessionsKey(KeyProblem::Unusable))
}

/// What Settings shows about a server's sessions key and your access.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionsKeyView {
    pub label: &'static str,
    pub note: String,
    /// A key seen for the first time: pin it now.
    pub pin: Option<[u8; 32]>,
    /// The key changed: what "Trust the new key" pins.
    pub trust: Option<[u8; 32]>,
    /// The fingerprint shown in mono (the served one).
    pub fingerprint: Option<String>,
}

/// The sessions-key row, from the pinned key and the server's answer.
pub fn sessions_key_view(
    pinned: Option<&[u8; 32]>,
    status: &opnterm_proto::server_sessions::Status,
) -> SessionsKeyView {
    let access = if !status.per_session && !status.stored {
        "The admin has not turned server sessions on."
    } else if !status.allowed {
        "Server sessions are on, but the admin has not allowed your account."
    } else if status.stored {
        "You may let the server run sessions and keep credentials for hosts you choose."
    } else {
        "You may let the server run sessions for hosts you choose."
    };
    let none = SessionsKeyView {
        label: "Server sessions key",
        note: String::new(),
        pin: None,
        trust: None,
        fingerprint: None,
    };
    match check(pinned, status.key.as_ref().map(|k| k.0.as_slice())) {
        PinState::NoKey => SessionsKeyView {
            label: "Server sessions",
            note: "This server has no sessions key, so it can\u{2019}t run sessions. Your hosts \
                   connect from this computer as always."
                .into(),
            ..none
        },
        PinState::New { key, fingerprint } => SessionsKeyView {
            note: format!(
                "Remembered on this computer now. Compare it with your admin; it should never \
                 change. {access}"
            ),
            pin: Some(key),
            fingerprint: Some(fingerprint),
            ..none
        },
        PinState::Matches { fingerprint } => SessionsKeyView {
            note: format!("The key this computer remembers. {access}"),
            fingerprint: Some(fingerprint),
            ..none
        },
        PinState::Changed {
            pinned,
            key,
            fingerprint,
        } => SessionsKeyView {
            label: "Server sessions key changed",
            note: format!(
                "It was {pinned}. Nothing is handed to the server until you trust the new key. \
                 If the admin did not change it on purpose, the server may be compromised: \
                 compare with the admin first."
            ),
            trust: Some(key),
            fingerprint: Some(fingerprint),
            ..none
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_proto::server_sessions::{Protocol, Secret};

    fn target() -> Target {
        Target {
            protocol: Protocol::Ssh,
            address: "h".into(),
            port: 22,
            username: "u".into(),
            secret: Secret::None,
            known_hosts: vec![],
            jump: None,
            algorithms: vec![],
        }
    }

    #[test]
    fn seals_only_to_the_pinned_key() {
        let sk = ss::generate_secret();
        let pk = ss::public_key(&sk);
        let other = ss::public_key(&ss::generate_secret());
        let seal = |pinned: Option<&[u8; 32]>, served: Option<&[u8]>| {
            seal_for(
                pinned,
                served,
                Uuid::nil(),
                Uuid::nil(),
                Level::PerSession,
                0,
                &target(),
            )
        };
        let b = seal(Some(&pk), Some(&pk)).unwrap();
        assert_eq!(ss::open(&sk, &b).unwrap(), target());
        assert!(matches!(
            seal(Some(&pk), Some(&other)),
            Err(SyncError::SessionsKey(KeyProblem::Changed { .. }))
        ));
        assert_eq!(
            seal(None, Some(&pk)),
            Err(SyncError::SessionsKey(KeyProblem::NotPinned))
        );
        assert_eq!(
            seal(Some(&pk), None),
            Err(SyncError::SessionsKey(KeyProblem::NoKey))
        );
        assert_eq!(
            seal(Some(&pk), Some(&[1, 2, 3])),
            Err(SyncError::SessionsKey(KeyProblem::NoKey))
        );
    }

    #[test]
    fn check_names_both_fingerprints_when_it_changed() {
        let a = ss::public_key(&ss::generate_secret());
        let b = ss::public_key(&ss::generate_secret());
        assert_eq!(check(None, None), PinState::NoKey);
        assert!(matches!(check(None, Some(&a)), PinState::New { key, .. } if key == a));
        assert_eq!(
            check(Some(&a), Some(&a)),
            PinState::Matches {
                fingerprint: fingerprint(&a)
            }
        );
        match check(Some(&a), Some(&b)) {
            PinState::Changed {
                pinned,
                key,
                fingerprint: now,
            } => {
                assert_eq!((pinned, key, now), (fingerprint(&a), b, fingerprint(&b)));
            }
            other => panic!("{other:?}"),
        }
        let msg = KeyProblem::Changed {
            pinned: fingerprint(&a),
            served: fingerprint(&b),
        }
        .user_message();
        assert!(msg.contains(&fingerprint(&a)) && msg.contains(&fingerprint(&b)));
    }

    #[test]
    fn the_settings_row_pins_new_keys_and_offers_trust_for_changed_ones() {
        use opnterm_proto::B64;
        use opnterm_proto::server_sessions::Status;
        let a = ss::public_key(&ss::generate_secret());
        let b = ss::public_key(&ss::generate_secret());
        let st = |key: Option<[u8; 32]>, on: bool, allowed: bool| Status {
            per_session: on,
            stored: false,
            allowed,
            key: key.map(|k| B64(k.to_vec())),
        };
        let v = sessions_key_view(None, &st(None, false, false));
        assert_eq!((v.pin, v.trust, v.fingerprint), (None, None, None));
        let v = sessions_key_view(None, &st(Some(a), true, true));
        assert_eq!(v.pin, Some(a));
        assert!(v.note.contains("You may let the server run sessions"));
        let v = sessions_key_view(Some(&a), &st(Some(a), true, false));
        assert_eq!((v.pin, v.trust), (None, None));
        assert!(v.note.contains("not allowed your account"));
        let v = sessions_key_view(Some(&a), &st(Some(b), true, true));
        assert_eq!((v.pin, v.trust), (None, Some(b)));
        assert_eq!(v.fingerprint, Some(fingerprint(&b)));
        assert!(v.note.contains(&fingerprint(&a)));
    }
}
