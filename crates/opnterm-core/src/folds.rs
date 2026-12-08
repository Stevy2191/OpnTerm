// SPDX-License-Identifier: GPL-3.0-or-later
//! Which groups of a list are collapsed (#100): the Dashboard's groups on
//! the desktop and on the web page.
//!
//! Groups start open or collapsed. Each way keeps its own list of the
//! groups the user changed from it, so switching how groups start and back
//! loses nothing: `collapsed` holds the groups closed while groups start
//! open, `expanded` the groups opened while they start collapsed.

/// Groups remembered at most in each list.
pub const MAX_FOLDS: usize = 500;
/// The longest key kept.
pub const MAX_FOLD_KEY: usize = 64;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Folds {
    /// New groups start collapsed.
    pub start_collapsed: bool,
    /// Groups collapsed while groups start open.
    pub collapsed: Vec<String>,
    /// Groups opened while groups start collapsed.
    pub expanded: Vec<String>,
}

impl Folds {
    pub fn is_collapsed(&self, key: &str) -> bool {
        if self.start_collapsed {
            !self.expanded.iter().any(|k| k == key)
        } else {
            self.collapsed.iter().any(|k| k == key)
        }
    }

    /// The list of groups changed from how groups start.
    fn changed(&mut self) -> &mut Vec<String> {
        if self.start_collapsed {
            &mut self.expanded
        } else {
            &mut self.collapsed
        }
    }

    /// Opens a collapsed group, or collapses an open one.
    pub fn toggle(&mut self, key: &str) {
        if key.len() > MAX_FOLD_KEY {
            return;
        }
        let list = self.changed();
        match list.iter().position(|k| k == key) {
            Some(i) => {
                list.remove(i);
            }
            None => push(list, key),
        }
    }

    /// Collapses (`true`) or opens every group of `keys`.
    pub fn set_all<'a>(&mut self, keys: impl IntoIterator<Item = &'a str>, collapsed: bool) {
        // The groups that differ from how groups start after this.
        let differ = collapsed != self.start_collapsed;
        let list = self.changed();
        for key in keys {
            if key.len() > MAX_FOLD_KEY {
                continue;
            }
            let at = list.iter().position(|k| k == key);
            match (differ, at) {
                (true, None) => push(list, key),
                (false, Some(i)) => {
                    list.remove(i);
                }
                _ => {}
            }
        }
    }
}

/// Adds `key` as the newest, dropping the oldest past [`MAX_FOLDS`].
fn push(list: &mut Vec<String>, key: &str) {
    list.push(key.to_string());
    if list.len() > MAX_FOLDS {
        list.drain(..list.len() - MAX_FOLDS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_start_open_or_collapsed() {
        let mut f = Folds::default();
        assert!(!f.is_collapsed("f:a"));
        f.toggle("f:a");
        assert!(f.is_collapsed("f:a") && !f.is_collapsed("f:b"));
        // Starting collapsed: every group is, until opened; opened groups
        // stay open.
        f.start_collapsed = true;
        assert!(f.is_collapsed("f:a") && f.is_collapsed("f:b"));
        f.toggle("f:b");
        assert!(!f.is_collapsed("f:b") && f.is_collapsed("f:new"));
        // Back to open: the group collapsed before still is.
        f.start_collapsed = false;
        assert!(f.is_collapsed("f:a") && !f.is_collapsed("f:b"));
    }

    #[test]
    fn collapse_and_expand_all() {
        for start in [false, true] {
            let mut f = Folds {
                start_collapsed: start,
                ..Folds::default()
            };
            let keys = ["f:a", "f:b", "w:c"];
            f.set_all(keys, true);
            assert!(keys.iter().all(|k| f.is_collapsed(k)), "{start}");
            f.set_all(keys, false);
            assert!(keys.iter().all(|k| !f.is_collapsed(k)), "{start}");
            f.set_all(keys, false);
            assert!(f.collapsed.len() + f.expanded.len() <= keys.len());
        }
    }

    #[test]
    fn lists_stay_bounded() {
        let mut f = Folds::default();
        for i in 0..MAX_FOLDS + 10 {
            f.toggle(&format!("f:{i}"));
        }
        assert_eq!(f.collapsed.len(), MAX_FOLDS);
        assert!(f.is_collapsed(&format!("f:{}", MAX_FOLDS + 9)));
        f.toggle(&"x".repeat(MAX_FOLD_KEY + 1));
        assert_eq!(f.collapsed.len(), MAX_FOLDS);
    }
}
