// SPDX-License-Identifier: GPL-3.0-or-later
//! Settings > Networks dialogs: adding a network (import a `.conf` or
//! create one) and "Add this device to your router".

use gpui::{
    App, AppContext, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement, IntoElement, ParentElement, Render, StatefulInteractiveElement, Styled,
    Subscription, Window, div, px,
};
use opnterm_core::ids::{NetworkId, WorkspaceId};
use opnterm_core::network::{Network, NetworkKey};
use opnterm_state::AppData;
use opnterm_state::server_flow::qr_modules;
use opnterm_wg::config::{
    FormField, MAX_CONF_BYTES, NetworkForm, WgConf, next_address, parse, parse_addresses,
    peer_block,
};
use opnterm_wg::keys;
use zeroize::Zeroizing;

use crate::dialogs::Dismissed;
use crate::modal::ModalLayer;
use crate::server_dialogs::{qr_view, this_device, title};
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::widgets::{
    ButtonKind, backdrop, button, caption, disabled, error_text, field, modal_footer, modal_panel,
    segment, segments,
};

/// How this device is named in its `[Peer]` block on the router.
fn device_label() -> String {
    format!("{} (OpnTerm)", this_device())
}

fn text_field(placeholder: &str, cx: &mut App) -> Entity<TextField> {
    let p = placeholder.to_string();
    cx.new(|cx| TextField::new("", cx).placeholder(p))
}

fn mono_field(placeholder: &str, cx: &mut App) -> Entity<TextField> {
    let p = placeholder.to_string();
    cx.new(|cx| TextField::new("", cx).mono().placeholder(p))
}

/// A fresh key for this device. `addresses` empty: the network's.
fn new_key(network: NetworkId) -> NetworkKey {
    NetworkKey {
        network,
        private_key: keys::generate(),
        preshared_key: None,
        addresses: Vec::new(),
    }
}

// ----- add a network -----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Import,
    Create,
}

/// "Add network": import a `.conf` (a file or pasted text) or enter the
/// router's details. A key made here is followed by "Add this device to
/// your router".
pub struct AddNetworkDialog {
    data: Entity<AppData>,
    modals: Entity<ModalLayer>,
    /// The unlocked workspaces, by name.
    workspaces: Vec<(WorkspaceId, String)>,
    ws: WorkspaceId,
    mode: Mode,
    name: Entity<TextField>,
    conf: Entity<TextField>,
    endpoint: Entity<TextField>,
    public_key: Entity<TextField>,
    addresses: Entity<TextField>,
    allowed_ips: Entity<TextField>,
    dns: Entity<TextField>,
    /// The pasted or chosen file, read (`None` while empty).
    parsed: Option<Result<WgConf, String>>,
    form_error: Option<(FormField, String)>,
    error: Option<String>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Dismissed> for AddNetworkDialog {}

impl Focusable for AddNetworkDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.focus_handle(cx)
    }
}

impl AddNetworkDialog {
    /// `ws`: the workspace to add to first (one of the unlocked ones).
    pub fn new(
        data: Entity<AppData>,
        modals: Entity<ModalLayer>,
        ws: WorkspaceId,
        cx: &mut Context<Self>,
    ) -> Self {
        let workspaces = {
            let d = data.read(cx);
            d.workspaces()
                .iter()
                .filter(|w| d.is_unlocked(w.id))
                .map(|w| (w.id, w.name.clone()))
                .collect()
        };
        let name = text_field("Home", cx);
        let conf = cx.new(|cx| {
            TextField::new("", cx)
                .mono()
                .multiline()
                .placeholder("[Interface]\nPrivateKey = \u{2026}")
        });
        let endpoint = mono_field("home.example.com:51820", cx);
        let public_key = mono_field("The router\u{2019}s public key", cx);
        let addresses = mono_field("10.8.0.2/32", cx);
        let allowed_ips = mono_field("192.168.1.0/24", cx);
        let dns = mono_field("192.168.1.1 (optional)", cx);
        let mut subs = Vec::new();
        for f in [
            &name,
            &endpoint,
            &public_key,
            &addresses,
            &allowed_ips,
            &dns,
        ] {
            subs.push(cx.subscribe(f, |this: &mut Self, _, ev, cx| match ev {
                TextFieldEvent::Submit => this.add(cx),
                TextFieldEvent::Cancel => cx.emit(Dismissed),
                TextFieldEvent::Changed => {
                    this.form_error = None;
                    this.error = None;
                    cx.notify();
                }
            }));
        }
        subs.push(cx.subscribe(&conf, |this: &mut Self, _, ev, cx| match ev {
            TextFieldEvent::Cancel => cx.emit(Dismissed),
            TextFieldEvent::Changed => this.reparse(cx),
            TextFieldEvent::Submit => {}
        }));
        AddNetworkDialog {
            data,
            modals,
            workspaces,
            ws,
            mode: Mode::Import,
            name,
            conf,
            endpoint,
            public_key,
            addresses,
            allowed_ips,
            dns,
            parsed: None,
            form_error: None,
            error: None,
            _subs: subs,
        }
    }

