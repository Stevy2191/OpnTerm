// SPDX-License-Identifier: GPL-3.0-or-later
//! `.opnskin` packages: a zip holding `skin.toml`, an optional
//! `strings.toml`, fonts under `fonts/` and license files. Skins are data
//! only. Every entry is checked (name, kind, size) before anything is
//! written, and decompression is capped, so a hostile file is refused with
//! nothing on disk.

use std::collections::HashSet;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};

use crate::{Builtin, LoadedSkin, SkinError, parse_skin};

/// Most entries a package may have.
pub const MAX_FILES: usize = 32;
/// Most bytes all entries may hold, uncompressed.
pub const MAX_TOTAL_BYTES: u64 = 20 * 1024 * 1024;
/// Most bytes one entry may hold, uncompressed.
pub const MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;
/// Root files a package may hold (besides `LICENSE*` and `fonts/…`).
pub const ALLOWED: &[&str] = &["skin.toml", "strings.toml"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageError {
    NotAZip,
    TooManyFiles,
    TooLarge(String),
    BadPath(String),
    UnknownFile(String),
    Exists(String),
    Skin(SkinError),
    Io(String),
}

impl std::fmt::Display for PackageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAZip => write!(f, "This is not an OpnTerm skin file."),
            Self::TooManyFiles => write!(f, "The skin has more than {MAX_FILES} files."),
            Self::TooLarge(n) => write!(f, "\u{201c}{n}\u{201d} in the skin is too large."),
            Self::BadPath(n) => write!(f, "The skin has an unsafe entry: \u{201c}{n}\u{201d}."),
            Self::UnknownFile(n) => write!(
                f,
                "The skin has a file skins may not contain: \u{201c}{n}\u{201d}."
            ),
            Self::Exists(id) => write!(
                f,
                "A skin called \u{201c}{id}\u{201d} is already installed."
            ),
            Self::Skin(e) => write!(f, "The skin is not valid: {e}"),
            Self::Io(e) => write!(f, "Could not write the skin: {e}"),
        }
    }
}

impl std::error::Error for PackageError {}

/// A checked package, ready to install.
#[derive(Debug, Clone)]
pub struct SkinPackage {
    /// Folder name under `<data>/skins/`: a slug of the skin's name.
    pub id: String,
    pub skin: LoadedSkin,
    /// Every file, by its path in the package.
    pub files: Vec<(String, Vec<u8>)>,
}

/// Whether `name` may appear in a package (after the path checks).
fn allowed_name(name: &str) -> bool {
    if ALLOWED.contains(&name) || (!name.contains('/') && name.starts_with("LICENSE")) {
        return true;
    }
    let Some(file) = name.strip_prefix("fonts/") else {
        return false;
    };
    if file.is_empty() || file.contains('/') {
        return false;
    }
    let lower = file.to_ascii_lowercase();
    lower.ends_with(".ttf")
        || lower.ends_with(".otf")
        || (lower.contains("license") && lower.ends_with(".txt"))
}

/// Rejects absolute paths, `..`, backslashes and control characters.
fn safe_path(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('/')
        && !name.contains('\\')
        && !name.chars().any(char::is_control)
        && !name.contains(':')
        && name.split('/').all(|c| c != ".." && c != ".")
}

/// Reads and checks a package.
pub fn read_package(bytes: &[u8]) -> Result<SkinPackage, PackageError> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| PackageError::NotAZip)?;
    if zip.len() > MAX_FILES {
        return Err(PackageError::TooManyFiles);
    }
    // First pass: names, kinds and declared sizes, before decompressing.
    let mut seen = HashSet::new();
    let mut declared: u64 = 0;
    let mut wanted = Vec::new();
    for i in 0..zip.len() {
        let e = zip.by_index_raw(i).map_err(|_| PackageError::NotAZip)?;
        let name = e.name().map_err(|_| PackageError::NotAZip)?.to_string();
        if !safe_path(&name) {
            return Err(PackageError::BadPath(name));
        }
        if e.is_symlink() {
            return Err(PackageError::BadPath(name));
        }
        if e.is_dir() {
            if name != "fonts/" {
                return Err(PackageError::BadPath(name));
            }
            continue;
        }
        if !allowed_name(&name) {
            return Err(PackageError::UnknownFile(name));
        }
        if !seen.insert(name.clone()) {
            return Err(PackageError::BadPath(name));
        }
        if e.size() > MAX_FILE_BYTES {
            return Err(PackageError::TooLarge(name));
        }
        declared += e.size();
        if declared > MAX_TOTAL_BYTES {
            return Err(PackageError::TooLarge(name));
        }
        wanted.push(i);
    }
    // Second pass: decompress, never trusting the declared sizes.
    let mut total: u64 = 0;
    let mut files = Vec::new();
    for i in wanted {
        let e = zip.by_index(i).map_err(|_| PackageError::NotAZip)?;
        let name = e.name().map_err(|_| PackageError::NotAZip)?.to_string();
        let mut buf = Vec::new();
        e.take(MAX_FILE_BYTES + 1)
            .read_to_end(&mut buf)
            .map_err(|_| PackageError::BadPath(name.clone()))?;
        if buf.len() as u64 > MAX_FILE_BYTES {
            return Err(PackageError::TooLarge(name));
        }
        total += buf.len() as u64;
        if total > MAX_TOTAL_BYTES {
            return Err(PackageError::TooLarge(name));
        }
        files.push((name, buf));
    }
    check_files(files)
}

