// SPDX-License-Identifier: GPL-3.0-or-later
//! Three-way merge of a record changed on this device and on the server
//! since the version both last agreed on (the base).
//!
//! Rules:
//! - payload objects merge key by key, recursing into plain objects;
//!   arrays, scalars, enum variants and a few explicit fields are taken
//!   whole from one side (so a private key is never paired with the other
//!   side's passphrase);
//! - a key changed on one side takes that side; changed the same way on
//!   both, that value;
//! - changed differently on both: the side with the later `updated_at_ms`
//!   wins (ties: the server's), and the result is a [`Merged::Clash`] that
//!   keeps the losing side whole;
//! - a key missing on one side means that side's app does not know the
//!   field: unchanged, never deleted;
//! - an edit beats a delete; delete vs delete is a delete;
//! - different kinds for one id: the server's copy, as a clash.

use opnterm_core::json::plain_object;
use opnterm_core::sync_store::ConflictReason;
use serde_json::{Map, Value};

use crate::envelope::Envelope;

#[derive(Clone, Debug, PartialEq)]
pub enum Merged {
    Clean(Envelope),
    Clash {
        winner: Envelope,
        /// The losing side, whole.
        loser: Envelope,
        reason: ConflictReason,
        /// Whether the loser is this device's copy (else the server's).
        local_lost: bool,
    },
}

impl Merged {
    /// The envelope to keep.
    pub fn result(&self) -> &Envelope {
        match self {
            Self::Clean(e) => e,
            Self::Clash { winner, .. } => winner,
        }
    }
}

/// Fields taken whole even though they are objects (`path`: the keys from
/// the payload's top).
fn atomic_path(kind: &str, path: &[String]) -> bool {
    const SETTINGS: [&str; 7] = [
        "credential",
        "jump_host",
        "forwards",
        "remote_forwards",
        "forwards_off",
        "remote_forwards_off",
        "network",
    ];
    let settings_field = |rest: &[String]| rest.len() == 1 && SETTINGS.contains(&rest[0].as_str());
    match kind {
        "credential" => path.len() == 1 && path[0] == "kind",
        "host" => path.len() == 2 && path[0] == "settings" && settings_field(&path[1..]),
        "folder" => path.len() == 2 && path[0] == "defaults" && settings_field(&path[1..]),
        // Its own, and those for one device type (`kinds`, by type).
        "workspace_defaults" => {
            settings_field(path)
                || (path.len() == 3 && path[0] == "kinds" && settings_field(&path[2..]))
        }
        // A peer's key, endpoint and allowed addresses belong together: two
        // devices' edits are never mixed into a peer neither of them set.
        "network" => path.len() == 1 && path[0] == "peer",
        _ => false,
    }
}

/// Lists stored as an on key and an off key; see `merge_maps`.
const LIST_PAIRS: [(&str, &str); 2] = [
    ("forwards", "forwards_off"),
    ("remote_forwards", "remote_forwards_off"),
];

/// Whether `key` under `path` is the on key of a [`LIST_PAIRS`] pair in a
/// settings object.
fn is_list_pair(kind: &str, path: &[String], key: &str) -> bool {
    let mut p = path.to_vec();
    p.push(key.to_string());
    atomic_path(kind, &p)
}

struct Ctx<'a> {
    kind: &'a str,
    local_wins: bool,
    clash: bool,
}

fn merge_value(
    cx: &mut Ctx<'_>,
    path: &mut Vec<String>,
    base: Option<&Value>,
    local: Option<&Value>,
    remote: Option<&Value>,
) -> Option<Value> {
    // A key missing on a side: that side did not change it.
    let local = local.or(base);
    let remote = remote.or(base);
    // Plain objects always merge key by key, so a key one side lacks is
    // kept even when that side matches the base everywhere else.
    if let (Some(l), Some(r)) = (local.and_then(plain_object), remote.and_then(plain_object))
        && !atomic_path(cx.kind, path)
    {
        let empty = Map::new();
        let b = base.and_then(plain_object).unwrap_or(&empty);
        return Some(Value::Object(merge_maps(cx, path, b, l, r)));
    }
    if local == remote {
        return local.cloned();
    }
    if local == base {
        return remote.cloned();
    }
    if remote == base {
        return local.cloned();
    }
    cx.clash = true;
    if cx.local_wins {
        local.cloned()
    } else {
        remote.cloned()
    }
}