    fn reparse(&mut self, cx: &mut Context<Self>) {
        let text = self.conf.read(cx).text().to_string();
        self.parsed = (!text.trim().is_empty()).then(|| parse(&text).map_err(|e| e.to_string()));
        self.error = None;
        cx.notify();
    }

    fn choose_file(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import".into()),
        });
        cx.spawn(async move |this, cx| {
            let chosen = rx.await;
            let _ = this.update(cx, |v, cx| {
                match chosen {
                    Ok(Ok(Some(paths))) => {
                        if let Some(p) = paths.into_iter().next() {
                            v.read_file(&p, cx);
                        }
                    }
                    Ok(Ok(None)) | Err(_) => {}
                    Ok(Err(e)) => v.error = Some(format!("No file picker is available: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn read_file(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        let too_large = std::fs::metadata(path).is_ok_and(|m| m.len() > MAX_CONF_BYTES as u64);
        if too_large {
            self.error = Some(format!(
                "The file is larger than {} KiB, so it is not a WireGuard configuration.",
                MAX_CONF_BYTES / 1024
            ));
            return;
        }
        let text = match std::fs::read_to_string(path) {
            Ok(t) => Zeroizing::new(t),
            Err(e) => {
                self.error = Some(format!("Could not read the file: {e}"));
                return;
            }
        };
        self.conf.update(cx, |f, cx| f.set_text(&text, cx));
        // The file's name ("home.conf") is a good name for the network.
        if self.name.read(cx).text().trim().is_empty()
            && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
        {
            let stem = stem.to_string();
            self.name.update(cx, |f, cx| f.set_text(&stem, cx));
        }
        self.reparse(cx);
    }

    fn form(&self, cx: &App) -> NetworkForm {
        let t = |f: &Entity<TextField>| f.read(cx).text().to_string();
        NetworkForm {
            endpoint: t(&self.endpoint),
            public_key: t(&self.public_key),
            addresses: t(&self.addresses),
            allowed_ips: t(&self.allowed_ips),
            dns: t(&self.dns),
        }
    }

    fn add(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).text().trim().to_string();
        if name.is_empty() {
            self.error = Some("Give the network a name, such as Home.".into());
            cx.notify();
            return;
        }
        let conf = match self.mode {
            Mode::Import => match &self.parsed {
                Some(Ok(conf)) => conf.clone(),
                Some(Err(_)) => return,
                None => {
                    self.error =
                        Some("Choose a .conf file, or paste its text into the box.".into());
                    cx.notify();
                    return;
                }
            },
            Mode::Create => match self.form(cx).check() {
                Ok(conf) => conf,
                Err(e) => {
                    self.form_error = Some(e);
                    cx.notify();
                    return;
                }
            },
        };
        let (network, key) = conf.into_network(self.ws, &name);
        // Without a key in the file, this device makes its own; the router
        // then needs to hear about it.
        let made_key = key.is_none();
        let key = key.unwrap_or_else(|| new_key(network.id));
        let saved = self.data.update(cx, |d, cx| {
            let r = d
                .save_network(&network)
                .and_then(|()| d.save_network_key(network.workspace, &key));
            cx.notify();
            r
        });
        if let Err(e) = saved {
            self.error = Some(format!("Could not save: {e}"));
            cx.notify();
            return;
        }
        cx.emit(Dismissed);
        if made_key {
            let (data, ws, id) = (self.data.clone(), network.workspace, network.id);
            let view = cx.new(|cx| AddDeviceDialog::new(data, ws, id, cx));
            self.modals.update(cx, |m, cx| m.show(view, cx));
        }
    }

    fn preview(&self, theme: &Theme) -> Option<gpui::Div> {
        let parsed = self.parsed.as_ref()?;
        let conf = match parsed {
            Err(e) => return Some(error_text(format!("This file cannot be used: {e}."), theme)),
            Ok(c) => c,
        };
        let reaches: Vec<String> = conf
            .peer
            .allowed_ips
            .iter()
            .map(ToString::to_string)
            .collect();
        let key = match conf.private_key {
            Some(_) => "This device uses the key in the file; it stays on this device.",
            None => {
                "The file has no private key: OpnTerm makes one for this device, then shows \
                 what to add on your router."
            }
        };
        let mut out = div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(caption(
                format!(
                    "Endpoint {} \u{b7} reaches {}",
                    conf.peer.endpoint,
                    reaches.join(", ")
                ),
                theme,
            ))
            .child(caption(key, theme));
        for i in &conf.ignored {
            out = out.child(caption(i.to_string(), theme));
        }
        Some(out)
    }

    fn form_field(
        &self,
        label: &str,
        which: FormField,
        input: &Entity<TextField>,
        theme: &Theme,
    ) -> gpui::Div {
        let problem = self
            .form_error
            .as_ref()
            .filter(|(f, _)| *f == which)
            .map(|(_, why)| error_text(why.clone(), theme));
        field(label.to_string(), input.clone(), theme).children(problem)
    }
}

impl Render for AddNetworkDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .p(px(22.0))
            .child(title("Add network"));

        if self.workspaces.len() > 1 {
            let mut choice = segments(&theme);
            for (i, (id, name)) in self.workspaces.iter().enumerate() {
                let id = *id;
                choice = choice.child(
                    segment(("net-ws", i), name.clone(), self.ws == id, true, &theme).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.ws = id;
                            cx.notify();
                        }),
                    ),
                );
            }
            body = body.child(field("Workspace", choice, &theme));
        }
        body = body.child(field("Name", self.name.clone(), &theme));

        let mut modes = segments(&theme);
        for (i, (mode, label)) in [(Mode::Import, "Import .conf"), (Mode::Create, "Create new")]
            .into_iter()
            .enumerate()
        {
            modes = modes.child(
                segment(("net-mode", i), label, self.mode == mode, true, &theme).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.mode = mode;
                        this.error = None;
                        cx.notify();
                    }),
                ),
            );
        }
        body = body.child(modes);

        match self.mode {
            Mode::Import => {
                body = body
                    .child(caption(
                        "The file your router or wg-easy gives for a client. Only the tunnel \
                         settings are read; commands in it (PostUp and the like) are never run.",
                        &theme,
                    ))
                    .child(
                        div().flex().child(
                            button(
                                "net-choose",
                                "Choose file\u{2026}",
                                ButtonKind::Secondary,
                                &theme,
                            )
                            .h(px(30.0))
                            .on_click(cx.listener(|this, _, _, cx| this.choose_file(cx))),
                        ),
                    )
                    .child(field("Or paste it", self.conf.clone(), &theme))
                    .children(self.preview(&theme));
            }
            Mode::Create => {
                body = body
                    .child(caption(
                        "From your router\u{2019}s WireGuard page. OpnTerm makes this \
                         device\u{2019}s key and then shows what to add on the router.",
                        &theme,
                    ))
                    .child(self.form_field(
                        "Endpoint (the router\u{2019}s address and port)",
                        FormField::Endpoint,
                        &self.endpoint,
                        &theme,
                    ))
                    .child(self.form_field(
                        "Router\u{2019}s public key",
                        FormField::PublicKey,
                        &self.public_key,
                        &theme,
                    ))
                    .child(self.form_field(
                        "This device\u{2019}s address in the tunnel",
                        FormField::Addresses,
                        &self.addresses,
                        &theme,
                    ))
                    .child(self.form_field(
                        "Reaches (allowed IPs)",
                        FormField::AllowedIps,
                        &self.allowed_ips,
                        &theme,
                    ))
                    .child(self.form_field("DNS", FormField::Dns, &self.dns, &theme));
            }
        }
        body = body.children(self.error.clone().map(|e| error_text(e, &theme)));

        let ok = button("net-add", "Add", ButtonKind::Primary, &theme);
        let blocked = self.mode == Mode::Import && matches!(self.parsed, Some(Err(_)));
        let ok = if blocked {
            disabled(ok)
        } else {
            ok.on_click(cx.listener(|this, _, _, cx| this.add(cx)))
        };
        let cancel = button(
            "net-cancel",
            theme.strings.get("cancel", false).to_string(),
            ButtonKind::Secondary,
            &theme,
        )
        .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed)));
        backdrop().child(
            modal_panel(560.0, &theme)
                .child(div().id("net-add-body").overflow_y_scroll().child(body))
                .child(
                    modal_footer(&theme)
                        .child(div().flex_1())
                        .child(cancel)
                        .child(ok),
                ),
        )
    }
}

