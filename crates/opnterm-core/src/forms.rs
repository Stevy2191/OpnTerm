// SPDX-License-Identifier: GPL-3.0-or-later
use crate::ids::{CredentialId, FolderId, WorkspaceId};
use crate::inherit::{InheritField, Source, folder_chain, resolve, source_label};
use crate::model::{
    Credential, CredentialChoice, CredentialKind, Folder, Host, HostSettings, Inheritable,
    Protocol, WinRmLink, Workspace,
};
use crate::order::OrderKey;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldError {
    NameRequired,
    AddressRequired,
    PortInvalid,
    ProtocolNotAvailable,
    /// A PowerShell host with a key or an agent.
    PasswordNeeded,
}

#[derive(Clone, Debug)]
pub struct HostForm {
    pub name: String,
    pub address: String,
    /// Empty means "use the protocol default".
    pub port: String,
    pub protocol: Protocol,
    pub folder: Option<FolderId>,
    pub settings: HostSettings,
    pub port_touched: bool,
}

impl HostForm {
    pub fn new_in(folder: Option<FolderId>) -> Self {
        let protocol = Protocol::Ssh;
        Self {
            name: String::new(),
            address: String::new(),
            port: port_text(protocol, WinRmLink::default()),
            protocol,
            folder,
            settings: HostSettings::default(),
            port_touched: false,
        }
    }

    pub fn from_host(h: &Host) -> Self {
        Self {
            name: h.name.clone(),
            address: h.address.clone(),
            port: h.port.map(|p| p.to_string()).unwrap_or_default(),
            protocol: h.protocol,
            folder: h.folder,
            settings: h.settings.clone(),
            port_touched: h.port.is_some(),
        }
    }

    /// "Duplicate…": a new host like `h`, named "<name> copy", in the same
    /// folder. A credential of its own is copied under a new id, and its
    /// forwards do not start on their own (they would clash with `h`'s).
    pub fn duplicate_of(h: &Host) -> Self {
        let mut f = Self::from_host(h);
        f.name = copy_name(&h.name);
        f.settings.start_tunnels = false;
        f.settings.serial_auto_open = false;
        if let CredentialChoice::Own(c) = &mut f.settings.credential {
            c.id = CredentialId::new();
        }
        f
    }

    /// Changes the protocol; the port follows the protocol default until edited.
    pub fn set_protocol(&mut self, p: Protocol) {
        self.protocol = p;
        self.follow_port();
    }

    /// Changes what carries a PowerShell host's sessions. The port follows
    /// until edited, and also when it is the one of the link before: a saved
    /// host's port counts as edited.
    pub fn set_winrm_link(&mut self, link: WinRmLink) {
        if self.port.trim() == self.settings.winrm.port().to_string() {
            self.port_touched = false;
        }
        self.settings.winrm = link;
        self.follow_port();
    }

    fn follow_port(&mut self) {
        if !self.port_touched {
            self.port = port_text(self.protocol, self.settings.winrm);
        }
    }

    /// What is wrong with the credential for this protocol. `creds`: the
    /// saved ones; one that is not among them is not judged.
    pub fn sign_in_error(&self, creds: &[Credential]) -> Option<FieldError> {
        let kind = match &self.settings.credential {
            CredentialChoice::Own(c) => &c.kind,
            CredentialChoice::Saved(id) => &creds.iter().find(|c| c.id == *id)?.kind,
            CredentialChoice::Inherit => return None,
        };
        let key = matches!(
            kind,
            CredentialKind::VaultKey { .. } | CredentialKind::Agent { .. }
        );
        (self.protocol == Protocol::WinRm && key).then_some(FieldError::PasswordNeeded)
    }

