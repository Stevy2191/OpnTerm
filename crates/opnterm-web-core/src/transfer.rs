// SPDX-License-Identifier: GPL-3.0-or-later
//! Copies between the browser and a server's files (the Files tab), over
//! [`SftpConn`](crate::session::SftpConn).
//!
//! Uploads read the picked or dropped file a slice at a time, so a large
//! file never sits in memory whole. Downloads stream to a file the user
//! picks where the browser can (the File System Access API, in Chrome and
//! Edge); elsewhere they collect in memory up to [`MEMORY_CAP`] and are
//! then saved like any download.

use std::cell::Cell;

use js_sys::{Array, Function, Object, Promise, Reflect, Uint8Array};
use opnterm_core::files::{FileEntry, FileKind, remote_join};
use opnterm_core::root_file::{self, is_denied};
use opnterm_core::zip_stream::ZipStream;
use opnterm_ssh::sftp::{CHUNK, Remote, err};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

use crate::session::SftpConn;

/// The largest download kept in memory where files cannot be streamed.
pub const MEMORY_CAP: u64 = 256 * 1024 * 1024;

const CANCELLED: &str = "Cancelled";

/// Where a download goes.
pub enum Saver {
    /// A file the user picked, written as the bytes arrive.
    Stream(JsValue),
    /// Collected here, saved when complete.
    Memory {
        name: String,
        parts: Array,
        size: u64,
    },
}

/// Whether this browser can stream downloads to a picked file.
pub fn can_stream() -> bool {
    web_sys::window()
        .and_then(|w| Reflect::get(&w, &"showSaveFilePicker".into()).ok())
        .is_some_and(|f| f.is_function())
}

fn js_error(e: &JsValue) -> String {
    e.dyn_ref::<js_sys::Error>()
        .map(|e| String::from(e.message()))
        .or_else(|| e.as_string())
        .unwrap_or_else(|| "the browser refused".into())
}

async fn call(target: &JsValue, method: &str, args: &Array) -> Result<JsValue, JsValue> {
    let f: Function = Reflect::get(target, &method.into())?.dyn_into()?;
    let p: Promise = f.apply(target, args)?.dyn_into()?;
    JsFuture::from(p).await
}

/// A download over [`MEMORY_CAP`] where the browser can't stream.
const LARGE_DOWNLOAD: &str = "The file is too large to download in this browser: it can't write \
                              a file as it arrives, so the whole file is kept in memory first, \
                              up to 256 MiB. Chrome and Edge write as it arrives, without a limit.";

impl Saver {
    /// Asks where to save `name` (`size` bytes, when known). Call it
    /// straight from the click: the browser shows its picker only then.
    /// `Ok(None)`: the user cancelled.
    pub async fn choose(name: &str, size: Option<u64>) -> Result<Option<Saver>, String> {
        if !can_stream() {
            if size.is_some_and(|s| s > MEMORY_CAP) {
                return Err(format!(
                    "{name} is too large to download in this browser: it can't write a file \
                     as it arrives, so the whole file is kept in memory first, up to 256 MiB. \
                     Chrome and Edge write as it arrives, without a limit."
                ));
            }
            return Ok(Some(Saver::Memory {
                name: name.to_string(),
                parts: Array::new(),
                size: 0,
            }));
        }
        let window = web_sys::window().ok_or("No window.")?;
        let opts = Object::new();
        let _ = Reflect::set(&opts, &"suggestedName".into(), &name.into());
        let handle = match call(&window, "showSaveFilePicker", &Array::of1(&opts)).await {
            Ok(h) => h,
            Err(e) => {
                let abort = Reflect::get(&e, &"name".into())
                    .ok()
                    .and_then(|n| n.as_string())
                    .is_some_and(|n| n == "AbortError");
                return if abort {
                    Ok(None)
                } else {
                    Err(format!("Could not save {name}: {}", js_error(&e)))
                };
            }
        };
        let writable = call(&handle, "createWritable", &Array::new())
            .await
            .map_err(|e| format!("Could not save {name}: {}", js_error(&e)))?;
        Ok(Some(Saver::Stream(writable)))
    }

