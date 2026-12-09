// SPDX-License-Identifier: GPL-3.0-or-later
//! The account's push choices (#111): whether the server pushes through
//! ntfy, the topic to subscribe to, which kinds, privacy, and Send test
//! notification. Saved on the server on each change. The admin's ntfy
//! settings are on the server's web page.

use gpui::{ClipboardItem, Context, ParentElement, Styled, div, prelude::*, px};
use opnterm_core::ids::WorkspaceId;
use opnterm_proto::ErrorCode;
use opnterm_proto::notify::{CHOOSABLE, Kind, UserSettings};
use opnterm_sync::SyncError;

use super::{WorkspacesPane, row, small};
use crate::server_notices::server_label;
use crate::server_sessions::session_call;
use crate::theme::Theme;
use crate::widgets::{ButtonKind, caption, checkbox, disabled, error_text, switch};

/// What the push group shows for one server workspace.
#[derive(Default)]
pub(super) struct PushView {
    /// `None` until read.
    settings: Option<UserSettings>,
    asking: bool,
    saving: bool,
    /// The server predates notifications: the group is hidden.
    unsupported: bool,
    /// The last test's result, or why saving failed.
    note: Option<(String, bool)>,
}

/// A long random topic: "opnterm-" and 24 letters and digits.
pub fn new_topic() -> String {
    const ABC: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let mut bytes = Vec::with_capacity(32);
    bytes.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
    bytes.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
    let tail: String = bytes
        .iter()
        .take(24)
        .map(|b| ABC[*b as usize % ABC.len()] as char)
        .collect();
    format!("opnterm-{tail}")
}

/// The kinds with `k` turned on or off, in the settings' order.
pub fn toggled(kinds: &[Kind], k: Kind) -> Vec<Kind> {
    let on = !kinds.contains(&k);
    CHOOSABLE
        .iter()
        .copied()
        .filter(|c| if *c == k { on } else { kinds.contains(c) })
        .collect()
}

