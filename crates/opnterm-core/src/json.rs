// SPDX-License-Identifier: GPL-3.0-or-later
//! JSON rules shared by local saves and sync merges.
//!
//! Records are stored as JSON. A field an older app does not know must
//! survive that app's edits, so a save lays the model's keys over the JSON
//! already stored ([`overlay`]) instead of replacing it.

use serde_json::{Map, Value};

/// Whether `v` encodes a Rust enum variant with data (serde's externally
/// tagged form: an object with exactly one key, starting with an uppercase
/// letter, e.g. `{"Value": 22}`). Such a value is always taken whole.
pub fn is_enum_variant(v: &Value) -> bool {
    match v {
        Value::Object(m) if m.len() == 1 => m
            .keys()
            .next()
            .and_then(|k| k.chars().next())
            .is_some_and(char::is_uppercase),
        _ => false,
    }
}

/// An object whose keys merge one by one (not an enum variant).
pub fn plain_object(v: &Value) -> Option<&Map<String, Value>> {
    match v {
        Value::Object(m) if !is_enum_variant(v) => Some(m),
        _ => None,
    }
}

/// `new` laid over `old`: every key of `new` wins; keys only `old` has
/// (fields this app does not know) are kept. Plain objects on both sides
/// are combined key by key; anything else (arrays, scalars, enum variants)
/// is taken whole from `new`.
pub fn overlay(old: &Value, new: Value) -> Value {
    match (plain_object(old), new) {
        (Some(o), Value::Object(mut n)) if !is_enum_variant(&Value::Object(n.clone())) => {
            for (k, ov) in o {
                match n.remove(k) {
                    Some(nv) => {
                        let merged = overlay(ov, nv);
                        n.insert(k.clone(), merged);
                    }
                    None => {
                        n.insert(k.clone(), ov.clone());
                    }
                }
            }
            Value::Object(n)
        }
        (_, new) => new,
    }
}

/// Overwrites every string in `v` (and its keys' values) with zeros, then
/// drops it: for a `Value` that held secrets (a decrypted export or backup
/// on its way to or from the model).
pub fn wipe(mut v: Value) {
    fn go(v: &mut Value) {
        match v {
            Value::String(s) => zeroize::Zeroize::zeroize(s),
            Value::Array(a) => a.iter_mut().for_each(go),
            Value::Object(m) => m.values_mut().for_each(go),
            _ => {}
        }
    }
    go(&mut v);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn enum_variants() {
        assert!(is_enum_variant(&json!({"Value": 1})));
        assert!(is_enum_variant(&json!({"VaultKey": {"a": 1}})));
        assert!(!is_enum_variant(&json!({"value": 1})));
        assert!(!is_enum_variant(&json!({"A": 1, "B": 2})));
        assert!(!is_enum_variant(&json!("Inherit")));
    }

    #[test]
    fn overlay_keeps_unknown_keys_at_every_level() {
        let old = json!({"name": "a", "future": 1, "settings": {"x": 1, "later": true}});
        let new = json!({"name": "b", "settings": {"x": 2}});
        assert_eq!(
            overlay(&old, new),
            json!({"name": "b", "future": 1, "settings": {"x": 2, "later": true}})
        );
    }

    #[test]
    fn overlay_takes_enum_variants_and_arrays_whole() {
        let old = json!({"c": {"Own": {"id": 1, "secret": "s"}}, "l": [1, 2]});
        let new = json!({"c": {"Shared": 7}, "l": [3]});
        assert_eq!(overlay(&old, new.clone()), new);
        let old = json!({"c": {"Own": {"id": 1, "extra": 2}}});
        let new = json!({"c": {"Own": {"id": 3}}});
        assert_eq!(overlay(&old, new.clone()), new);
    }

    #[test]
    fn wipe_walks_every_kind_of_value() {
        let v = serde_json::json!({"a": ["secret", {"b": "key"}], "n": 1});
        // Only checks it walks every kind of value without panicking: the
        // zeroing itself is the zeroize crate's.
        wipe(v);
    }
}