    pub fn validate(&self) -> Vec<FieldError> {
        let mut errs = Vec::new();
        if self.name.trim().is_empty() {
            errs.push(FieldError::NameRequired);
        }
        if self.protocol != Protocol::Serial && self.address.trim().is_empty() {
            errs.push(FieldError::AddressRequired);
        }
        if self.parse_port().is_err() {
            errs.push(FieldError::PortInvalid);
        }
        if !self.protocol.available_in_this_release() {
            errs.push(FieldError::ProtocolNotAvailable);
        }
        errs.extend(self.sign_in_error(&[]));
        errs
    }

    fn parse_port(&self) -> Result<Option<u16>, ()> {
        let t = self.port.trim();
        if t.is_empty() {
            return Ok(None);
        }
        match t.parse::<u16>() {
            Ok(p) if p >= 1 => Ok(Some(p)),
            _ => Err(()),
        }
    }

    /// Builds the host. With `base`, id and order key are kept; otherwise a new id
    /// and a placeholder order key (the caller sets the real one via sidebar planning).
    pub fn to_host(
        &self,
        base: Option<&Host>,
        workspace: WorkspaceId,
    ) -> Result<Host, Vec<FieldError>> {
        let errs = self.validate();
        if !errs.is_empty() {
            return Err(errs);
        }
        let port = self
            .parse_port()
            .map_err(|()| vec![FieldError::PortInvalid])?;
        let (id, order_key) = match base {
            Some(b) => (b.id, b.order_key.clone()),
            None => (Default::default(), OrderKey::first()),
        };
        Ok(Host {
            id,
            workspace,
            folder: self.folder,
            name: self.name.trim().to_string(),
            protocol: self.protocol,
            address: self.address.trim().to_string(),
            port,
            order_key,
            settings: self.settings.clone(),
        })
    }
}

/// The name of a copy: "web" becomes "web copy".
pub fn copy_name(name: &str) -> String {
    format!("{} copy", name.trim())
}

fn port_text(p: Protocol, link: WinRmLink) -> String {
    let port = match p {
        Protocol::WinRm => Some(link.port()),
        p => p.default_port(),
    };
    port.map(|p| p.to_string()).unwrap_or_default()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CredentialFieldError {
    NameRequired,
    /// A password credential needs a password (unless one is stored).
    PasswordRequired,
    /// A key credential needs a private key (unless one is stored).
    KeyRequired,
}

impl CredentialFieldError {
    pub fn message(self) -> &'static str {
        match self {
            Self::NameRequired => "Enter a name.",
            Self::PasswordRequired => "Enter the password.",
            Self::KeyRequired => "Paste the private key.",
        }
    }
}

impl FieldError {
    pub fn message(self) -> &'static str {
        match self {
            Self::NameRequired => "Enter a name.",
            Self::AddressRequired => "Enter an address.",
            Self::PortInvalid => "The port must be a number from 1 to 65535.",
            Self::ProtocolNotAvailable => "This protocol is coming in a later release.",
            Self::PasswordNeeded => "PowerShell hosts sign in with a password.",
        }
    }
}

#[derive(Clone, Debug)]
pub struct CredentialForm {
    pub name: String,
    pub username: String,
    pub domain: String,
    pub kind: CredentialKind,
}

impl CredentialForm {
    pub fn validate(&self) -> Vec<CredentialFieldError> {
        if self.name.trim().is_empty() {
            vec![CredentialFieldError::NameRequired]
        } else {
            Vec::new()
        }
    }

    /// Splits `DOMAIN\user` into domain + username when no domain is set.
    /// `user@domain` is left as-is.
    pub fn normalize(&mut self) {
        self.name = self.name.trim().to_string();
        self.username = self.username.trim().to_string();
        self.domain = self.domain.trim().to_string();
        if self.domain.is_empty()
            && self.username.matches('\\').count() == 1
            && let Some((d, u)) = self.username.split_once('\\')
            && !d.is_empty()
            && !u.is_empty()
        {
            let (d, u) = (d.to_string(), u.to_string());
            self.domain = d;
            self.username = u;
        }
    }
}

