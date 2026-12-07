// SPDX-License-Identifier: GPL-3.0-or-later
//! How requests reach the server: [`HttpTransport`] in the app, a fake in
//! tests.

use std::future::Future;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

use opnterm_proto::paths;
#[cfg(not(target_arch = "wasm32"))]
use opnterm_proto::{API_VERSION, API_VERSION_HEADER};
use serde_json::Value;

use crate::SyncError;
#[cfg(not(target_arch = "wasm32"))]
use crate::USER_AGENT;
#[cfg(not(target_arch = "wasm32"))]
use crate::address::{ServerAddress, UrlSecurity};

#[cfg(not(target_arch = "wasm32"))]
const TIMEOUT: Duration = Duration::from_secs(15);

/// Where Android keeps its trusted CA certificates: the updatable store
/// (Android 14 and later) and the system's own.
#[cfg(not(target_arch = "wasm32"))]
const ANDROID_CA_DIRS: [&str; 2] = [
    "/apex/com.android.conscrypt/cacerts",
    "/system/etc/security/cacerts",
];

/// Android's trusted CAs, read once. The platform lookup reqwest uses finds
/// none there, so every HTTPS server would fail with "UnknownIssuer".
#[cfg(not(target_arch = "wasm32"))]
fn android_roots() -> &'static [reqwest::Certificate] {
    static ROOTS: std::sync::OnceLock<Vec<reqwest::Certificate>> = std::sync::OnceLock::new();
    ROOTS.get_or_init(|| {
        ANDROID_CA_DIRS
            .iter()
            .map(|d| roots_in(std::path::Path::new(d)))
            .find(|v| !v.is_empty())
            .unwrap_or_default()
    })
}

/// The certificates in `dir`: one PEM file each (Android's `<hash>.0`
/// files have a text dump after the PEM block, which is skipped).
#[cfg(not(target_arch = "wasm32"))]
fn roots_in(dir: &std::path::Path) -> Vec<reqwest::Certificate> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| std::fs::read(e.path()).ok())
        .filter_map(|pem| reqwest::Certificate::from_pem(&pem).ok())
        .collect()
}
/// No API answer is bigger: a full pull page is at most 3 MiB of raw
/// ciphertext, about 4 MiB as base64 in JSON.
pub const MAX_RESPONSE: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Put,
    Delete,
}

/// Sends one JSON request. Returns the HTTP status and the JSON body
/// (`Value::Null` for an empty body). A body that is not JSON is an error
/// only for the caller to judge (see [`crate::ServerClient`]): it comes back
/// as a string value.
pub trait Transport: Send + Sync {
    fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
        bearer: Option<&str>,
    ) -> impl Future<Output = Result<(u16, Value), SyncError>> + Send;
}

/// reqwest over rustls. HTTPS only, except plain HTTP to this computer, or
/// to a local-network host after the user confirmed the warning. Redirects
/// are not followed (a redirect could carry the request to another host).
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
pub struct HttpTransport {
    base: String,
    client: reqwest::Client,
}

#[cfg(not(target_arch = "wasm32"))]
impl std::fmt::Debug for HttpTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpTransport")
            .field("base", &self.base)
            .finish()
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl HttpTransport {
    /// A transport for `address`. `plain_http_confirmed`: the user accepted
    /// the warning for plain HTTP to a local-network host
    /// ([`UrlSecurity::PlainHttp`]). Plain HTTP to an internet host is
    /// always refused.
    pub fn new(address: &ServerAddress, plain_http_confirmed: bool) -> Result<Self, SyncError> {
        let security = address.security();
        let allowed = match security {
            UrlSecurity::Https | UrlSecurity::LocalHttp => true,
            UrlSecurity::PlainHttp => plain_http_confirmed,
            UrlSecurity::PublicHttp => false,
        };
        if !allowed {
            return Err(SyncError::BadUrl);
        }
        let mut builder = reqwest::Client::builder();
        // Android keeps its trusted CAs where the platform lookup does not
        // look: add them (the system's, and the updatable store).
        if cfg!(target_os = "android") {
            for cert in android_roots() {
                builder = builder.add_root_certificate(cert.clone());
            }
        }
        let client = builder
            .timeout(TIMEOUT)
            .connect_timeout(TIMEOUT)
            .user_agent(USER_AGENT)
            .redirect(reqwest::redirect::Policy::none())
            .https_only(security == UrlSecurity::Https)
            .build()
            .map_err(|e| SyncError::Network(e.to_string()))?;
        Ok(HttpTransport {
            base: address.base.clone(),
            client,
        })
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    /// Opens the WebSocket at `path` (with its query) on the same terms as
    /// API calls: the same address, TLS and HTTPS rules. The handshake is
    /// a plain HTTP/1.1 upgrade on this client's connection.
    pub async fn websocket(
        &self,
        path: &str,
    ) -> Result<tokio_tungstenite::WebSocketStream<reqwest::Upgraded>, crate::attach::WsRefused>
    {
        use tokio_tungstenite::tungstenite::handshake::client::generate_key;
        use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
        use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};
        let key = generate_key();
        let res = self
            .client
            .get(format!("{}{path}", self.base))
            .header(reqwest::header::CONNECTION, "Upgrade")
            .header(reqwest::header::UPGRADE, "websocket")
            .header("Sec-WebSocket-Version", "13")
            .header("Sec-WebSocket-Key", &key)
            .send()
            .await
            .map_err(|e| crate::attach::WsRefused::Network(network_text(e)))?;
        if res.status() != reqwest::StatusCode::SWITCHING_PROTOCOLS {
            return Err(crate::attach::WsRefused::Status(res.status().as_u16()));
        }
        let accept = res
            .headers()
            .get("Sec-WebSocket-Accept")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        if accept.as_deref() != Some(derive_accept_key(key.as_bytes()).as_str()) {
            return Err(crate::attach::WsRefused::Network(
                "the server did not accept the WebSocket".into(),
            ));
        }
        let io = res
            .upgrade()
            .await
            .map_err(|e| crate::attach::WsRefused::Network(network_text(e)))?;
        let mut config = WebSocketConfig::default();
        config.max_message_size = Some(1024 * 1024);
        Ok(
            tokio_tungstenite::WebSocketStream::from_raw_socket(io, Role::Client, Some(config))
                .await,
        )
    }
}

