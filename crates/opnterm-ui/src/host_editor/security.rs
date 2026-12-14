// SPDX-License-Identifier: GPL-3.0-or-later
//! The Security section: the saved host key with "Forget key", legacy
//! algorithms (tagged Insecure) and the algorithm lists, which use the
//! defaults or are overridden for this host.

use opnterm_core::algorithms::{AlgKind, AlgorithmPolicy, SshAlgorithm};
use opnterm_ssh::policy::{UNSUPPORTED_NOTE, is_supported};

use super::controls::{Acc, acc, note, small};
use super::rows::{Ctx, line};
use super::*;

fn kind_title(k: AlgKind) -> &'static str {
    match k {
        AlgKind::Kex => "Key exchange",
        AlgKind::HostKey => "Host key",
        AlgKind::Cipher => "Ciphers",
        AlgKind::Mac => "MACs",
    }
}

/// `SHA256:q3FhZ1...T8xw`: the ends of a long fingerprint.
fn short_fingerprint(fp: &str) -> String {
    let chars: Vec<char> = fp.chars().collect();
    if chars.len() <= 24 {
        return fp.to_string();
    }
    let head: String = chars[..14].iter().collect();
    let tail: String = chars[chars.len() - 6..].iter().collect();
    format!("{head}\u{2026}{tail}")
}

impl HostEditor {
    /// The saved key of this host, and "Forget key".
    pub(super) fn host_key_ctl(
        &mut self,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let address = self.address.read(cx).text().trim().to_string();
        let port = self
            .port
            .read(cx)
            .text()
            .trim()
            .parse::<u16>()
            .unwrap_or(22);
        let keys: Vec<_> = ctx
            .snap
            .known_hosts
            .iter()
            .filter(|k| k.port == port && k.host.eq_ignore_ascii_case(&address))
            .collect();
        let Some(first) = keys.first() else {
            return small(
                "No key saved yet. You\u{2019}re asked the first time you connect.",
                theme,
            )
            .into_any_element();
        };
        let (host, workspace) = (address.clone(), self.workspace);
        line()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .font_family(theme.mono_font.clone())
                            .text_size(px(12.0))
                            .child(format!(
                                "{} {}",
                                first.algorithm.to_uppercase().replace("SSH-", ""),
                                short_fingerprint(&first.fingerprint_sha256)
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(theme.success)
                            .child("\u{25cf} Trusted"),
                    ),
            )
            .child(
                button("forget-key", "Forget key", ButtonKind::Secondary, theme).on_click(
                    cx.listener(move |this, _, _, cx| {
                        let r = this.data.update(cx, |d, cx| {
                            let r = d.forget_known_host(workspace, &host, port);
                            cx.notify();
                            r
                        });
                        if let Err(e) = r {
                            this.errors = vec![format!("Could not forget the key: {e}")];
                        }
                        cx.notify();
                    }),
                ),
            )
            .into_any_element()
    }

    /// The policy the lists show: this host's own, or what it inherits.
    fn policy_of(&self, ctx: &Ctx) -> (AlgorithmPolicy, bool) {
        let a: Acc<AlgorithmPolicy> = acc!(Algorithms, algorithms);
        match &self.form.settings.algorithms {
            Inheritable::Value(p) => (p.clone(), true),
            Inheritable::Inherit => ((a.pick)(&ctx.resolved(a.field)).value.clone(), false),
        }
    }

    /// Legacy algorithms, for old switches and appliances: a switch tagged
    /// Insecure. Turning it on or off makes this host's own policy.
    pub(super) fn legacy_ctl(
        &mut self,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let a = acc!(Algorithms, algorithms);
        let (policy, _) = self.policy_of(ctx);
        let on = policy.legacy_enabled;
        let sw = switch("legacy", on, true, theme).on_click(cx.listener(move |this, _, _, cx| {
            let mut p = policy.clone();
            p.legacy_enabled = !p.legacy_enabled;
            if p.legacy_enabled {
                // Turning legacy on enables the legacy set.
                p.enabled
                    .extend(SshAlgorithm::ALL.into_iter().filter(|a| a.is_legacy()));
            }
            this.form.settings.algorithms = Inheritable::Value(p);
            this.test = TestState::Idle;
            cx.notify();
        }));
        let cur = self.form.settings.algorithms.clone();
        line()
            .child(sw)
            .child(note(a, &cur, ctx, theme, cx))
            .child(pill("Insecure", theme.warning, theme))
            .into_any_element()
    }

