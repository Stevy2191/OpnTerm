// SPDX-License-Identifier: GPL-3.0-or-later
//! [`Transport`] over the browser's `fetch`.

use std::future::Future;

use opnterm_proto::{API_VERSION, API_VERSION_HEADER};
use opnterm_sync::{MAX_RESPONSE, Method, SyncError, Transport, needs_version_header};
use send_wrapper::SendWrapper;
use serde_json::Value;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    AbortController, AbortSignal, Headers, ReadableStreamDefaultReader, Request, RequestInit,
    RequestRedirect, Response,
};

/// Talks to the server that served the page (same origin), so the browser's
/// own TLS and origin rules apply and no other server can be reached.
#[derive(Clone, Debug, Default)]
pub struct FetchTransport {
    /// Prefix for API paths: empty for the page's own origin.
    base: String,
}

impl FetchTransport {
    /// The server the page came from.
    pub fn same_origin() -> Self {
        FetchTransport::default()
    }
}

impl Transport for FetchTransport {
    fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
        bearer: Option<&str>,
    ) -> impl Future<Output = Result<(u16, Value), SyncError>> + Send {
        let url = format!("{}{path}", self.base);
        let version = needs_version_header(path);
        let bearer = bearer.map(str::to_string);
        let timeout_ms = opnterm_sync::request_timeout_secs(path) as u32 * 1000;
        // The page has a single thread, so the future never moves.
        SendWrapper::new(send(method, url, version, body, bearer, timeout_ms))
    }
}

fn network(e: JsValue) -> SyncError {
    let text = e
        .dyn_ref::<js_sys::Error>()
        .map(|e| String::from(e.message()))
        .unwrap_or_else(|| "could not reach the server".into());
    if text.contains("timed out") || text.contains("aborted") {
        SyncError::Network("the server did not answer in time".into())
    } else {
        SyncError::Network(text)
    }
}

async fn send(
    method: Method,
    url: String,
    version: bool,
    body: Option<Value>,
    bearer: Option<String>,
    timeout_ms: u32,
) -> Result<(u16, Value), SyncError> {
    let headers = Headers::new().map_err(network)?;
    if version {
        headers
            .set(API_VERSION_HEADER, &API_VERSION.to_string())
            .map_err(network)?;
    }
    if let Some(token) = bearer {
        headers
            .set("Authorization", &format!("Bearer {token}"))
            .map_err(network)?;
    }
    let init = RequestInit::new();
    init.set_method(match method {
        Method::Get => "GET",
        Method::Post => "POST",
        Method::Put => "PUT",
        Method::Delete => "DELETE",
    });
    // A redirect could carry the request (and the token) elsewhere.
    init.set_redirect(RequestRedirect::Error);
    init.set_signal(Some(&AbortSignal::timeout_with_u32(timeout_ms)));
    if let Some(body) = body {
        headers
            .set("Content-Type", "application/json")
            .map_err(network)?;
        let text = serde_json::to_string(&body).map_err(|e| SyncError::Protocol(e.to_string()))?;
        init.set_body(&JsValue::from_str(&text));
    }
    init.set_headers(&headers);
    let request = Request::new_with_str_and_init(&url, &init).map_err(network)?;
    let window = web_sys::window().ok_or_else(|| SyncError::Network("no window".into()))?;
    let response: Response = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(network)?
        .dyn_into()
        .map_err(network)?;
    let status = response.status();
    let too_large = || SyncError::Protocol("response too large".into());
    if let Some(len) = response
        .headers()
        .get("Content-Length")
        .ok()
        .flatten()
        .and_then(|l| l.parse::<usize>().ok())
        && len > MAX_RESPONSE
    {
        return Err(too_large());
    }
    let buf = JsFuture::from(response.array_buffer().map_err(network)?)
        .await
        .map_err(network)?;
    let bytes = js_sys::Uint8Array::new(&buf);
    if bytes.length() as usize > MAX_RESPONSE {
        return Err(too_large());
    }
    let bytes = bytes.to_vec();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
    };
    Ok((status, value))
}

