// SPDX-License-Identifier: GPL-3.0-or-later
//! Remembers the highlight spans of recently drawn rows, so a frame only
//! runs the regexes for rows whose text changed.

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use crate::layout::StyleSpan;

/// A small LRU of row text → spans. Call `invalidate` when the profile,
/// skin or colours change.
pub struct HighlightCache {
    capacity: usize,
    tick: u64,
    generation: u64,
    entries: HashMap<u64, (u64, Vec<StyleSpan>)>,
    hits: u64,
}

impl HighlightCache {
    pub fn new(capacity: usize) -> HighlightCache {
        HighlightCache {
            capacity: capacity.max(1),
            tick: 0,
            generation: 0,
            entries: HashMap::new(),
            hits: 0,
        }
    }

    fn key(&self, text: &str) -> u64 {
        let mut h = DefaultHasher::new();
        self.generation.hash(&mut h);
        text.hash(&mut h);
        h.finish()
    }

    /// The cached spans for `key_text`, or `f()` (then remembered).
    pub fn get_or_compute(
        &mut self,
        key_text: &str,
        f: impl FnOnce() -> Vec<StyleSpan>,
    ) -> Vec<StyleSpan> {
        self.tick += 1;
        let key = self.key(key_text);
        if let Some(e) = self.entries.get_mut(&key) {
            e.0 = self.tick;
            self.hits += 1;
            return e.1.clone();
        }
        let spans = f();
        if self.entries.len() >= self.capacity
            && let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, (t, _))| *t)
                .map(|(k, _)| *k)
        {
            self.entries.remove(&oldest);
        }
        self.entries.insert(key, (self.tick, spans.clone()));
        spans
    }

    /// Forgets everything.
    pub fn invalidate(&mut self) {
        self.generation += 1;
        self.entries.clear();
    }

    /// Cache hits so far (for tests).
    pub fn hits(&self) -> u64 {
        self.hits
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}