// ----- add this device to your router -----

/// "Add this device to your router": this device's public key, its address
/// and the `[Peer]` block (also as a QR code). For a network synced from
/// another device, this device makes its key here and asks for the
/// address the router gives it.
pub struct AddDeviceDialog {
    data: Entity<AppData>,
    ws: WorkspaceId,
    network: Option<Network>,
    key: NetworkKey,
    /// The key is saved already (else it is saved on Done).
    saved: bool,
    address: Entity<TextField>,
    note: Option<String>,
    error: Option<String>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Dismissed> for AddDeviceDialog {}

impl Focusable for AddDeviceDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.address.focus_handle(cx)
    }
}

impl AddDeviceDialog {
    pub fn new(
        data: Entity<AppData>,
        ws: WorkspaceId,
        id: NetworkId,
        cx: &mut Context<Self>,
    ) -> Self {
        let (network, key) = {
            let d = data.read(cx);
            let network = d.networks(ws).iter().find(|n| n.id == id).cloned();
            (network, d.network_key(ws, id).ok().flatten())
        };
        let saved = key.is_some();
        let key = key.unwrap_or_else(|| new_key(id));
        // A guess at the next device's address, as a hint only.
        let hint = network
            .as_ref()
            .and_then(|n| n.addresses.first())
            .and_then(next_address)
            .map_or("10.8.0.3/32".to_string(), |a| a.to_string());
        let address = mono_field(&hint, cx);
        let sub = cx.subscribe(&address, |this: &mut Self, _, ev, cx| match ev {
            TextFieldEvent::Submit => this.done(cx),
            TextFieldEvent::Cancel => cx.emit(Dismissed),
            TextFieldEvent::Changed => {
                this.error = None;
                cx.notify();
            }
        });
        AddDeviceDialog {
            data,
            ws,
            network,
            key,
            saved,
            address,
            note: None,
            error: None,
            _subs: vec![sub],
        }
    }