impl WorkspacesPane {
    fn load_push(&mut self, ws: WorkspaceId, cx: &mut Context<Self>) {
        let v = self.push.entry(ws).or_default();
        if v.settings.is_some() || v.asking || v.unsupported {
            return;
        }
        let Some(rx) = session_call(&self.data, ws, cx, |client, shared| async move {
            opnterm_sync::notify::settings(&client, &shared).await
        }) else {
            return;
        };
        self.push.entry(ws).or_default().asking = true;
        cx.spawn(async move |this, cx| {
            let r = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err(SyncError::Network("interrupted".into())));
            let _ = this.update(cx, |this, cx| {
                let v = this.push.entry(ws).or_default();
                v.asking = false;
                match r {
                    Ok(s) => v.settings = Some(s),
                    Err(SyncError::Api(e)) if e.code == ErrorCode::NotFound => v.unsupported = true,
                    Err(e) => v.note = Some((e.user_message(), true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_push(&mut self, ws: WorkspaceId, want: UserSettings, cx: &mut Context<Self>) {
        if self.push.get(&ws).is_some_and(|v| v.saving) {
            return;
        }
        let Some(rx) = session_call(&self.data, ws, cx, |client, shared| async move {
            opnterm_sync::notify::save_settings(&client, &shared, &want).await
        }) else {
            return;
        };
        let v = self.push.entry(ws).or_default();
        v.saving = true;
        v.note = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err(SyncError::Network("interrupted".into())));
            let _ = this.update(cx, |this, cx| {
                let v = this.push.entry(ws).or_default();
                v.saving = false;
                match r {
                    Ok(s) => v.settings = Some(s),
                    Err(e) => v.note = Some((e.user_message(), true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn test_push(&mut self, ws: WorkspaceId, cx: &mut Context<Self>) {
        let Some(rx) = session_call(&self.data, ws, cx, |client, shared| async move {
            opnterm_sync::notify::test(&client, &shared).await
        }) else {
            return;
        };
        let v = self.push.entry(ws).or_default();
        v.saving = true;
        v.note = Some(("Sending\u{2026}".into(), false));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err(SyncError::Network("interrupted".into())));
            let _ = this.update(cx, |this, cx| {
                let v = this.push.entry(ws).or_default();
                v.saving = false;
                v.note = Some(match r {
                    Ok(t) if t.pushed => (
                        "Sent. It should show on your phone in a few seconds.".into(),
                        false,
                    ),
                    Ok(t) => (t.error.unwrap_or_else(|| "It was not sent.".into()), true),
                    Err(e) => (e.user_message(), true),
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// The group, for a signed-in server workspace; `None` while it is
    /// read, or for a server without notifications.
    pub(super) fn push_group(
        &mut self,
        ws: WorkspaceId,
        cx: &mut Context<Self>,
        theme: &Theme,
    ) -> Option<gpui::Div> {
        self.load_push(ws, cx);
        let v = self.push.get(&ws)?;
        if v.unsupported {
            return None;
        }
        let note = v.note.clone();
        let Some(s) = v.settings.clone() else {
            return note.map(|(n, _)| {
                div()
                    .flex()
                    .flex_col()
                    .pt(px(22.0))
                    .child(section_title("Notifications on your phone"))
                    .child(error_text(n, theme))
            });
        };
        let busy = v.saving;
        let server = s.server_url.clone().unwrap_or_default();
        let mut g = div()
            .flex()
            .flex_col()
            .pt(px(22.0))
            .child(section_title("Notifications on your phone"));
        g = g.child(caption(
            if s.push_on {
                format!(
                    "This server pushes notices through ntfy ({}). Subscribe to your topic in \
                     the ntfy app on your phone; the desktop shows them by itself (Settings > \
                     General).",
                    server_label(&server)
                )
            } else {
                "An admin has not turned on Push with ntfy on this server. Your choices are \
                 kept for when they do; the desktop still shows notices by itself."
                    .to_string()
            },
            theme,
        ));
        let full = format!("{}/{}", server.trim_end_matches('/'), s.topic);
        let copy_text = full.clone();
        let mut topic_note = format!("Subscribe to {full} in the ntfy app on your phone.");
        if s.protected {
            topic_note
                .push_str(" This ntfy server needs a sign-in to read too: ask your admin for one.");
        }
        g = g.child(row(
            "Topic",
            Some(topic_note),
            div()
                .flex()
                .gap(px(6.0))
                .child(
                    small("push-copy", "Copy", ButtonKind::Secondary, theme).on_click(cx.listener(
                        move |_, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()));
                        },
                    )),
                )
                .child({
                    let b = small(
                        "push-new-topic",
                        "Make a new topic",
                        ButtonKind::Secondary,
                        theme,
                    );
                    if busy {
                        disabled(b)
                    } else {
                        let s = s.clone();
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            let mut want = s.clone();
                            want.topic = new_topic();
                            want.unified_push = None;
                            this.save_push(ws, want, cx);
                        }))
                    }
                }),
            theme,
        ));
        let mut kinds = div().flex().flex_col().gap(px(6.0)).py(px(8.0));
        for (i, k) in CHOOSABLE.into_iter().enumerate() {
            let on = s.kinds.contains(&k);
            let mut b = checkbox(("push-kind", i), on, !busy, k.label(), theme);
            if !busy {
                let s = s.clone();
                b = b.on_click(cx.listener(move |this, _, _, cx| {
                    let mut want = s.clone();
                    want.kinds = toggled(&s.kinds, k);
                    want.unified_push = None;
                    this.save_push(ws, want, cx);
                }));
            }
            kinds = kinds.child(b);
        }
        g = g.child(
            div()
                .flex()
                .flex_col()
                .py(px(10.0))
                .border_b_1()
                .border_color(theme.border)
                .child(div().child("Send me"))
                .child(caption(
                    "Every notice still shows here and on the web page; these are the ones \
                     pushed. Approvals come in a later release.",
                    theme,
                ))
                .child(kinds),
        );
        let private = s.private;
        g = g.child(row(
            "Only say that something needs attention",
            Some(
                "For a public ntfy server: the push says \u{201c}Something needs your \
                 attention in OpnTerm\u{201d} and nothing about what or where."
                    .into(),
            ),
            {
                let sw = switch("push-private", private, !busy, theme);
                if busy {
                    sw
                } else {
                    let s = s.clone();
                    sw.on_click(cx.listener(move |this, _, _, cx| {
                        let mut want = s.clone();
                        want.private = !private;
                        want.unified_push = None;
                        this.save_push(ws, want, cx);
                    }))
                }
            },
            theme,
        ));
        g = g.child(row(
            "Send test notification",
            None,
            {
                let b = small("push-test", "Send test", ButtonKind::Secondary, theme);
                if busy || !s.push_on {
                    disabled(b)
                } else {
                    b.on_click(cx.listener(move |this, _, _, cx| this.test_push(ws, cx)))
                }
            },
            theme,
        ));
        if let Some((n, bad)) = note {
            g = g.child(if bad {
                error_text(n, theme).pt(px(6.0))
            } else {
                caption(n, theme).pt(px(6.0))
            });
        }
        Some(g)
    }
}

fn section_title(t: &str) -> gpui::Div {
    div()
        .text_size(px(15.0))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .child(t.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_topic_is_long_random_and_valid() {
        let (a, b) = (new_topic(), new_topic());
        assert_ne!(a, b);
        assert_eq!(a.len(), 32);
        assert!(a.starts_with("opnterm-"));
        assert!(opnterm_proto::notify::topic_ok(&a), "{a}");
    }

    #[test]
    fn kinds_toggle_in_order() {
        let k = toggled(&[Kind::SignIn, Kind::HostAlert], Kind::HostOk);
        assert_eq!(k, [Kind::HostAlert, Kind::HostOk, Kind::SignIn]);
        assert_eq!(toggled(&k, Kind::HostAlert), [Kind::HostOk, Kind::SignIn]);
    }
}