/// Text for the editor's inheritance hint, e.g. "From folder “Network”".
pub fn inherited_hint(
    host: &Host,
    field: InheritField,
    folders: &[Folder],
    workspace: &Workspace,
    creds: &[Credential],
) -> String {
    let chain = folder_chain(folders, host.folder);
    let e = resolve(host, &chain, workspace, creds);
    let source: Source = match field {
        InheritField::Credential => e.credential.source,
        InheritField::DeviceProfile => e.device_profile.source,
        InheritField::Route => e.route.source,
        InheritField::Algorithms => e.algorithms.source,
        InheritField::Keepalive => e.keepalive_secs.source,
        InheritField::Scrollback => e.scrollback.source,
        InheritField::FontSize => e.font_size.source,
        InheritField::LogSession => e.log_session.source,
        InheritField::Tmux => e.tmux.source,
        InheritField::SudoAutofill => e.sudo_autofill.source,
        InheritField::Metrics => e.metrics.source,
        InheritField::JumpHost => e.jump_host.source,
        InheritField::ProxyCommand => e.proxy_command.source,
        InheritField::Network => e.network.source,
        InheritField::IgnoreMounts => e.ignore_mounts.source,
        InheritField::KeepaliveMaxMisses => e.keepalive_max_misses.source,
        InheritField::AgentForwarding => e.agent_forwarding.source,
        InheritField::UseAgent => e.use_agent.source,
        InheritField::CommandHistory => e.command_history.source,
        InheritField::OnDrop => e.on_drop.source,
        InheritField::OnExit => e.on_exit.source,
        InheritField::StartupSnippet => e.startup_snippet.source,
        InheritField::ConfigSave => e.config_save.source,
        InheritField::SuAutofill => e.su_autofill.source,
        InheritField::StatusCheckSecs => e.status_check_secs.source,
        InheritField::MainMount => e.main_mount.source,
        InheritField::ContainerAlerts => e.container_alerts.source,
        InheritField::JobAlerts => e.job_alerts.source,
        InheritField::SerialLine => e.serial_line.source,
    };
    source_label(&source, folders)
}

/// A number field holds something that is not an accepted number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidNumber;

/// Parses an inheritable field: empty text inherits.
pub fn parse_inheritable<T: std::str::FromStr>(
    text: &str,
) -> Result<Inheritable<T>, InvalidNumber> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(Inheritable::Inherit);
    }
    t.parse().map(Inheritable::Value).map_err(|_| InvalidNumber)
}

/// Text for an inheritable field: empty when inherited.
pub fn inheritable_text<T: std::fmt::Display>(v: &Inheritable<T>) -> String {
    match v {
        Inheritable::Inherit => String::new(),
        Inheritable::Value(v) => v.to_string(),
    }
}

/// Scrollback lines accepted by the editor.
pub const SCROLLBACK_RANGE: std::ops::RangeInclusive<u32> = 0..=1_000_000;
/// Terminal font sizes accepted by the editor (points).
pub const FONT_SIZE_RANGE: std::ops::RangeInclusive<f32> = 6.0..=72.0;

pub fn parse_scrollback(text: &str) -> Result<Inheritable<u32>, InvalidNumber> {
    match parse_inheritable::<u32>(text)? {
        Inheritable::Value(v) if !SCROLLBACK_RANGE.contains(&v) => Err(InvalidNumber),
        v => Ok(v),
    }
}

pub fn parse_font_size(text: &str) -> Result<Inheritable<f32>, InvalidNumber> {
    match parse_inheritable::<f32>(text)? {
        Inheritable::Value(v) if !FONT_SIZE_RANGE.contains(&v) => Err(InvalidNumber),
        v => Ok(v),
    }
}

/// "Give up after": missed keepalive replies, 1 or more (0 would silently
/// mean the library's own default).
pub fn parse_misses(text: &str) -> Result<Inheritable<u32>, InvalidNumber> {
    match parse_inheritable::<u32>(text)? {
        Inheritable::Value(0) => Err(InvalidNumber),
        v => Ok(v),
    }
}

