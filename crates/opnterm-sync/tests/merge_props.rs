// SPDX-License-Identifier: GPL-3.0-or-later
//! Properties of the three-way merge.
use opnterm_core::json::overlay;
use opnterm_sync::{Envelope, Merged, merge};
use proptest::prelude::*;
use serde_json::{Map, Value, json};
use uuid::Uuid;

const KINDS: [&str; 4] = ["host", "folder", "credential", "snippet"];
const KEYS: [&str; 6] = ["name", "address", "settings", "kind", "port", "order_key"];

fn leaf() -> impl Strategy<Value = Value> {
    prop_oneof![
        any::<bool>().prop_map(Value::from),
        (0u32..100).prop_map(Value::from),
        "[a-z]{0,4}".prop_map(Value::from),
        Just(Value::Null),
        prop::collection::vec((0u32..5).prop_map(Value::from), 0..3).prop_map(Value::from),
        (0u32..9).prop_map(|v| json!({ "Value": v })),
    ]
}

fn value() -> impl Strategy<Value = Value> {
    leaf().prop_recursive(2, 16, 4, |inner| {
        prop::collection::btree_map(prop::sample::select(KEYS.to_vec()), inner, 0..4)
            .prop_map(|m| Value::Object(m.into_iter().map(|(k, v)| (k.to_string(), v)).collect()))
    })
}

fn object() -> impl Strategy<Value = Map<String, Value>> {
    prop::collection::btree_map(prop::sample::select(KEYS.to_vec()), value(), 0..5)
        .prop_map(|m| m.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn env(kind: &str, t: i64, payload: Map<String, Value>) -> Envelope {
    Envelope {
        workspace: Uuid::nil(),
        kind: kind.into(),
        format: 1,
        deleted: false,
        updated_at_ms: t,
        payload: Some(Value::Object(payload)),
    }
}

/// `base` with some values replaced and some keys added (never removed,
/// at any depth: an app always writes every field it knows and keeps the
/// ones it does not).
fn edited(base: Map<String, Value>) -> impl Strategy<Value = Map<String, Value>> {
    let n = base.len();
    (
        Just(base),
        prop::collection::vec(prop::option::of(value()), n),
        object(),
    )
        .prop_map(|(mut base, changes, extra)| {
            for ((_, v), c) in base.iter_mut().zip(changes) {
                if let Some(c) = c {
                    // As an app writes it: nested keys it does not know stay.
                    *v = overlay(v, c);
                }
            }
            for (k, v) in extra {
                base.entry(k).or_insert(v);
            }
            base
        })
}

proptest! {
    #[test]
    fn merge_with_itself_is_identity(
        kind in prop::sample::select(KINDS.to_vec()),
        (base, x) in object().prop_flat_map(|b| (Just(b.clone()), edited(b))),
        t in 0i64..1000,
    ) {
        let b = env(kind, 0, base);
        let e = env(kind, t, x);
        prop_assert_eq!(merge(Some(&b), &e, &e), Merged::Clean(e.clone()));
        prop_assert_eq!(merge(Some(&e), &e, &e), Merged::Clean(e.clone()));
        prop_assert_eq!(merge(None, &e, &e), Merged::Clean(e.clone()));
    }

    #[test]
    fn merge_is_clean_when_only_one_side_changed(
        kind in prop::sample::select(KINDS.to_vec()),
        (base, changed) in object().prop_flat_map(|b| (Just(b.clone()), edited(b))),
        t in 1i64..1000,
    ) {
        let b = env(kind, 0, base);
        let c = env(kind, t, changed);
        // Changed on the server only, or here only: that side, cleanly.
        prop_assert_eq!(merge(Some(&b), &b, &c), Merged::Clean(c.clone()));
        prop_assert_eq!(merge(Some(&b), &c, &b), Merged::Clean(c.clone()));
    }

    #[test]
    fn merge_keeps_every_key(
        kind in prop::sample::select(KINDS.to_vec()),
        base in object(),
        l in object(),
        r in object(),
        tl in 0i64..10,
        tr in 0i64..10,
    ) {
        let m = merge(Some(&env(kind, 0, base.clone())), &env(kind, tl, l.clone()), &env(kind, tr, r.clone()));
        let out = m.result().payload.as_ref().unwrap().as_object().unwrap().clone();
        for k in base.keys().chain(l.keys()).chain(r.keys()) {
            prop_assert!(out.contains_key(k), "lost key {}", k);
        }
    }
}
