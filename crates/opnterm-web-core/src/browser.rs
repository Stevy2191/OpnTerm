// SPDX-License-Identifier: GPL-3.0-or-later
//! What the page needs from the browser besides `fetch`: IndexedDB for the
//! encrypted item cache, the clipboard, and the clock.
//!
//! Only ciphertext goes in IndexedDB. Failures (private windows, storage
//! turned off) mean no cache: the next visit pulls everything again.

use js_sys::{Function, Promise};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{IdbDatabase, IdbRequest, IdbTransactionMode};

const DB: &str = "opnterm-web";
const STORE: &str = "cache";

/// Resolves with the request's result once it succeeds.
fn done(req: &IdbRequest) -> JsFuture {
    let p = Promise::new(&mut |resolve: Function, reject: Function| {
        let r = req.clone();
        let ok = Closure::once_into_js(move |_: web_sys::Event| {
            let _ = resolve.call1(&JsValue::NULL, &r.result().unwrap_or(JsValue::UNDEFINED));
        });
        let err = Closure::once_into_js(move |_: web_sys::Event| {
            let _ = reject.call0(&JsValue::NULL);
        });
        req.set_onsuccess(Some(ok.unchecked_ref()));
        req.set_onerror(Some(err.unchecked_ref()));
    });
    JsFuture::from(p)
}

async fn open() -> Option<IdbDatabase> {
    let factory = web_sys::window()?.indexed_db().ok()??;
    let req = factory.open_with_u32(DB, 1).ok()?;
    let upgrade = Closure::once_into_js(move |e: web_sys::Event| {
        let db = e
            .target()
            .and_then(|t| t.dyn_into::<IdbRequest>().ok())
            .and_then(|r| r.result().ok())
            .and_then(|r| r.dyn_into::<IdbDatabase>().ok());
        if let Some(db) = db
            && !db.object_store_names().contains(STORE)
        {
            let _ = db.create_object_store(STORE);
        }
    });
    req.set_onupgradeneeded(Some(upgrade.unchecked_ref()));
    done(&req).await.ok()?.dyn_into().ok()
}

/// The stored text under `key`, if any.
pub async fn load(key: &str) -> Option<String> {
    let db = open().await?;
    let tx = db.transaction_with_str(STORE).ok()?;
    let req = tx.object_store(STORE).ok()?.get(&key.into()).ok()?;
    done(&req).await.ok()?.as_string()
}

/// Stores `value` under `key` (best effort).
pub async fn save(key: &str, value: &str) {
    let Some(db) = open().await else { return };
    let Ok(tx) = db.transaction_with_str_and_mode(STORE, IdbTransactionMode::Readwrite) else {
        return;
    };
    if let Ok(req) = tx
        .object_store(STORE)
        .and_then(|s| s.put_with_key(&value.into(), &key.into()))
    {
        let _ = done(&req).await;
    }
}

/// Deletes what is stored under `key` (best effort).
pub async fn remove(key: &str) {
    let Some(db) = open().await else { return };
    let Ok(tx) = db.transaction_with_str_and_mode(STORE, IdbTransactionMode::Readwrite) else {
        return;
    };
    if let Ok(req) = tx.object_store(STORE).and_then(|s| s.delete(&key.into())) {
        let _ = done(&req).await;
    }
}

/// Puts `text` on the clipboard.
pub async fn copy(text: &str) -> Result<(), String> {
    let window = web_sys::window().ok_or("no window")?;
    JsFuture::from(window.navigator().clipboard().write_text(text))
        .await
        .map(|_| ())
        .map_err(|_| "The browser did not allow copying.".to_string())
}

/// The text on the clipboard (the browser asks the person first).
pub async fn read_clipboard() -> Result<String, String> {
    let window = web_sys::window().ok_or("no window")?;
    let text = JsFuture::from(window.navigator().clipboard().read_text())
        .await
        .map_err(|_| "The browser did not allow reading the clipboard.".to_string())?;
    Ok(text.as_string().unwrap_or_default())
}

