// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
//! Shared wire types for the OpnTerm sync server API (client and server).

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use uuid::Uuid;

pub const API_VERSION: u32 = 1;
/// Sent by the client on every /v1 request except GET /v1/info.
pub const API_VERSION_HEADER: &str = "OpnTerm-Api";

pub mod paths {
    pub const INFO: &str = "/v1/info";
    pub const PRELOGIN: &str = "/v1/prelogin";
    pub const REGISTER: &str = "/v1/register";
    pub const LOGIN: &str = "/v1/login";
    pub const LOGIN_TOTP: &str = "/v1/login/totp";
    pub const TOKEN_REFRESH: &str = "/v1/token/refresh";
    pub const LOGOUT: &str = "/v1/logout";
    pub const ACCOUNT_VAULT: &str = "/v1/account/vault";
    pub const ACCOUNT_PASSWORD: &str = "/v1/account/password";
    pub const TOTP_SETUP: &str = "/v1/account/totp/setup";
    pub const TOTP_CONFIRM: &str = "/v1/account/totp/confirm";
    pub const TOTP_DISABLE: &str = "/v1/account/totp/disable";
    pub const ADMIN_SETTINGS: &str = "/v1/admin/settings";
    pub const ADMIN_INVITES: &str = "/v1/admin/invites";
    pub const ADMIN_USERS: &str = "/v1/admin/users";
    pub const HEALTHZ: &str = "/healthz";
    pub const SETUP_PAGE: &str = "/setup/";
    pub const INVITE_PAGE: &str = "/invite/";
    /// `GET` pulls items (`?since=&limit=`, see `PullQuery`), `POST` pushes them.
    pub const SYNC_ITEMS: &str = "/v1/sync/items";

    pub fn admin_user_disable(id: impl std::fmt::Display) -> String {
        format!("/v1/admin/users/{id}/disable")
    }
}

/// Binary field, serialized as URL-safe base64 without padding.
/// `Debug` prints only the length, never the contents.
#[derive(Clone, PartialEq, Eq)]
pub struct B64(pub Vec<u8>);

impl std::fmt::Debug for B64 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "B64(<{} bytes>)", self.0.len())
    }
}

impl B64 {
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Serialize for B64 {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&URL_SAFE_NO_PAD.encode(&self.0))
    }
}

