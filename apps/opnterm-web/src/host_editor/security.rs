// SPDX-License-Identifier: GPL-3.0-or-later
//! The Security section: the host key, legacy algorithms and the lists.

use super::Props;
use super::controls::{Choice, note};
use crate::modal::segments;
use leptos::prelude::*;
use opnterm_web_core::core::algorithms::{AlgKind, AlgorithmPolicy, SshAlgorithm};
use opnterm_web_core::core::winrm_text::is_certificate;
use opnterm_web_core::editing::short_fingerprint;
use opnterm_web_core::host_editor::RowId;

pub(super) fn control(id: RowId, p: Props) -> AnyView {
    match id {
        RowId::HostKey => host_key(p).into_any(),
        RowId::LegacyAlgorithms => legacy(p).into_any(),
        RowId::AlgorithmLists => lists(p).into_any(),
        _ => ().into_any(),
    }
}

/// The key saved for this address and port. The vault has no "forget" a
/// browser can send, so the apps manage it.
fn host_key(p: Props) -> impl IntoView {
    let ctx = p.env.ctx;
    let key = move || {
        let address = p.address.get().trim().to_lowercase();
        let port = p.port.get().trim().parse::<u16>().unwrap_or(22);
        ctx.with_ws_tracked(|w| {
            w.known_hosts
                .iter()
                .find(|k| k.port == port && k.host.to_lowercase() == address)
                .cloned()
        })
        .flatten()
    };
    move || match key() {
        Some(k) => view! {
            <div class="he-stack">
                <span class="mono he-key">
                    {format!(
                        "{} {}",
                        if is_certificate(&k.algorithm) {
                            "Certificate".to_string()
                        } else {
                            k.algorithm.to_uppercase().replace("SSH-", "")
                        },
                        short_fingerprint(&k.fingerprint_sha256)
                    )}
                </span>
                <span class="caption he-trusted">"\u{25cf} Trusted"</span>
            </div>
        }
        .into_any(),
        None => view! {
            <span class="caption">
                "No key saved yet. You\u{2019}re asked the first time you connect."
            </span>
        }
        .into_any(),
    }
}

fn choice(p: Props) -> Choice {
    Choice::new(p.form.algorithms, |e| {
        ("inherit".to_string(), e.algorithms.source)
    })
}

/// The policy in force: the set made here, or what is inherited.
fn policy(p: Props) -> AlgorithmPolicy {
    let (env, f) = (p.env, p.form);
    if f.algorithms.get() == "custom" {
        f.alg_set.get()
    } else {
        env.eff(|e| e.algorithms.value.clone())
            .unwrap_or_else(AlgorithmPolicy::modern)
    }
}

fn legacy(p: Props) -> impl IntoView {
    let (env, f) = (p.env, p.form);
    let on = move || policy(p).legacy_enabled;
    let toggle = move |_| {
        let mut set = policy(p);
        set.legacy_enabled = !set.legacy_enabled;
        if set.legacy_enabled {
            // Turning legacy on turns the legacy set on.
            set.enabled
                .extend(SshAlgorithm::ALL.into_iter().filter(|a| a.is_legacy()));
        }
        f.alg_set.set(set);
        f.algorithms.set("custom".into());
    };
    view! {
        <div class="he-line">
            <input
                type="checkbox"
                role="switch"
                class="switch"
                id="alg-legacy"
                aria-label="Allow old encryption"
                prop:checked=on
                on:change=toggle
            />
            {note(env, choice(p), Callback::new(move |()| f.algorithms.set("inherit".into())))}
            <span class="pill warn">"Insecure"</span>
        </div>
    }
}

/// "Algorithms": use the defaults, or override with a set of your own.
fn lists(p: Props) -> impl IntoView {
    let (env, f) = (p.env, p.form);
    let overriding = move || f.algorithms.get() == "custom";
    let pick = Callback::new(move |mode: String| {
        if mode == "custom" {
            // Overriding starts from what is in force.
            f.alg_set.set(policy(p));
        }
        f.algorithms.set(mode);
    });
    let group = move |kind: AlgKind| {
        let rows = SshAlgorithm::ALL
            .into_iter()
            .filter(|a| a.kind() == kind)
            .map(|a| {
                let off = move || a.is_legacy() && !policy(p).legacy_enabled;
                view! {
                    <label class="check" class:muted=off>
                        <input
                            type="checkbox"
                            id=format!("alg-{}", a.name())
                            prop:disabled=move || off() || !overriding()
                            prop:checked=move || policy(p).enabled.contains(&a) && !off()
                            on:change=move |ev| {
                                let on = event_target_checked(&ev);
                                f.alg_set.update(|s| {
                                    if on {
                                        s.enabled.insert(a);
                                    } else {
                                        s.enabled.remove(&a);
                                    }
                                });
                            }
                        />
                        <span class="mono">{a.name().trim_end_matches("@openssh.com")}</span>
                        {a.is_legacy().then(|| view! { <span class="pill warn">"legacy"</span> })}
                    </label>
                }
            })
            .collect_view();
        view! {
            <fieldset class="alg-group">
                <legend>{kind_title(kind)}</legend>
                {rows}
            </fieldset>
        }
    };
    view! {
        <div class="he-stack">
            {segments(
                "Algorithms",
                f.algorithms,
                || vec![
                    ("inherit".to_string(), "Use defaults".to_string()),
                    ("custom".to_string(), "Override".to_string()),
                ],
                &[],
                None,
                Some(pick),
            )}
            {note(env, choice(p), Callback::new(move |()| f.algorithms.set("inherit".into())))}
            <div class="alg-groups">
                {group(AlgKind::Kex)}
                {group(AlgKind::HostKey)}
                {group(AlgKind::Cipher)}
                {group(AlgKind::Mac)}
            </div>
            <span class="caption">
                "Legacy ones are only offered when legacy algorithms are on."
            </span>
        </div>
    }
}

/// "Key exchange", "Host key", "Ciphers" or "MACs" (the app's titles).
fn kind_title(k: AlgKind) -> &'static str {
    match k {
        AlgKind::Kex => "Key exchange",
        AlgKind::HostKey => "Host key",
        AlgKind::Cipher => "Ciphers",
        AlgKind::Mac => "MACs",
    }
}
