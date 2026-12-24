// SPDX-License-Identifier: GPL-3.0-or-later
//! What a key press or a program's text means to the terminal and the text
//! fields (#146).

use std::borrow::Cow;

use gpui::Keystroke;
use opnterm_term::{Typed, typed};

/// `k` as it was meant: on a Mac, text that another program typed arrives
/// as the A key (see [`typed`]). `None` while an accent waits for its
/// letter: the key goes on to the system, which hands over the composed
/// text later.
pub fn meant(k: &Keystroke) -> Option<Cow<'_, Keystroke>> {
    if k.key_char.is_none() || k.modifiers.control || k.modifiers.platform {
        return Some(Cow::Borrowed(k));
    }
    let event_text = opnterm_sysevents::key_event_text();
    match typed(k.key_char.as_deref(), event_text.as_deref()) {
        Typed::Key => Some(Cow::Borrowed(k)),
        Typed::Text(t) => Some(Cow::Owned(text_key(&t))),
        Typed::Named(name) => Some(Cow::Owned(Keystroke {
            key: name.into(),
            ..Keystroke::default()
        })),
        Typed::Composing => None,
    }
}

/// Whether `k` is the accent being composed (`composing`): on Linux its
/// press follows, with no text of its own, and must not reach the session.
pub fn waits(k: &Keystroke, composing: &str) -> bool {
    !composing.is_empty() && k.key_char.is_none() && k.key.chars().count() == 1
}

/// `text` as one key press with no key of its own: typed as it is, and
/// passed on to the panes that share the keyboard like any other key.
pub fn text_key(text: &str) -> Keystroke {
    Keystroke {
        key_char: Some(text.into()),
        ..Keystroke::default()
    }
}

/// Text the system hands over apart from a key press (composed, dictated,
/// or typed by a program), or `None` when it is only a control character,
/// which comes as its key.
pub fn handed_over(text: &str) -> Option<&str> {
    (!text.chars().all(char::is_control)).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_term::{Modifiers, TermMode, encode_keystroke};

    #[test]
    fn text_goes_to_the_session_as_it_is() {
        for t in ["\u{e9}", "\u{4f60}\u{597d}", "echo first"] {
            let k = text_key(t);
            assert_eq!(
                encode_keystroke(
                    &k.key,
                    k.key_char.as_deref(),
                    Modifiers::default(),
                    TermMode::empty(),
                    true,
                ),
                Some(t.as_bytes().to_vec())
            );
        }
    }

    #[test]
    fn a_waiting_accent_is_not_sent_by_itself() {
        let dead = Keystroke {
            key: "'".into(),
            ..Keystroke::default()
        };
        assert!(waits(&dead, "\u{b4}"));
        assert!(!waits(&dead, ""));
        // The finished letter, and keys that edit.
        assert!(!waits(&text_key("\u{e9}"), "\u{b4}"));
        let back = Keystroke {
            key: "backspace".into(),
            ..Keystroke::default()
        };
        assert!(!waits(&back, "\u{b4}"));
    }

    #[test]
    fn control_characters_come_as_keys_only() {
        assert_eq!(handed_over("\u{e9}"), Some("\u{e9}"));
        assert_eq!(handed_over("\u{3}"), None);
        assert_eq!(handed_over("\r"), None);
        assert_eq!(handed_over(""), None);
    }
}