impl<'de> Deserialize<'de> for B64 {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        URL_SAFE_NO_PAD
            .decode(s.as_bytes())
            .map(B64)
            .map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KdfParamsWire {
    pub m_kib: u32,
    pub t: u32,
    pub p: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InfoResponse {
    pub server_version: String,
    pub api_version: u32,
    pub registration_open: bool,
    pub setup_needed: bool,
    pub require_2fa: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PreloginRequest {
    pub email: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PreloginResponse {
    pub salt: B64,
    pub kdf: KdfParamsWire,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegisterRequest {
    pub email: String,
    pub auth_key: B64,
    pub salt: B64,
    pub kdf: KdfParamsWire,
    pub vault_header: B64,
    pub setup_token: Option<String>,
    pub invite_token: Option<String>,
    pub device_name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoginRequest {
    pub email: String,
    pub auth_key: B64,
    pub device_name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum LoginResponse {
    Ok(Tokens),
    TotpRequired { challenge: String },
    TotpSetupRequired { challenge: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TotpLoginRequest {
    pub challenge: String,
    /// 6 digits or a recovery code.
    pub code: String,
}

/// `Debug` redacts both tokens.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Tokens {
    pub access_token: String,
    /// Seconds.
    pub access_expires_in: u64,
    pub refresh_token: String,
    pub user: UserInfo,
}

impl std::fmt::Debug for Tokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tokens")
            .field("access_token", &"<redacted>")
            .field("access_expires_in", &self.access_expires_in)
            .field("refresh_token", &"<redacted>")
            .field("user", &self.user)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UserInfo {
    pub id: Uuid,
    pub email: String,
    pub is_admin: bool,
    pub totp_enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RefreshRequest {
    pub refresh_token: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogoutRequest {
    pub refresh_token: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VaultResponse {
    pub vault_header: B64,
    pub salt: B64,
    pub kdf: KdfParamsWire,
}

/// The server revokes all other sessions of the user on success.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChangePasswordRequest {
    pub current_auth_key: B64,
    pub new_auth_key: B64,
    pub new_salt: B64,
    pub new_kdf: KdfParamsWire,
    pub new_vault_header: B64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TotpSetupRequest {
    /// The setup challenge from sign-in (when the server requires 2FA).
    #[serde(default)]
    pub challenge: Option<String>,
    /// Required with a bearer token: re-authentication, so an access token
    /// alone can't enroll a second factor.
    #[serde(default)]
    pub current_auth_key: Option<B64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TotpSetupResponse {
    pub secret_base32: String,
    pub otpauth_url: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TotpConfirmRequest {
    pub code: String,
    #[serde(default)]
    pub challenge: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TotpConfirmResponse {
    pub recovery_codes: Vec<String>,
    /// Some when confirmed via a setup challenge.
    pub tokens: Option<Tokens>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TotpDisableRequest {
    pub current_auth_key: B64,
    pub code: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdminSettings {
    pub registration_open: bool,
    pub require_2fa: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CreateInviteResponse {
    pub token: String,
    pub url: String,
    /// Unix seconds.
    pub expires_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdminUser {
    pub id: Uuid,
    pub email: String,
    pub is_admin: bool,
    pub totp_enabled: bool,
    pub disabled: bool,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdminUsersResponse {
    pub users: Vec<AdminUser>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DisableUserRequest {
    pub disabled: bool,
}

/// Serializes as `{}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Empty {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    BadRequest,
    Unauthorized,
    InvalidCredentials,
    TotpInvalid,
    Forbidden,
    NotFound,
    RegistrationClosed,
    InviteInvalid,
    SetupTokenInvalid,
    EmailTaken,
    RateLimited,
    AccountDisabled,
    UnsupportedApiVersion,
    TwoFactorRequired,
    Internal,
    /// The account is over its item or storage quota on the server.
    QuotaExceeded,
    /// An item or a request is larger than the server accepts.
    PayloadTooLarge,
    /// Any code this version does not know (sent by a newer server).
    #[serde(other)]
    Unknown,
}

impl ErrorCode {
    pub fn http_status(self) -> u16 {
        match self {
            Self::BadRequest => 400,
            Self::Unauthorized => 401,
            Self::InvalidCredentials => 401,
            Self::TotpInvalid => 401,
            Self::Forbidden => 403,
            Self::NotFound => 404,
            Self::RegistrationClosed => 403,
            Self::InviteInvalid => 400,
            Self::SetupTokenInvalid => 400,
            Self::EmailTaken => 409,
            Self::RateLimited => 429,
            Self::AccountDisabled => 403,
            Self::UnsupportedApiVersion => 400,
            Self::TwoFactorRequired => 403,
            Self::Internal => 500,
            Self::QuotaExceeded => 413,
            Self::PayloadTooLarge => 413,
            Self::Unknown => 500,
        }
    }
}

/// Size limits of encrypted item sync, shared by the server and the app.
pub mod sync_limits {
    /// Largest ciphertext of one item.
    pub const MAX_ITEM_BYTES: usize = 256 * 1024;
    /// Most items in one pull page or one push request.
    pub const PAGE_MAX_ITEMS: usize = 500;
    /// A pull page stops at this much raw ciphertext (always at least one
    /// item); the app splits its pushes the same way.
    pub const PAGE_MAX_BYTES: usize = 3 * 1024 * 1024;
    /// Largest push request body the server reads (base64 and JSON grow
    /// `PAGE_MAX_BYTES` by about 4/3).
    pub const PUSH_BODY_LIMIT: usize = 6 * 1024 * 1024;
    /// Pull page size when the query gives none.
    pub const DEFAULT_PULL_LIMIT: u32 = 500;
}

/// One encrypted item as the server stores it. The server never sees what is
/// inside: kind, names and payload are all in `ciphertext`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncItem {
    pub id: Uuid,
    pub version: u64,
    /// Assigned by the server: the account's revision counter when this
    /// version was stored.
    pub revision: u64,
    pub ciphertext: B64,
}

/// `GET /v1/sync/items?since=<revision>&limit=<n>`: items stored after
/// `since`. `limit` defaults to `DEFAULT_PULL_LIMIT`; the server caps it at
/// `PAGE_MAX_ITEMS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PullQuery {
    pub since: u64,
    pub limit: u32,
}

impl Default for PullQuery {
    fn default() -> Self {
        Self {
            since: 0,
            limit: sync_limits::DEFAULT_PULL_LIMIT,
        }
    }
}

impl PullQuery {
    /// The query string, without the leading `?`.
    pub fn to_query(&self) -> String {
        format!("since={}&limit={}", self.since, self.limit)
    }

    /// Parse a query string (without `?`). Missing keys take their defaults,
    /// unknown keys are ignored; a value that is not a number is an error.
    pub fn parse(query: &str) -> Option<PullQuery> {
        let mut q = PullQuery::default();
        for pair in query.split('&').filter(|p| !p.is_empty()) {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            match k {
                "since" => q.since = v.parse().ok()?,
                "limit" => q.limit = v.parse().ok()?,
                _ => {}
            }
        }
        Some(q)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PullResponse {
    /// Ordered by `revision`, ascending.
    pub items: Vec<SyncItem>,
    /// The account's revision counter when this page was read.
    pub server_revision: u64,
    /// More items follow: pull again with `since` = the last item's revision.
    pub has_more: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PushItem {
    pub id: Uuid,
    /// The version this change was made on; 0 for a new item.
    pub base_version: u64,
    /// Must be greater than `base_version`.
    pub version: u64,
    /// The item is a deletion marker. Used by the server only to count the
    /// account's live items against its quota; the app trusts only what is
    /// inside the ciphertext.
    pub deleted: bool,
    pub ciphertext: B64,
}

/// `POST /v1/sync/items`: at most `PAGE_MAX_ITEMS` items.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PushRequest {
    pub items: Vec<PushItem>,
}

/// The outcome for one pushed item, in request order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PushResult {
    Accepted {
        id: Uuid,
        revision: u64,
    },
    /// The server holds a different version than `base_version`; nothing
    /// was written. `current` is what the server holds.
    Conflict {
        current: SyncItem,
    },
    /// Not stored (`payload_too_large`, `quota_exceeded`, `bad_request`, or
    /// `not_found` for a change based on an item the server does not hold).
    Rejected {
        id: Uuid,
        code: ErrorCode,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PushResponse {
    pub results: Vec<PushResult>,
    /// The account's revision counter after this push.
    pub server_revision: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApiError {
    pub code: ErrorCode,
    pub message: String,
    #[serde(default)]
    pub retry_after: Option<u64>,
}

/// Trim, lowercase and validate an email address; `None` if it is not acceptable.
pub fn normalize_email(s: &str) -> Option<String> {
    let e = s.trim().to_lowercase();
    if e.is_empty() || e.len() > 254 || e.chars().any(char::is_whitespace) {
        return None;
    }
    let (local, domain) = e.split_once('@')?;
    if local.is_empty() || domain.is_empty() || domain.contains('@') {
        return None;
    }
    if !domain.contains('.') || domain.starts_with('.') || domain.ends_with('.') {
        return None;
    }
    Some(e)
}