/// Sends a request that outlives the page (`keepalive`), with the access
/// token as it is now, and doesn't wait for the answer: for the page
/// closing (#116: its tabs' sessions on the server end). Best effort: an
/// expired token is refused, and the server ends the session later.
pub fn send_on_unload(method: Method, path: &str, bearer: &str) {
    let Ok(headers) = Headers::new() else { return };
    if needs_version_header(path) {
        let _ = headers.set(API_VERSION_HEADER, &API_VERSION.to_string());
    }
    let _ = headers.set("Authorization", &format!("Bearer {bearer}"));
    let init = RequestInit::new();
    init.set_method(match method {
        Method::Get => "GET",
        Method::Post => "POST",
        Method::Put => "PUT",
        Method::Delete => "DELETE",
    });
    init.set_redirect(RequestRedirect::Error);
    // `keepalive` (the request outlives the page); web-sys has it only
    // behind its unstable flag.
    let _ = js_sys::Reflect::set(&init, &"keepalive".into(), &JsValue::TRUE);
    init.set_headers(&headers);
    let Ok(request) = Request::new_with_str_and_init(path, &init) else {
        return;
    };
    if let Some(window) = web_sys::window() {
        // The promise is dropped: the page is going away.
        let _ = window.fetch_with_request(&request);
    }
}

/// An answer read as it comes. Dropping it closes the request.
pub(crate) struct Streaming {
    reader: ReadableStreamDefaultReader,
    _abort: AbortOnDrop,
}

struct AbortOnDrop(AbortController);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Streaming {
    /// The next piece, or `None` at the end.
    pub(crate) async fn next(&mut self) -> Result<Option<Vec<u8>>, SyncError> {
        let read = JsFuture::from(self.reader.read()).await.map_err(network)?;
        let get = |name: &str| js_sys::Reflect::get(&read, &name.into()).map_err(network);
        if get("done")?.is_truthy() {
            return Ok(None);
        }
        Ok(Some(js_sys::Uint8Array::new(&get("value")?).to_vec()))
    }
}

/// POSTs `body` for an answer that comes bit by bit and may take any time.
/// A refusal is the error it says. Dropping the future closes the request.
pub(crate) async fn post_streaming(
    path: &str,
    body: &impl serde::Serialize,
    bearer: &str,
) -> Result<Streaming, SyncError> {
    let headers = Headers::new().map_err(network)?;
    for (name, value) in [
        (API_VERSION_HEADER, API_VERSION.to_string()),
        ("Authorization", format!("Bearer {bearer}")),
        ("Content-Type", "application/json".into()),
    ] {
        headers.set(name, &value).map_err(network)?;
    }
    let text = serde_json::to_string(body).map_err(|e| SyncError::Protocol(e.to_string()))?;
    let abort = AbortOnDrop(AbortController::new().map_err(network)?);
    let init = RequestInit::new();
    init.set_method("POST");
    init.set_redirect(RequestRedirect::Error);
    init.set_signal(Some(&abort.0.signal()));
    init.set_body(&JsValue::from_str(&text));
    init.set_headers(&headers);
    let request = Request::new_with_str_and_init(path, &init).map_err(network)?;
    let window = web_sys::window().ok_or_else(|| SyncError::Network("no window".into()))?;
    let response: Response = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(network)?
        .dyn_into()
        .map_err(network)?;
    if !response.ok() {
        let text = JsFuture::from(response.text().map_err(network)?)
            .await
            .map_err(network)?;
        let said = text
            .as_string()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null);
        return Err(opnterm_sync::error_of(response.status(), said));
    }
    let reader = response
        .body()
        .ok_or_else(|| SyncError::Protocol("an empty answer".into()))?
        .get_reader()
        .dyn_into()
        .map_err(|e| network(e.into()))?;
    Ok(Streaming {
        reader,
        _abort: abort,
    })
}