    async fn write(&mut self, bytes: &[u8]) -> Result<(), String> {
        match self {
            Saver::Stream(w) => {
                let chunk = Uint8Array::from(bytes);
                call(w, "write", &Array::of1(&chunk))
                    .await
                    .map(|_| ())
                    .map_err(|e| format!("Could not write the file: {}", js_error(&e)))
            }
            Saver::Memory { parts, size, .. } => {
                *size += bytes.len() as u64;
                if *size > MEMORY_CAP {
                    return Err(LARGE_DOWNLOAD.into());
                }
                parts.push(&Uint8Array::from(bytes));
                Ok(())
            }
        }
    }

    async fn finish(self) -> Result<(), String> {
        match self {
            Saver::Stream(w) => call(&w, "close", &Array::new())
                .await
                .map(|_| ())
                .map_err(|e| format!("Could not save the file: {}", js_error(&e))),
            Saver::Memory { name, parts, .. } => save_blob(&name, &parts),
        }
    }

    /// Drops what was written (a cancelled or failed download).
    pub async fn abort(self) {
        if let Saver::Stream(w) = self {
            let _ = call(&w, "abort", &Array::new()).await;
        }
    }
}

/// Hands `bytes` (a file made in the tab, such as an export) to the
/// browser as the download `name`.
pub fn save_bytes(name: &str, bytes: &[u8]) -> Result<(), String> {
    save_blob(name, &Array::of1(&Uint8Array::from(bytes)))
}

/// Hands `parts` to the browser as the download `name`.
fn save_blob(name: &str, parts: &Array) -> Result<(), String> {
    let fail = |e: JsValue| format!("Could not save {name}: {}", js_error(&e));
    let opts = web_sys::BlobPropertyBag::new();
    opts.set_type("application/octet-stream");
    let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(parts, &opts).map_err(fail)?;
    let url = web_sys::Url::create_object_url_with_blob(&blob).map_err(fail)?;
    let document = web_sys::window()
        .and_then(|w| w.document())
        .ok_or("No page.")?;
    let a: web_sys::HtmlAnchorElement = document
        .create_element("a")
        .map_err(fail)?
        .dyn_into()
        .map_err(|_| "No link element.".to_string())?;
    a.set_href(&url);
    a.set_download(name);
    a.click();
    // The browser has the blob once the download started.
    let revoke = Closure::once_into_js(move || {
        let _ = web_sys::Url::revoke_object_url(&url);
    });
    if let Some(w) = web_sys::window() {
        let _ =
            w.set_timeout_with_callback_and_timeout_and_arguments_0(revoke.unchecked_ref(), 60_000);
    }
    Ok(())
}

/// Bytes `start..end` of a picked or dropped file.
async fn slice(file: &web_sys::File, start: u64, end: u64) -> Result<Vec<u8>, String> {
    let name = file.name();
    let fail = |e: JsValue| format!("Could not read {name}: {}", js_error(&e));
    let part = file
        .slice_with_f64_and_f64(start as f64, end as f64)
        .map_err(fail)?;
    let buf = JsFuture::from(part.array_buffer()).await.map_err(fail)?;
    Ok(Uint8Array::new(&buf).to_vec())
}

/// Copies the server file `path` into `saver`, calling `progress` with
/// the bytes so far. Stops when `cancel` is set; the saver is discarded on
/// any failure.
pub async fn download(
    remote: &Remote,
    path: &str,
    mut saver: Saver,
    progress: &dyn Fn(u64),
    cancel: &Cell<bool>,
) -> Result<u64, String> {
    let mut src = match remote.open_read(path).await {
        Ok(f) => f,
        Err(e) => {
            saver.abort().await;
            return Err(e.0);
        }
    };
    let mut buf = vec![0u8; CHUNK];
    let mut done = 0u64;
    let copied = async {
        loop {
            if cancel.get() {
                return Err(CANCELLED.to_string());
            }
            let n = src
                .read(&mut buf)
                .await
                .map_err(|e| err("Could not read", path, e).0)?;
            if n == 0 {
                return Ok(done);
            }
            saver.write(&buf[..n]).await?;
            done += n as u64;
            progress(done);
        }
    }
    .await;
    let _ = src.shutdown().await;
    match copied {
        Ok(n) => saver.finish().await.map(|_| n),
        Err(e) => {
            saver.abort().await;
            Err(e)
        }
    }
}