/// Checks a skin's files by the package rules (at most [`MAX_FILES`],
/// size limits, safe paths, only [`ALLOWED`] names, `LICENSE*` and fonts,
/// no duplicates, a valid `skin.toml`) and returns the package. Used for
/// `.opnskin` files and for skins restored from a backup, so both obey the
/// same rules. The id is a slug of the skin's name.
pub fn check_files(files: Vec<(String, Vec<u8>)>) -> Result<SkinPackage, PackageError> {
    if files.len() > MAX_FILES {
        return Err(PackageError::TooManyFiles);
    }
    let mut seen = HashSet::new();
    let mut total: u64 = 0;
    for (name, data) in &files {
        if !safe_path(name) {
            return Err(PackageError::BadPath(name.clone()));
        }
        if !allowed_name(name) {
            return Err(PackageError::UnknownFile(name.clone()));
        }
        if !seen.insert(name.as_str()) {
            return Err(PackageError::BadPath(name.clone()));
        }
        if data.len() as u64 > MAX_FILE_BYTES {
            return Err(PackageError::TooLarge(name.clone()));
        }
        total += data.len() as u64;
        if total > MAX_TOTAL_BYTES {
            return Err(PackageError::TooLarge(name.clone()));
        }
    }
    let text = |n: &str| -> Result<Option<String>, PackageError> {
        files
            .iter()
            .find(|f| f.0 == n)
            .map(|f| {
                String::from_utf8(f.1.clone()).map_err(|_| {
                    PackageError::Skin(SkinError::Toml(format!("{n} is not UTF-8 text")))
                })
            })
            .transpose()
    };
    let skin_toml = text("skin.toml")?
        .ok_or_else(|| PackageError::Skin(SkinError::Toml("skin.toml is missing".into())))?;
    let strings = text("strings.toml")?;
    let skin = parse_skin(&skin_toml, strings.as_deref()).map_err(PackageError::Skin)?;
    let id = opnterm_highlight::slugify(&skin.skin.manifest.name);
    Ok(SkinPackage { id, skin, files })
}

/// What to export.
#[derive(Debug, Clone)]
pub enum SkinSource {
    Builtin(Builtin),
    /// An installed skin's folder.
    Dir(PathBuf),
}

/// Writes a package.
pub fn write_package(src: &SkinSource) -> Result<Vec<u8>, PackageError> {
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    match src {
        SkinSource::Builtin(b) => {
            let (skin, strings) = b.sources();
            files.push(("skin.toml".into(), skin.as_bytes().to_vec()));
            if let Some(s) = strings {
                files.push(("strings.toml".into(), s.as_bytes().to_vec()));
            }
        }
        SkinSource::Dir(dir) => {
            let io = |e: std::io::Error| PackageError::Io(e.to_string());
            let mut names: Vec<String> = Vec::new();
            for e in std::fs::read_dir(dir).map_err(io)? {
                let e = e.map_err(io)?;
                let n = e.file_name().to_string_lossy().into_owned();
                if e.file_type().map_err(io)?.is_dir() && n == "fonts" {
                    for f in std::fs::read_dir(e.path()).map_err(io)? {
                        let f = f.map_err(io)?;
                        names.push(format!("fonts/{}", f.file_name().to_string_lossy()));
                    }
                } else {
                    names.push(n);
                }
            }
            names.sort();
            for n in names.into_iter().filter(|n| allowed_name(n)) {
                files.push((n.clone(), std::fs::read(dir.join(&n)).map_err(io)?));
            }
        }
    }
    let mut out = Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut out);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in &files {
            zip.start_file(name.as_str(), opts)
                .map_err(|e| PackageError::Io(e.to_string()))?;
            zip.write_all(data)
                .map_err(|e| PackageError::Io(e.to_string()))?;
        }
        zip.finish().map_err(|e| PackageError::Io(e.to_string()))?;
    }
    Ok(out.into_inner())
}

#[cfg(unix)]
fn private(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn private(_: &Path, _: u32) -> std::io::Result<()> {
    Ok(())
}

/// Installs a checked package as `<skins_dir>/<id>/`. The files are written
/// to a temporary folder first and moved into place, so a failure leaves
/// nothing behind. An existing skin is replaced only with `replace`.
pub fn install(
    pkg: &SkinPackage,
    skins_dir: &Path,
    replace: bool,
) -> Result<PathBuf, PackageError> {
    let io = |e: std::io::Error| PackageError::Io(e.to_string());
    let target = skins_dir.join(&pkg.id);
    if target.exists() && !replace {
        return Err(PackageError::Exists(pkg.id.clone()));
    }
    if !skins_dir.exists() {
        std::fs::create_dir_all(skins_dir).map_err(io)?;
        private(skins_dir, 0o700).map_err(io)?;
    }
    let tmp = skins_dir.join(format!(".installing-{}-{}", pkg.id, std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let result = (|| -> std::io::Result<()> {
        std::fs::create_dir(&tmp)?;
        private(&tmp, 0o700)?;
        for (name, data) in &pkg.files {
            let path = tmp.join(name);
            if let Some(parent) = path.parent()
                && parent != tmp
            {
                std::fs::create_dir_all(parent)?;
                private(parent, 0o700)?;
            }
            std::fs::write(&path, data)?;
            private(&path, 0o600)?;
        }
        if target.exists() {
            std::fs::remove_dir_all(&target)?;
        }
        std::fs::rename(&tmp, &target)
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(io(e));
    }
    Ok(target)
}