/// How long a request to `path` may take, in seconds: starting a server
/// session connects to the host (through any jump hosts) and signs in
/// first, so it gets longer.
pub fn request_timeout_secs(path: &str) -> u64 {
    if path == paths::SERVER_SESSIONS_START {
        60
    } else {
        15
    }
}

/// Whether `path` must carry the API version header (every `/v1` call
/// except `GET /v1/info`, which says which versions the server speaks).
pub fn needs_version_header(path: &str) -> bool {
    path.starts_with("/v1/") && path != paths::INFO
}

#[cfg(not(target_arch = "wasm32"))]
/// Describes a reqwest error without the URL (it holds no secret, but
/// keeps messages short).
fn network_text(e: reqwest::Error) -> String {
    let e = e.without_url();
    if e.is_timeout() {
        "the server did not answer in time".into()
    } else if e.is_connect() {
        let mut s = String::from("could not connect");
        let mut src = std::error::Error::source(&e);
        while let Some(inner) = src {
            s = format!("could not connect: {inner}");
            src = inner.source();
        }
        // rustls reading a plain-HTTP answer.
        if s.contains("InvalidContentType") {
            return "the server does not answer over HTTPS at this address".into();
        }
        s
    } else {
        e.to_string()
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Transport for HttpTransport {
    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
        bearer: Option<&str>,
    ) -> Result<(u16, Value), SyncError> {
        let url = format!("{}{path}", self.base);
        let mut req = match method {
            Method::Get => self.client.get(&url),
            Method::Post => self.client.post(&url),
            Method::Put => self.client.put(&url),
            Method::Delete => self.client.delete(&url),
        };
        if needs_version_header(path) {
            req = req.header(API_VERSION_HEADER, API_VERSION.to_string());
        }
        if let Some(token) = bearer {
            req = req.bearer_auth(token);
        }
        if let Some(body) = body {
            req = req.json(&body);
        }
        let res = req
            .timeout(Duration::from_secs(request_timeout_secs(path)))
            .send()
            .await
            .map_err(|e| SyncError::Network(network_text(e)))?;
        let status = res.status().as_u16();
        let mut res = res;
        let mut bytes = Vec::new();
        while let Some(chunk) = res
            .chunk()
            .await
            .map_err(|e| SyncError::Network(network_text(e)))?
        {
            if bytes.len() + chunk.len() > MAX_RESPONSE {
                return Err(SyncError::Protocol("response too large".into()));
            }
            bytes.extend_from_slice(&chunk);
        }
        let value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes)
                .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
        };
        Ok((status, value))
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod android_roots_tests {
    use super::*;

    #[test]
    fn reads_a_ca_folder() {
        // Linux's CA folder has the same one-PEM-per-file layout (macOS
        // keeps its CAs in the keychain, its folder is empty).
        if cfg!(target_os = "linux") && std::path::Path::new("/etc/ssl/certs").is_dir() {
            let n = roots_in(std::path::Path::new("/etc/ssl/certs"));
            assert!(n.len() > 10, "{}", n.len());
        }
        assert!(roots_in(std::path::Path::new("/no/such/folder")).is_empty());
    }
}