/// Copies `items` of the server folder `dir` into `saver` as one .zip:
/// files, and folders with everything in them (links inside folders are
/// left out, as in every folder copy). `progress` gets the bytes of the
/// files so far.
pub async fn download_zip(
    remote: &Remote,
    dir: &str,
    items: &[FileEntry],
    mut saver: Saver,
    progress: &dyn Fn(u64),
    cancel: &Cell<bool>,
) -> Result<u64, String> {
    match write_zip(remote, dir, items, &mut saver, progress, cancel).await {
        Ok(n) => saver.finish().await.map(|_| n),
        Err(e) => {
            saver.abort().await;
            Err(e)
        }
    }
}

async fn write_zip(
    remote: &Remote,
    dir: &str,
    items: &[FileEntry],
    saver: &mut Saver,
    progress: &dyn Fn(u64),
    cancel: &Cell<bool>,
) -> Result<u64, String> {
    let mut zip = ZipStream::new();
    let mut done = 0u64;
    let mut buf = vec![0u8; CHUNK];
    for item in items {
        if cancel.get() {
            return Err(CANCELLED.to_string());
        }
        let root = remote_join(dir, &item.name);
        // Every file to copy: its path on the server, and in the archive.
        let mut files = Vec::new();
        if item.is_folder() {
            check_path(&item.name)?;
            saver.write(&zip.folder(&item.name, item.modified)).await?;
            for (rel, size) in remote.walk(&root).await.map_err(|e| e.0)? {
                let name = format!("{}/{rel}", item.name);
                check_path(&name)?;
                match size {
                    Some(_) => files.push((remote_join(&root, &rel), name, size, None)),
                    None => saver.write(&zip.folder(&name, None)).await?,
                }
            }
        } else {
            check_path(&item.name)?;
            files.push((root, item.name.clone(), item.size, item.modified));
        }
        for (path, name, size, modified) in files {
            if cancel.get() {
                return Err(CANCELLED.to_string());
            }
            let mut src = remote.open_read(&path).await.map_err(|e| e.0)?;
            let copied = async {
                saver.write(&zip.start_file(&name, size, modified)).await?;
                loop {
                    if cancel.get() {
                        return Err(CANCELLED.to_string());
                    }
                    let n = src
                        .read(&mut buf)
                        .await
                        .map_err(|e| err("Could not read", &path, e).0)?;
                    if n == 0 {
                        break;
                    }
                    zip.data(&buf[..n]);
                    saver.write(&buf[..n]).await?;
                    done += n as u64;
                    progress(done);
                }
                saver.write(&zip.end_file()?).await
            }
            .await;
            let _ = src.shutdown().await;
            copied?;
        }
    }
    saver.write(&zip.finish()).await?;
    Ok(done)
}

/// Refuses a path a server could use to write outside the folder the
/// archive is opened in.
fn check_path(path: &str) -> Result<(), String> {
    if path
        .split('/')
        .any(|p| p.is_empty() || p == "." || p == "..")
    {
        return Err(format!(
            "\u{201c}{path}\u{201d} can't be put in an archive."
        ));
    }
    Ok(())
}

/// Copies a picked or dropped file to the server as `path` (replacing it),
/// calling `progress` with the bytes so far. Stops when `cancel` is set;
/// a partial file is removed.
pub async fn upload(
    remote: &Remote,
    file: &web_sys::File,
    path: &str,
    progress: &dyn Fn(u64),
    cancel: &Cell<bool>,
) -> Result<u64, String> {
    let size = file.size() as u64;
    let mut dst = remote.open_write(path).await.map_err(|e| e.0)?;
    let mut done = 0u64;
    let copied = async {
        while done < size {
            if cancel.get() {
                return Err(CANCELLED.to_string());
            }
            let end = (done + CHUNK as u64).min(size);
            let bytes = slice(file, done, end).await?;
            if bytes.is_empty() {
                return Err(format!("Could not read {}: it changed.", file.name()));
            }
            dst.write_all(&bytes)
                .await
                .map_err(|e| err("Could not write", path, e).0)?;
            done += bytes.len() as u64;
            progress(done);
        }
        dst.flush()
            .await
            .map_err(|e| err("Could not write", path, e).0)?;
        Ok(done)
    }
    .await;
    let _ = dst.shutdown().await;
    if copied.is_err() {
        remote.discard(path).await;
    }
    copied
}

