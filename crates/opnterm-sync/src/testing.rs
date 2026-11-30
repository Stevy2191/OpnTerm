// SPDX-License-Identifier: GPL-3.0-or-later
//! Test helpers (feature `test-util`, never enabled in the app): a
//! transport wrapper that records every request, and the check that no
//! secret appears in anything the client sent.

use std::sync::Mutex;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
use serde_json::Value;

use crate::{Method, SyncError, Transport};

#[derive(Clone, Debug)]
pub struct Recorded {
    pub method: Method,
    pub path: String,
    pub body: Option<Value>,
    pub bearer: Option<String>,
}

/// Wraps a transport and records each request before sending it.
pub struct Recording<T> {
    inner: T,
    seen: Mutex<Vec<Recorded>>,
}

impl<T> Recording<T> {
    pub fn new(inner: T) -> Self {
        Recording {
            inner,
            seen: Mutex::new(Vec::new()),
        }
    }

    pub fn requests(&self) -> Vec<Recorded> {
        self.seen.lock().unwrap().clone()
    }
}

impl<T: Transport> Transport for Recording<T> {
    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
        bearer: Option<&str>,
    ) -> Result<(u16, Value), SyncError> {
        self.seen.lock().unwrap().push(Recorded {
            method,
            path: path.into(),
            body: body.clone(),
            bearer: bearer.map(str::to_string),
        });
        self.inner.send(method, path, body, bearer).await
    }
}

fn hex(b: &[u8], upper: bool) -> String {
    b.iter()
        .map(|x| {
            if upper {
                format!("{x:02X}")
            } else {
                format!("{x:02x}")
            }
        })
        .collect()
}

/// Text forms a byte secret could take in a JSON body.
pub fn text_forms(secret: &[u8]) -> Vec<String> {
    let mut v = vec![
        hex(secret, false),
        hex(secret, true),
        STANDARD.encode(secret),
        STANDARD_NO_PAD.encode(secret),
        URL_SAFE.encode(secret),
        URL_SAFE_NO_PAD.encode(secret),
        serde_json::to_string(secret).unwrap(),
    ];
    if let Ok(s) = std::str::from_utf8(secret) {
        v.push(s.to_string());
        v.push(serde_json::to_string(s).unwrap());
    }
    v
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle)
}

/// Every string leaf in `v`, plus the bytes each one base64-decodes to (and,
/// when those bytes are JSON, its leaves too).
fn blobs(v: &Value, out: &mut Vec<Vec<u8>>) {
    match v {
        Value::String(s) => {
            out.push(s.as_bytes().to_vec());
            for engine in [&URL_SAFE_NO_PAD, &STANDARD, &URL_SAFE, &STANDARD_NO_PAD] {
                if let Ok(b) = engine.decode(s) {
                    if let Ok(inner) = serde_json::from_slice::<Value>(&b) {
                        out.push(serde_json::to_vec(&inner).unwrap());
                        blobs(&inner, out);
                    }
                    out.push(b);
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| blobs(x, out)),
        Value::Object(o) => o.values().for_each(|x| blobs(x, out)),
        _ => {}
    }
}

/// Asserts that no secret appears in any request: in the path, the bearer
/// token or the body, as raw bytes, hex, base64 (standard and URL-safe,
/// padded or not) or a JSON byte array, including inside base64 fields
/// that decode to JSON (the vault header).
pub fn assert_nothing_secret(requests: &[Recorded], secrets: &[(&str, Vec<u8>)]) {
    assert!(!requests.is_empty());
    for r in requests {
        let text = format!(
            "{} {} {}",
            r.path,
            r.bearer.clone().unwrap_or_default(),
            r.body.as_ref().map(|b| b.to_string()).unwrap_or_default()
        );
        let mut hay = vec![text.into_bytes()];
        if let Some(b) = &r.body {
            blobs(b, &mut hay);
        }
        for (name, secret) in secrets {
            assert!(secret.len() >= 16, "{name} is too short to search for");
            for h in &hay {
                assert!(
                    !contains(h, secret),
                    "{name} (raw) found in {} {}",
                    r.path,
                    String::from_utf8_lossy(h)
                );
                for form in text_forms(secret) {
                    assert!(
                        !contains(h, form.as_bytes()),
                        "{name} ({form}) found in {}",
                        r.path
                    );
                }
            }
        }
    }
}