    /// "Use defaults" or "Override", and the four lists.
    pub(super) fn algorithm_lists_ctl(
        &mut self,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.form.protocol != Protocol::Ssh {
            return small("Algorithm settings apply to SSH hosts.", theme).into_any_element();
        }
        let (policy, overriding) = self.policy_of(ctx);
        let mut modes = segments(theme).w(px(300.0));
        for (i, (label, on)) in [("Use defaults", false), ("Override", true)]
            .into_iter()
            .enumerate()
        {
            let policy = policy.clone();
            modes = modes.child(
                segment(("alg-mode", i), label, overriding == on, true, theme).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.form.settings.algorithms = if on {
                            Inheritable::Value(policy.clone())
                        } else {
                            Inheritable::Inherit
                        };
                        this.test = TestState::Idle;
                        cx.notify();
                    }),
                ),
            );
        }
        let a = acc!(Algorithms, algorithms);
        let cur = self.form.settings.algorithms.clone();

        // Two rows of two groups: the wire names are too long for four columns.
        let mut groups = div().flex().flex_row().flex_wrap().gap_y(px(14.0));
        for kind in [
            AlgKind::Kex,
            AlgKind::HostKey,
            AlgKind::Cipher,
            AlgKind::Mac,
        ] {
            let mut col = div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .w(gpui::relative(0.5))
                .min_w_0()
                .pr(px(12.0))
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text_muted)
                        .child(kind_title(kind).to_uppercase()),
                );
            for alg in SshAlgorithm::ALL.into_iter().filter(|a| a.kind() == kind) {
                let supported = is_supported(alg);
                let enabled =
                    overriding && supported && (!alg.is_legacy() || policy.legacy_enabled);
                let checked =
                    policy.enabled.contains(&alg) && (!alg.is_legacy() || policy.legacy_enabled);
                let label = div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(4.0))
                    .min_w_0()
                    .child(
                        div()
                            .font_family(theme.mono_font.clone())
                            .text_size(px(11.5))
                            .child(alg.name().trim_end_matches("@openssh.com")),
                    )
                    .when(alg.is_legacy(), |d| {
                        d.child(pill("legacy", theme.warning, theme))
                    })
                    .when(!supported, |d| d.child(caption(UNSUPPORTED_NOTE, theme)));
                let cb = checkbox(
                    SharedString::from(format!("alg-{}", alg.name())),
                    checked,
                    enabled,
                    label,
                    theme,
                );
                col = col.child(if enabled {
                    cb.on_click(cx.listener(move |this, _, _, cx| {
                        if let Inheritable::Value(p) = &mut this.form.settings.algorithms
                            && !p.enabled.remove(&alg)
                        {
                            p.enabled.insert(alg);
                        }
                        this.test = TestState::Idle;
                        cx.notify();
                    }))
                } else if !supported {
                    cb.tooltip(tooltip(UNSUPPORTED_NOTE))
                } else {
                    cb
                });
            }
            groups = groups.child(col);
        }

        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(line().child(modes).child(note(a, &cur, ctx, theme, cx)))
            .child(groups)
            .child(caption(
                "Dashed ones are legacy and only offered when legacy algorithms are on.",
                theme,
            ))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::short_fingerprint;

    #[test]
    fn a_long_fingerprint_keeps_its_ends() {
        assert_eq!(short_fingerprint("SHA256:abc"), "SHA256:abc");
        let fp = "SHA256:q3FhZ1xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxT8xw";
        let short = short_fingerprint(fp);
        assert!(short.starts_with("SHA256:q3FhZ1"));
        assert!(short.contains('\u{2026}'));
        assert!(short.ends_with("xxxT8xw") || short.ends_with("xxT8xw"));
        assert!(short.chars().count() < fp.chars().count());
    }
}
