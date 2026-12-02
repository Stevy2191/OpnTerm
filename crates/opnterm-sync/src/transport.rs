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
        let client = reqwest::Client::builder()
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