fn merge_maps(
    cx: &mut Ctx<'_>,
    path: &mut Vec<String>,
    base: &Map<String, Value>,
    local: &Map<String, Value>,
    remote: &Map<String, Value>,
) -> Map<String, Value> {
    let mut keys: Vec<&String> = local.keys().collect();
    keys.extend(remote.keys().filter(|k| !local.contains_key(*k)));
    keys.extend(
        base.keys()
            .filter(|k| !local.contains_key(*k) && !remote.contains_key(*k)),
    );
    // An on/off pair is one list stored under two keys: when it changed on
    // both sides, it comes whole from the winning side.
    let mut pairs: Map<String, Value> = Map::new();
    for (a, b) in LIST_PAIRS {
        if !is_list_pair(cx.kind, path, a) {
            continue;
        }
        let side = |m: &Map<String, Value>| {
            [a, b].map(|k| m.get(k).or(base.get(k)).cloned().unwrap_or(Value::Null))
        };
        let (bs, ls, rs) = (side(base), side(local), side(remote));
        if ls != bs && rs != bs && ls != rs {
            cx.clash = true;
            let win = if cx.local_wins { ls } else { rs };
            for (k, v) in [a, b].into_iter().zip(win) {
                pairs.insert(k.to_string(), v);
            }
        }
    }
    let mut out = Map::new();
    for k in keys {
        if let Some(v) = pairs.get(k) {
            out.insert(k.clone(), v.clone());
            continue;
        }
        path.push(k.clone());
        let v = merge_value(cx, path, base.get(k), local.get(k), remote.get(k));
        path.pop();
        if let Some(v) = v {
            out.insert(k.clone(), v);
        }
    }
    out
}

fn changed_from(base: Option<&Envelope>, e: &Envelope) -> bool {
    base.is_none_or(|b| b.deleted != e.deleted || b.payload != e.payload || b.kind != e.kind)
}