    /// The key as it would be saved: with the typed address for a new one.
    fn key_now(&self, cx: &App) -> Result<NetworkKey, String> {
        if self.saved {
            return Ok(self.key.clone());
        }
        let addresses = parse_addresses(self.address.read(cx).text())?;
        Ok(NetworkKey {
            addresses,
            ..self.key.clone()
        })
    }

    fn block(&self, cx: &App) -> Option<Zeroizing<String>> {
        let network = self.network.as_ref()?;
        let key = self.key_now(cx).ok()?;
        peer_block(network, &key, &device_label()).ok()
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if let Some(block) = self.block(cx) {
            cx.write_to_clipboard(ClipboardItem::new_string(block.to_string()));
            self.note = Some("Copied.".into());
            cx.notify();
        }
    }

    fn done(&mut self, cx: &mut Context<Self>) {
        if self.saved || self.network.is_none() {
            cx.emit(Dismissed);
            return;
        }
        let key = match self.key_now(cx) {
            Ok(k) => k,
            Err(e) => {
                self.error = Some(e);
                cx.notify();
                return;
            }
        };
        let ws = self.ws;
        let saved = self.data.update(cx, |d, cx| {
            let r = d.save_network_key(ws, &key);
            cx.notify();
            r
        });
        match saved {
            Ok(()) => cx.emit(Dismissed),
            Err(e) => {
                self.error = Some(format!("Could not save: {e}"));
                cx.notify();
            }
        }
    }
}

