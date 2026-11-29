// SPDX-License-Identifier: GPL-3.0-or-later
use crate::ids::{FolderId, HostId};
use crate::model::{Folder, Host, SortMode};
use fractional_index::FractionalIndex;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

/// Lexicographically sortable position key.
///
/// The string is the lowercase hex form of a `FractionalIndex` (two hex digits per
/// byte), which `fractional_index` documents as order-preserving under plain
/// string comparison.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct OrderKey(pub String);

impl OrderKey {
    pub fn first() -> OrderKey {
        OrderKey(FractionalIndex::default().to_string())
    }

    /// A key strictly between `prev` and `next` (either may be absent). If the
    /// bounds are unparseable, equal or out of order, falls back to a key after `prev`
    /// (or before `next`, or the first key).
    pub fn between(prev: Option<&OrderKey>, next: Option<&OrderKey>) -> OrderKey {
        let parse = |k: &OrderKey| FractionalIndex::from_string(&k.0).ok();
        let p = prev.and_then(parse);
        let n = next.and_then(parse);
        let idx = FractionalIndex::new(p.as_ref(), n.as_ref())
            .or_else(|| p.as_ref().map(FractionalIndex::new_after))
            .or_else(|| n.as_ref().map(FractionalIndex::new_before))
            .unwrap_or_default();
        OrderKey(idx.to_string())
    }
}

/// Case-insensitive comparison where runs of ASCII digits compare numerically.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut ai, mut bi) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (ai.peek().copied(), bi.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars<'_>>| {
                    let mut s = String::new();
                    while let Some(&c) = it.peek() {
                        if !c.is_ascii_digit() {
                            break;
                        }
                        s.push(c);
                        it.next();
                    }
                    s
                };
                let (da, db) = (take(&mut ai), take(&mut bi));
                let (ta, tb) = (da.trim_start_matches('0'), db.trim_start_matches('0'));
                let ord = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(x), Some(y)) => {
                let ord = x.to_lowercase().cmp(y.to_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
                ai.next();
                bi.next();
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeRef {
    Folder(FolderId),
    Host(HostId),
}

/// Children of `parent`: folders first, then hosts. `Custom` orders by `order_key`;
/// `Alphabetical` by natural name order, ties broken by `order_key`. Stored keys are
/// never modified.
pub fn sorted_children<'a>(
    folders: &'a [Folder],
    hosts: &'a [Host],
    parent: Option<FolderId>,
    mode: SortMode,
) -> Vec<NodeRef> {
    let mut fs: Vec<&Folder> = folders.iter().filter(|f| f.parent == parent).collect();
    let mut hs: Vec<&Host> = hosts.iter().filter(|h| h.folder == parent).collect();
    match mode {
        SortMode::Custom => {
            fs.sort_by(|a, b| a.order_key.cmp(&b.order_key));
            hs.sort_by(|a, b| a.order_key.cmp(&b.order_key));
        }
        SortMode::Alphabetical => {
            fs.sort_by(|a, b| {
                natural_cmp(&a.name, &b.name).then_with(|| a.order_key.cmp(&b.order_key))
            });
            hs.sort_by(|a, b| {
                natural_cmp(&a.name, &b.name).then_with(|| a.order_key.cmp(&b.order_key))
            });
        }
    }
    fs.into_iter()
        .map(|f| NodeRef::Folder(f.id))
        .chain(hs.into_iter().map(|h| NodeRef::Host(h.id)))
        .collect()
}