/// Merges `local` and `remote`, both changed since `base` (`None`: both
/// sides created the same id; treated as an empty base).
pub fn merge(base: Option<&Envelope>, local: &Envelope, remote: &Envelope) -> Merged {
    if local.kind != remote.kind {
        return Merged::Clash {
            winner: remote.clone(),
            loser: local.clone(),
            reason: ConflictReason::BothEdited,
            local_lost: true,
        };
    }
    match (local.deleted, remote.deleted) {
        (true, true) => Merged::Clean(Envelope {
            updated_at_ms: local.updated_at_ms.max(remote.updated_at_ms),
            ..remote.clone()
        }),
        // Deleted here: kept deleted unless the server's copy was edited
        // (an edit beats a delete; nothing of this device's is lost).
        (true, false) => {
            if changed_from(base, remote) {
                Merged::Clean(remote.clone())
            } else {
                Merged::Clean(local.clone())
            }
        }
        // Deleted elsewhere: an edit made here survives, with a notice.
        (false, true) => {
            if changed_from(base, local) {
                Merged::Clash {
                    winner: local.clone(),
                    loser: remote.clone(),
                    reason: ConflictReason::DeletedElsewhere,
                    local_lost: false,
                }
            } else {
                Merged::Clean(remote.clone())
            }
        }
        (false, false) => {
            let base_payload = base
                .filter(|b| !b.deleted && b.kind == local.kind)
                .and_then(|b| b.payload.as_ref());
            let mut cx = Ctx {
                kind: &local.kind,
                local_wins: local.updated_at_ms > remote.updated_at_ms,
                clash: false,
            };
            let empty = Value::Object(Map::new());
            let payload = merge_value(
                &mut cx,
                &mut Vec::new(),
                Some(base_payload.unwrap_or(&empty)),
                local.payload.as_ref(),
                remote.payload.as_ref(),
            );
            let merged = Envelope {
                workspace: remote.workspace,
                kind: remote.kind.clone(),
                format: local.format.max(remote.format),
                deleted: false,
                updated_at_ms: local.updated_at_ms.max(remote.updated_at_ms),
                payload,
            };
            if cx.clash {
                let (loser, local_lost) = if cx.local_wins {
                    (remote.clone(), false)
                } else {
                    (local.clone(), true)
                };
                Merged::Clash {
                    winner: merged,
                    loser,
                    reason: ConflictReason::BothEdited,
                    local_lost,
                }
            } else {
                Merged::Clean(merged)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use uuid::Uuid;

    fn env(kind: &str, t: i64, payload: Value) -> Envelope {
        Envelope {
            workspace: Uuid::nil(),
            kind: kind.into(),
            format: 1,
            deleted: false,
            updated_at_ms: t,
            payload: Some(payload),
        }
    }

    fn tomb(kind: &str, t: i64) -> Envelope {
        Envelope {
            deleted: true,
            payload: None,
            ..env(kind, t, Value::Null)
        }
    }

    fn payload(m: &Merged) -> &Value {
        m.result().payload.as_ref().unwrap()
    }

    #[test]
    fn merge_disjoint_fields_clean() {
        let b = env(
            "host",
            1,
            json!({"name": "r", "address": "1.1.1.1", "port": 22}),
        );
        let l = env(
            "host",
            2,
            json!({"name": "router", "address": "1.1.1.1", "port": 22}),
        );
        let r = env(
            "host",
            3,
            json!({"name": "r", "address": "2.2.2.2", "port": 22}),
        );
        let m = merge(Some(&b), &l, &r);
        assert!(matches!(m, Merged::Clean(_)));
        assert_eq!(
            payload(&m),
            &json!({"name": "router", "address": "2.2.2.2", "port": 22})
        );
        assert_eq!(m.result().updated_at_ms, 3);
    }

    #[test]
    fn merge_same_field_later_wins_with_clash() {
        let b = env("host", 1, json!({"name": "r", "port": 22}));
        let l = env("host", 5, json!({"name": "local", "port": 22}));
        let r = env("host", 3, json!({"name": "remote", "port": 2222}));
        match merge(Some(&b), &l, &r) {
            Merged::Clash {
                winner,
                loser,
                reason,
                local_lost,
            } => {
                assert_eq!(winner.payload, Some(json!({"name": "local", "port": 2222})));
                assert_eq!(loser, r);
                assert_eq!(reason, ConflictReason::BothEdited);
                assert!(!local_lost);
            }
            m => panic!("{m:?}"),
        }
        // Remote later (and ties) win.
        let l = env("host", 3, json!({"name": "local", "port": 22}));
        let m = merge(Some(&b), &l, &r);
        assert_eq!(payload(&m)["name"], "remote");
        assert!(matches!(
            m,
            Merged::Clash {
                local_lost: true,
                ..
            }
        ));
        // Same change on both sides: no clash.
        let l2 = env("host", 9, json!({"name": "remote", "port": 2222}));
        assert!(matches!(merge(Some(&b), &l2, &r), Merged::Clean(_)));
    }

    #[test]
    fn merge_nested_objects() {
        let b = env(
            "host",
            1,
            json!({"settings": {"keepalive_secs": {"Value": 30}, "start_tunnels": false}}),
        );
        let l = env(
            "host",
            2,
            json!({"settings": {"keepalive_secs": {"Value": 60}, "start_tunnels": false}}),
        );
        let r = env(
            "host",
            3,
            json!({"settings": {"keepalive_secs": {"Value": 30}, "start_tunnels": true}}),
        );
        let m = merge(Some(&b), &l, &r);
        assert!(matches!(m, Merged::Clean(_)));
        assert_eq!(
            payload(&m),
            &json!({"settings": {"keepalive_secs": {"Value": 60}, "start_tunnels": true}})
        );
    }

    #[test]
    fn merge_arrays_atomic() {
        let b = env("host", 1, json!({"tags": [1, 2]}));
        let l = env("host", 2, json!({"tags": [1, 2, 3]}));
        let r = env("host", 3, json!({"tags": [0, 1, 2]}));
        let m = merge(Some(&b), &l, &r);
        assert_eq!(payload(&m)["tags"], json!([0, 1, 2]));
        assert!(matches!(m, Merged::Clash { .. }));
    }

    #[test]
    fn enum_variants_are_atomic() {
        let b = env("host", 1, json!({"x": {"Value": {"a": 1, "b": 1}}}));
        let l = env("host", 2, json!({"x": {"Value": {"a": 2, "b": 1}}}));
        let r = env("host", 3, json!({"x": {"Value": {"a": 1, "b": 2}}}));
        let m = merge(Some(&b), &l, &r);
        assert_eq!(payload(&m)["x"], json!({"Value": {"a": 1, "b": 2}}));
        assert!(matches!(m, Merged::Clash { .. }));
    }

    #[test]
    fn credential_kind_is_atomic() {
        let kind = |k: Value| env("credential", 1, json!({"name": "c", "kind": k}));
        let b = kind(json!({"Key": {"private_key": "K1", "passphrase": "P1"}}));
        let mut l = kind(json!({"Key": {"private_key": "K2", "passphrase": "P1"}}));
        l.updated_at_ms = 5;
        let mut r = kind(json!({"Key": {"private_key": "K1", "passphrase": "P2"}}));
        r.updated_at_ms = 3;
        let m = merge(Some(&b), &l, &r);
        // Never K2 with P2.
        assert_eq!(
            payload(&m)["kind"],
            json!({"Key": {"private_key": "K2", "passphrase": "P1"}})
        );
        // Even a plain object at that path is taken whole.
        let b = kind(json!({"a": 1, "b": 1}));
        let mut l = kind(json!({"a": 2, "b": 1}));
        l.updated_at_ms = 2;
        let mut r = kind(json!({"a": 1, "b": 2}));
        r.updated_at_ms = 3;
        assert_eq!(
            payload(&merge(Some(&b), &l, &r))["kind"],
            json!({"a": 1, "b": 2})
        );
        // Name and username still merge field by field.
        let b = env("credential", 1, json!({"name": "c", "username": "u"}));
        let l = env("credential", 2, json!({"name": "c2", "username": "u"}));
        let r = env("credential", 3, json!({"name": "c", "username": "u2"}));
        let m = merge(Some(&b), &l, &r);
        assert!(matches!(m, Merged::Clean(_)));
        assert_eq!(payload(&m), &json!({"name": "c2", "username": "u2"}));
    }

    #[test]
    fn network_peer_is_atomic() {
        let peer = |key: &str, endpoint: &str| json!({"public_key": key, "endpoint": endpoint});
        let b = env(
            "network",
            1,
            json!({"name": "Home", "peer": peer("k1", "a:1")}),
        );
        // One device moved the endpoint, the other set up a new peer.
        let l = env(
            "network",
            2,
            json!({"name": "Home", "peer": peer("k1", "b:1")}),
        );
        let r = env(
            "network",
            3,
            json!({"name": "Home", "peer": peer("k2", "c:1")}),
        );
        let m = merge(Some(&b), &l, &r);
        assert!(matches!(m, Merged::Clash { .. }));
        // One side's peer whole, never "k2" with "b:1".
        assert_eq!(payload(&m)["peer"], peer("k2", "c:1"));
        // The name still merges on its own.
        let l = env(
            "network",
            2,
            json!({"name": "House", "peer": peer("k1", "a:1")}),
        );
        let m = merge(Some(&b), &l, &r);
        assert!(matches!(m, Merged::Clean(_)));
        assert_eq!(
            payload(&m),
            &json!({"name": "House", "peer": peer("k2", "c:1")})
        );
    }

    #[test]
    fn ignore_mounts_survives_a_device_that_lacks_it() {
        // An older device never wrote the key: the other side's list is
        // kept, never deleted, and two lists changed apart are a clash.
        let list = |v: &[&str]| json!({"settings": {"ignore_mounts": {"Value": v}}});
        let b = env("host", 1, json!({"settings": {"scrollback": {"Value": 1}}}));
        let l = env("host", 2, json!({"settings": {"scrollback": {"Value": 2}}}));
        let r = env("host", 3, list(&["/rom"]));
        let m = merge(Some(&b), &l, &r);
        assert!(matches!(m, Merged::Clean(_)));
        assert_eq!(
            payload(&m)["settings"]["ignore_mounts"],
            json!({"Value": ["/rom"]})
        );
        assert_eq!(payload(&m)["settings"]["scrollback"], json!({"Value": 2}));
    }

    #[test]
    fn merge_keeps_new_fields() {
        // An older device's record lacks the host editor's keys: the newer
        // device's values stay, inheritable ones and host-only lists alike.
        let newer = json!({"settings": {
            "keepalive_max_misses": {"Value": 5},
            "on_drop": {"Value": "reconnect"},
            "startup_snippet": {"Value": null},
            "env": [["A", "1"]],
            "quick_actions": [{"label": "l", "command": "c"}],
            "watch_paths": ["/srv"],
            "scrollback": {"Value": 1}
        }});
        let b = env("host", 1, json!({"settings": {"scrollback": {"Value": 1}}}));
        let l = env("host", 2, json!({"settings": {"scrollback": {"Value": 2}}}));
        let r = env("host", 3, newer.clone());
        let m = merge(Some(&b), &l, &r);
        assert!(matches!(m, Merged::Clean(_)));
        for key in [
            "keepalive_max_misses",
            "on_drop",
            "startup_snippet",
            "env",
            "quick_actions",
            "watch_paths",
        ] {
            assert_eq!(
                payload(&m)["settings"][key],
                newer["settings"][key],
                "{key}"
            );
        }
        assert_eq!(payload(&m)["settings"]["scrollback"], json!({"Value": 2}));
    }

    #[test]
    fn a_save_from_a_0_5_client_keeps_forwards_off() {
        // The newer device switched a forward off (stored under
        // `forwards_off`). A 0.5 device, which has no such key, saves the
        // host (a rename): the forward stays off.
        let off = json!([{"kind": "Socks", "local_port": 1080, "allow_others": false}]);
        let b = env(
            "host",
            1,
            json!({"name": "a", "settings": {"forwards": [], "forwards_off": off}}),
        );
        let l = env(
            "host",
            2,
            json!({"name": "b", "settings": {"forwards": []}}),
        );
        let r = env(
            "host",
            3,
            json!({"name": "a", "settings": {"forwards": [], "forwards_off": off}}),
        );
        let m = merge(Some(&b), &l, &r);
        assert!(matches!(m, Merged::Clean(_)));
        assert_eq!(payload(&m)["name"], json!("b"));
        assert_eq!(payload(&m)["settings"]["forwards_off"], off);
        assert_eq!(payload(&m)["settings"]["forwards"], json!([]));
    }

    fn host_with(t: i64, forwards: Value, off: Value) -> Envelope {
        env(
            "host",
            t,
            json!({"name": "a", "settings": {"forwards": forwards, "forwards_off": off}}),
        )
    }

    #[test]
    fn forwards_and_their_off_list_merge_as_one_no_loss() {
        let (y, z, w) = (
            json!({"kind": "Socks", "local_port": 1}),
            json!({"kind": "Socks", "local_port": 2}),
            json!({"kind": "Socks", "local_port": 3}),
        );
        // Base: Z is off. A switches Z on; B (later) adds W.
        let b = host_with(1, json!([y]), json!([z]));
        let a = host_with(2, json!([y, z]), json!([]));
        let later = host_with(3, json!([y, w]), json!([z]));
        let m = merge(Some(&b), &a, &later);
        assert!(matches!(m, Merged::Clash { .. }));
        let s = &payload(&m)["settings"];
        assert_eq!(s["forwards"], json!([y, w]));
        assert_eq!(s["forwards_off"], json!([z]));
    }

    #[test]
    fn forwards_and_their_off_list_merge_as_one_no_duplicate() {
        let (x, y, y2) = (
            json!({"kind": "Socks", "local_port": 1}),
            json!({"kind": "Socks", "local_port": 2}),
            json!({"kind": "Socks", "local_port": 22}),
        );
        // Base: X and Y on. A switches X off; B (later) edits Y.
        let b = host_with(1, json!([x, y]), json!([]));
        let a = host_with(2, json!([y]), json!([x]));
        let later = host_with(3, json!([x, y2]), json!([]));
        let m = merge(Some(&b), &a, &later);
        let s = &payload(&m)["settings"];
        assert_eq!(s["forwards"], json!([x, y2]));
        assert_eq!(s["forwards_off"], json!([]));
        // The same with the later side being the local one.
        let m = merge(Some(&b), &later, &a);
        let s = &payload(&m)["settings"];
        assert_eq!(s["forwards"], json!([x, y2]));
        assert_eq!(s["forwards_off"], json!([]));
    }

    #[test]
    fn settings_credential_and_forwards_are_atomic() {
        for (kind, wrap) in [("host", "settings"), ("folder", "defaults")] {
            let p = |v: Value| json!({ wrap: {"forwards": {"o": v}} });
            let b = env(kind, 1, p(json!({"a": 1, "b": 1})));
            let l = env(kind, 2, p(json!({"a": 2, "b": 1})));
            let r = env(kind, 3, p(json!({"a": 1, "b": 2})));
            let m = merge(Some(&b), &l, &r);
            assert!(
                matches!(m, Merged::Clash { .. }),
                "forwards are taken whole"
            );
            assert_eq!(
                payload(&m)[wrap]["forwards"],
                json!({"o": {"a": 1, "b": 2}})
            );
            let p = |v: Value| json!({ wrap: {"jump_host": v} });
            let b = env(kind, 1, p(json!({"a": 1, "b": 1})));
            let l = env(kind, 2, p(json!({"a": 2, "b": 1})));
            let r = env(kind, 3, p(json!({"a": 1, "b": 2})));
            let m = merge(Some(&b), &l, &r);
            assert!(matches!(m, Merged::Clash { .. }), "{kind}");
            assert_eq!(payload(&m)[wrap]["jump_host"], json!({"a": 1, "b": 2}));
            let p = |v: Value| json!({ wrap: {"network": v} });
            let b = env(kind, 1, p(json!({"a": 1, "b": 1})));
            let l = env(kind, 2, p(json!({"a": 2, "b": 1})));
            let r = env(kind, 3, p(json!({"a": 1, "b": 2})));
            let m = merge(Some(&b), &l, &r);
            assert!(matches!(m, Merged::Clash { .. }), "{kind}");
            assert_eq!(payload(&m)[wrap]["network"], json!({"a": 1, "b": 2}));
        }
        let b = env(
            "workspace_defaults",
            1,
            json!({"credential": {"a": 1, "b": 1}}),
        );
        let l = env(
            "workspace_defaults",
            2,
            json!({"credential": {"a": 2, "b": 1}}),
        );
        let r = env(
            "workspace_defaults",
            3,
            json!({"credential": {"a": 1, "b": 2}}),
        );
        assert!(matches!(merge(Some(&b), &l, &r), Merged::Clash { .. }));
        // The defaults for one device type: a credential is taken whole
        // there too, and two types changed at once both stand.
        let p = |v: Value| json!({ "kinds": v });
        let k = "workspace_defaults";
        let b = env(k, 1, p(json!({"linux": {"credential": {"a": 1, "b": 1}}})));
        let l = env(k, 2, p(json!({"linux": {"credential": {"a": 2, "b": 1}}})));
        let r = env(k, 3, p(json!({"linux": {"credential": {"a": 1, "b": 2}}})));
        assert!(matches!(merge(Some(&b), &l, &r), Merged::Clash { .. }));
        let b = env(k, 1, p(json!({"linux": {"tmux": 1}, "junos": {"tmux": 1}})));
        let l = env(k, 2, p(json!({"linux": {"tmux": 2}, "junos": {"tmux": 1}})));
        let r = env(k, 3, p(json!({"linux": {"tmux": 1}, "junos": {"tmux": 3}})));
        let m = merge(Some(&b), &l, &r);
        assert!(matches!(m, Merged::Clean(_)));
        assert_eq!(
            payload(&m),
            &p(json!({"linux": {"tmux": 2}, "junos": {"tmux": 3}}))
        );
    }

    #[test]
    fn missing_key_is_not_a_delete() {
        // An older app's copy lacks "proxy_command": unchanged, not removed.
        let b = env("host", 1, json!({"name": "a", "proxy_command": "nc %h %p"}));
        let l = env("host", 2, json!({"name": "b"}));
        let r = env("host", 3, json!({"name": "a", "proxy_command": "nc %h %p"}));
        let m = merge(Some(&b), &l, &r);
        assert_eq!(
            payload(&m),
            &json!({"name": "b", "proxy_command": "nc %h %p"})
        );
        // The newer side changed it: that change stands.
        let r = env(
            "host",
            3,
            json!({"name": "a", "proxy_command": "ssh -W %h:%p j"}),
        );
        let m = merge(Some(&b), &l, &r);
        assert!(matches!(m, Merged::Clean(_)));
        assert_eq!(payload(&m)["proxy_command"], "ssh -W %h:%p j");
        // A key added on one side is kept.
        let r = env(
            "host",
            3,
            json!({"name": "a", "proxy_command": "nc %h %p", "new": 1}),
        );
        assert_eq!(payload(&merge(Some(&b), &l, &r))["new"], 1);
    }

    #[test]
    fn edit_beats_delete() {
        let b = env("host", 1, json!({"name": "a"}));
        let edited = env("host", 2, json!({"name": "b"}));
        // Deleted elsewhere, edited here: the edit stays, with a notice.
        match merge(Some(&b), &edited, &tomb("host", 9)) {
            Merged::Clash {
                winner,
                reason,
                local_lost,
                ..
            } => {
                assert_eq!(winner, edited);
                assert_eq!(reason, ConflictReason::DeletedElsewhere);
                assert!(!local_lost);
            }
            m => panic!("{m:?}"),
        }
        // Deleted here, edited elsewhere: the edit comes back, no notice.
        assert_eq!(
            merge(Some(&b), &tomb("host", 9), &edited),
            Merged::Clean(edited.clone())
        );
        // Deleted here, untouched elsewhere: stays deleted.
        let mut same = b.clone();
        same.updated_at_ms = 1;
        assert_eq!(
            merge(Some(&b), &tomb("host", 9), &same),
            Merged::Clean(tomb("host", 9))
        );
        // Both deleted.
        assert!(
            merge(Some(&b), &tomb("host", 2), &tomb("host", 3))
                .result()
                .deleted
        );
    }

    #[test]
    fn no_base_treats_both_as_new() {
        let l = env("host", 2, json!({"name": "a", "x": 1}));
        let r = env("host", 3, json!({"name": "b", "y": 2}));
        let m = merge(None, &l, &r);
        assert_eq!(payload(&m), &json!({"name": "b", "x": 1, "y": 2}));
        assert!(matches!(m, Merged::Clash { .. }));
    }

    #[test]
    fn kinds_differ_keeps_remote() {
        let l = env("host", 9, json!({"name": "a"}));
        let r = env("folder", 1, json!({"name": "a"}));
        assert!(matches!(
            merge(None, &l, &r),
            Merged::Clash { ref winner, local_lost: true, .. } if *winner == r
        ));
    }
}