impl Render for AddDeviceDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .p(px(22.0))
            .child(title("Add this device to your router"));
        let Some(network) = self.network.clone() else {
            body = body.child(caption("This network was deleted.", &theme));
            let ok = button("dev-done", "Close", ButtonKind::Primary, &theme)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed)));
            return backdrop().child(
                modal_panel(520.0, &theme)
                    .child(body)
                    .child(modal_footer(&theme).child(div().flex_1()).child(ok)),
            );
        };
        body = body.child(div().text_color(theme.text_muted).child(format!(
            "Add this peer to the WireGuard server on your router ({}). Until it is \
             there, connections through \u{201c}{}\u{201d} get no handshake.",
            network.peer.endpoint, network.name
        )));
        if let Ok(public) = keys::public_key(&self.key.private_key) {
            body = body.child(field(
                "This device\u{2019}s public key",
                div()
                    .font_family(theme.mono_font.clone())
                    .text_size(px(12.5))
                    .child(public),
                &theme,
            ));
        }
        if self.saved {
            let addresses: Vec<String> = self
                .key
                .addresses(&network)
                .iter()
                .map(ToString::to_string)
                .collect();
            body = body.child(field(
                "This device\u{2019}s address",
                div()
                    .font_family(theme.mono_font.clone())
                    .text_size(px(12.5))
                    .child(addresses.join(", ")),
                &theme,
            ));
        } else {
            let first: Vec<String> = network.addresses.iter().map(ToString::to_string).collect();
            body = body.child(
                field("This device\u{2019}s address", self.address.clone(), &theme).child(caption(
                    format!(
                        "The address your router gives this device in the tunnel. Each \
                         device needs its own: {} belongs to the device that set the network \
                         up.",
                        first.join(", ")
                    ),
                    &theme,
                )),
            );
        }
        match self.block(cx) {
            Some(block) => {
                body = body.child(field(
                    "[Peer] block for the router",
                    div()
                        .p(px(10.0))
                        .rounded(px(6.0))
                        .bg(theme.bg_input)
                        .font_family(theme.mono_font.clone())
                        .text_size(px(12.0))
                        .child(block.to_string()),
                    &theme,
                ));
                if let Some((w, m)) = qr_modules(&block) {
                    body = body
                        .child(div().flex().justify_center().child(qr_view(w, &m)))
                        .child(caption(
                            "For a router app that scans a peer\u{2019}s settings.",
                            &theme,
                        ));
                }
                body = body.child(
                    div()
                        .flex()
                        .gap(px(8.0))
                        .items_center()
                        .child(
                            button("dev-copy", "Copy", ButtonKind::Secondary, &theme)
                                .h(px(30.0))
                                .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
                        )
                        .children(self.note.clone().map(|n| caption(n, &theme))),
                );
            }
            None if !self.saved => {
                body = body.child(caption(
                    "Enter the address to see the [Peer] block.",
                    &theme,
                ));
            }
            None => {}
        }
        body = body.children(self.error.clone().map(|e| error_text(e, &theme)));

        let ok = button(
            "dev-done",
            if self.saved { "Done" } else { "Save" },
            ButtonKind::Primary,
            &theme,
        )
        .on_click(cx.listener(|this, _, _, cx| this.done(cx)));
        let later = (!self.saved).then(|| {
            button("dev-later", "Later", ButtonKind::Secondary, &theme)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed)))
        });
        backdrop().child(
            modal_panel(520.0, &theme)
                .child(div().id("net-device-body").overflow_y_scroll().child(body))
                .child(
                    modal_footer(&theme)
                        .child(div().flex_1())
                        .children(later)
                        .child(ok),
                ),
        )
    }
}