/// Milliseconds since the page started (monotonic).
pub fn now_ms() -> f64 {
    web_sys::window()
        .and_then(|w| w.performance())
        .map_or(0.0, |p| p.now())
}

/// This page's origin, e.g. `https://opnterm.example.net`.
pub fn origin() -> String {
    web_sys::window()
        .and_then(|w| w.location().origin().ok())
        .unwrap_or_default()
}

/// Waits `ms` milliseconds (the browser's timer; tokio's clock does not
/// run in a page).
pub async fn sleep_ms(ms: u32) {
    let p = Promise::new(&mut |resolve: Function, _| {
        if let Some(w) = web_sys::window() {
            let _ = w.set_timeout_with_callback_and_timeout_and_arguments_0(
                &resolve,
                i32::try_from(ms).unwrap_or(i32::MAX),
            );
        }
    });
    let _ = JsFuture::from(p).await;
}

/// Milliseconds since the Unix epoch (wall clock).
pub fn unix_ms() -> i64 {
    js_sys::Date::now() as i64
}

/// This browser's offset from UTC now, in minutes east.
pub fn utc_offset_minutes() -> i16 {
    -(js_sys::Date::new_0().get_timezone_offset() as i16)
}

/// Whether the browser runs on a Mac (or an iPhone or iPad), for the names
/// of shortcuts.
pub fn is_mac() -> bool {
    web_sys::window()
        .and_then(|w| w.navigator().platform().ok())
        .is_some_and(|p| p.starts_with("Mac") || p.starts_with("iP"))
}

/// Asks a yes/no question with the browser's own dialog.
pub fn confirm(question: &str) -> bool {
    web_sys::window()
        .and_then(|w| w.confirm_with_message(question).ok())
        .unwrap_or(false)
}

/// Today's date here, as `2026-12-04` (backup file names).
pub fn local_date() -> String {
    let d = js_sys::Date::new_0();
    format!(
        "{:04}-{:02}-{:02}",
        d.get_full_year(),
        d.get_month() + 1,
        d.get_date()
    )
}

/// The time here now, as `18:22:39` (the line a reconnect writes).
pub fn clock() -> String {
    let d = js_sys::Date::new_0();
    format!(
        "{:02}:{:02}:{:02}",
        d.get_hours(),
        d.get_minutes(),
        d.get_seconds()
    )
}

/// "14:05" (or the browser's way of writing a time) for `ms` since the
/// epoch, in local time.
pub fn local_time(ms: i64) -> String {
    let d = js_sys::Date::new(&JsValue::from_f64(ms as f64));
    let opts = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&opts, &"dateStyle".into(), &"medium".into());
    let _ = js_sys::Reflect::set(&opts, &"timeStyle".into(), &"short".into());
    d.to_locale_string("default", &opts).into()
}

/// Largest file read as text (a private key is a few KB).
pub const MAX_TEXT_FILE: f64 = 64.0 * 1024.0;

/// The text of a file the user picked (`input type=file`), if it is small.
pub async fn read_text_file(file: &web_sys::File) -> Result<String, String> {
    if file.size() > MAX_TEXT_FILE {
        return Err("That file is too large to be a private key.".into());
    }
    JsFuture::from(file.text())
        .await
        .ok()
        .and_then(|v| v.as_string())
        .ok_or_else(|| "The browser could not read that file.".to_string())
}

/// The bytes of a file the user picked, up to `max` bytes (an SSH config
/// or an exported workspace).
pub async fn read_file(file: &web_sys::File, max: f64) -> Result<Vec<u8>, String> {
    if file.size() > max {
        return Err(format!("{} is too large to import.", file.name()));
    }
    let buf = JsFuture::from(file.array_buffer())
        .await
        .map_err(|_| format!("The browser could not read {}.", file.name()))?;
    Ok(js_sys::Uint8Array::new(&buf).to_vec())
}