/// A server file read or saved for the editor (#157).
pub struct Edited {
    /// Its bytes (empty after saving).
    pub bytes: Vec<u8>,
    /// The file on the host now.
    pub entry: FileEntry,
    /// It took sudo.
    pub sudo: bool,
}

/// Reads the server file `path`, up to a byte more than `max` (it shows that
/// the file is longer), through sudo (with
/// `password`, when saved) if the signed-in user may not read it.
pub async fn read_file(
    c: &SftpConn,
    path: &str,
    max: u64,
    password: Option<&str>,
) -> Result<Edited, String> {
    let entry = c.remote.stat(path).await.map_err(|e| e.0)?;
    match entry.kind {
        FileKind::Folder => return Err("it is a folder".into()),
        // Reading a device or a pipe may never end.
        FileKind::Other => return Err("it is not a file".into()),
        _ => {}
    }
    let (bytes, sudo) = match read_all(&c.remote, path, max + 1).await {
        Err(e) if is_denied(&e) => (read_as_root(c, path, max + 1, password).await?, true),
        r => (r?, false),
    };
    Ok(Edited { bytes, entry, sudo })
}

/// Writes `bytes` into the server file `path`, in place (its owner and
/// permissions stay), through sudo if the signed-in user may not.
pub async fn write_file(
    c: &SftpConn,
    path: &str,
    bytes: &[u8],
    password: Option<&str>,
) -> Result<Edited, String> {
    // Refused when the file is opened, before it is emptied.
    let sudo = match c.remote.put(path, bytes).await {
        Ok(()) => false,
        Err(e) if is_denied(&e.0) => {
            write_as_root(c, path, bytes, password).await?;
            true
        }
        Err(e) => return Err(e.0),
    };
    Ok(Edited {
        bytes: Vec::new(),
        entry: c.remote.stat(path).await.map_err(|e| e.0)?,
        sudo,
    })
}

/// At most `max` bytes of the server file `path`.
async fn read_all(remote: &Remote, path: &str, max: u64) -> Result<Vec<u8>, String> {
    let mut src = remote.open_read(path).await.map_err(|e| e.0)?;
    let mut bytes = Vec::new();
    let mut buf = vec![0u8; CHUNK];
    let read = async {
        while (bytes.len() as u64) < max {
            let n = src
                .read(&mut buf)
                .await
                .map_err(|e| err("Could not read", path, e).0)?;
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&buf[..n]);
        }
        Ok(())
    }
    .await;
    let _ = src.shutdown().await;
    bytes.truncate(max as usize);
    read.map(|()| bytes)
}

/// Runs one step as [`root_file`] words it; why it failed.
async fn root_step(c: &SftpConn, command: &str, password: Option<&str>) -> Result<(), String> {
    match c.run(command).await? {
        (_, true) => Ok(()),
        (out, false) => Err(root_file::error_text(&out, password.is_some())),
    }
}

async fn read_as_root(
    c: &SftpConn,
    path: &str,
    max: u64,
    password: Option<&str>,
) -> Result<Vec<u8>, String> {
    let dir = root_file::folder(uuid::Uuid::new_v4());
    root_step(c, &root_file::make_folder(&dir), None).await?;
    let r = async {
        let read = root_file::read_command(path, &dir, max, password);
        root_step(c, &read, password).await?;
        read_all(&c.remote, &root_file::copy_in(&dir), max).await
    }
    .await;
    let _ = c.run(&root_file::remove_folder(&dir)).await;
    r
}

async fn write_as_root(
    c: &SftpConn,
    path: &str,
    bytes: &[u8],
    password: Option<&str>,
) -> Result<(), String> {
    let dir = root_file::folder(uuid::Uuid::new_v4());
    root_step(c, &root_file::make_folder(&dir), None).await?;
    let r = async {
        c.remote
            .put(&root_file::copy_in(&dir), bytes)
            .await
            .map_err(|e| e.0)?;
        root_step(c, &root_file::write_command(path, &dir, password), password).await
    }
    .await;
    let _ = c.run(&root_file::remove_folder(&dir)).await;
    r
}

/// Whether `e` is the error a cancelled transfer ends with.
pub fn is_cancelled(e: &str) -> bool {
    e == CANCELLED
}