/// What an invalid "Give up after" says, on every client.
pub const MISSES_INVALID: &str = "Give up after must be a whole number of 1 or more.";

/// What the Ignore mounts list may not exceed: the server refuses more (see
/// `opnterm_proto::level2`), so every client refuses to save it first.
pub fn ignore_mounts_error(list: &[String]) -> Option<String> {
    use opnterm_proto::level2::{MAX_IGNORE_ENTRIES, MAX_IGNORE_LEN};
    let entries = list.iter().filter(|e| !e.trim().is_empty());
    if entries.clone().count() > MAX_IGNORE_ENTRIES {
        return Some(format!(
            "Ignore mounts: at most {MAX_IGNORE_ENTRIES} entries."
        ));
    }
    if entries.into_iter().any(|e| e.trim().len() > MAX_IGNORE_LEN) {
        return Some(format!(
            "Ignore mounts: an entry is longer than {MAX_IGNORE_LEN} characters."
        ));
    }
    None
}

/// Whether `name` is a valid environment variable name.
pub fn valid_env_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `NAME=value` as an environment variable, or what is wrong with it.
pub fn parse_env(text: &str) -> Result<(String, String), &'static str> {
    let Some((name, value)) = text.trim().split_once('=') else {
        return Err("Write a variable as NAME=value.");
    };
    let name = name.trim();
    if !valid_env_name(name) {
        return Err("A variable name has letters, digits and underscores only.");
    }
    Ok((name.to_string(), value.to_string()))
}

/// The main disk the text says: a mount, or what was set before when the
/// text is empty (`kept_none`: an explicit "the fullest" stays; nothing new
/// is written).
pub fn main_mount_setting(text: &str, kept_none: bool) -> Inheritable<Option<String>> {
    let mount = text.trim();
    if !mount.is_empty() {
        Inheritable::Value(Some(mount.to_string()))
    } else if kept_none {
        Inheritable::Value(None)
    } else {
        Inheritable::Inherit
    }
}

#[cfg(test)]
mod editor_text_tests {
    use super::*;

    #[test]
    fn give_up_after_needs_one_or_more() {
        assert_eq!(parse_misses(""), Ok(Inheritable::Inherit));
        assert_eq!(parse_misses("3"), Ok(Inheritable::Value(3)));
        assert!(parse_misses("0").is_err());
        assert!(parse_misses("x").is_err());
    }

    #[test]
    fn ignore_mounts_limits() {
        let ok: Vec<String> = (0..64).map(|i| format!("/m{i}")).collect();
        assert_eq!(ignore_mounts_error(&ok), None);
        let mut many = ok.clone();
        many.push("/one-more".into());
        assert_eq!(
            ignore_mounts_error(&many).as_deref(),
            Some("Ignore mounts: at most 64 entries.")
        );
        assert_eq!(ignore_mounts_error(&["x".repeat(4096)]), None);
        assert_eq!(
            ignore_mounts_error(&["x".repeat(4097)]).as_deref(),
            Some("Ignore mounts: an entry is longer than 4096 characters.")
        );
        // Blank entries are dropped on save, so they do not count.
        let mut blanks = ok;
        blanks.extend(["".into(), "  ".into()]);
        assert_eq!(ignore_mounts_error(&blanks), None);
    }

    #[test]
    fn env_names_are_checked() {
        assert_eq!(parse_env(" A_1 = v "), Ok(("A_1".into(), " v".into())));
        assert!(parse_env("1A=v").is_err());
        assert!(parse_env("A B=v").is_err());
        assert!(parse_env("novalue").is_err());
        assert_eq!(main_mount_setting(" ", true), Inheritable::Value(None));
        assert_eq!(main_mount_setting("", false), Inheritable::Inherit);
        assert_eq!(
            main_mount_setting(" /d ", false),
            Inheritable::Value(Some("/d".into()))
        );
    }
}
