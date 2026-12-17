// SPDX-License-Identifier: GPL-3.0-or-later
//! `.opnskin` import and export, including hostile packages.

use std::io::{Cursor, Write};

use opnterm_skin::package::*;
use opnterm_skin::*;

fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut out);
        let o = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (n, d) in entries {
            z.start_file(*n, o).unwrap();
            z.write_all(d).unwrap();
        }
        z.finish().unwrap();
    }
    out.into_inner()
}

fn cursed_toml() -> String {
    let bytes = write_package(&SkinSource::Builtin(Builtin::Cursed)).unwrap();
    read_package(&bytes)
        .unwrap()
        .files
        .into_iter()
        .find(|f| f.0 == "skin.toml")
        .map(|f| String::from_utf8(f.1).unwrap())
        .unwrap()
}

/// Lists everything under `dir` (relative paths), to show nothing changed.
fn tree(dir: &std::path::Path) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            out.push(e.file_name().to_string_lossy().into_owned());
            if e.path().is_dir() {
                out.extend(tree(&e.path()));
            }
        }
    }
    out.sort();
    out
}

fn refused(bytes: &[u8]) -> PackageError {
    let dir = tempfile::tempdir().unwrap();
    let before = tree(dir.path());
    let err = read_package(bytes)
        .and_then(|p| install(&p, dir.path(), false))
        .unwrap_err();
    assert_eq!(tree(dir.path()), before, "nothing may be written");
    err
}

#[test]
fn roundtrip_builtin_export_import() {
    let bytes = write_package(&SkinSource::Builtin(Builtin::Cursed)).unwrap();
    let pkg = read_package(&bytes).unwrap();
    assert_eq!(pkg.id, "cursed");
    assert_eq!(pkg.skin.skin.variants.frame, FrameStyle::Drips);
    assert_eq!(pkg.skin.skin.strings.get("new_host", false), "Summon host");
    let dir = tempfile::tempdir().unwrap();
    let at = install(&pkg, dir.path(), false).unwrap();
    let again = load_skin_dir(&at).unwrap();
    assert_eq!(again.skin.manifest.name, "Cursed");
    // An installed skin exports and imports again.
    let back = read_package(&write_package(&SkinSource::Dir(at)).unwrap()).unwrap();
    assert_eq!(back.id, "cursed");
}

#[test]
fn a_package_naming_removed_variants_loads() {
    let toml = cursed_toml();
    let (head, rest) = toml.split_once("[variants]").unwrap();
    let tail = &rest[rest.find("[highlight]").unwrap()..];
    let toml = format!(
        "{head}[variants]\ntab = \"tag\"\nbutton = \"pill\"\ncard = \"index_card\"\nunlock = \"pressure_release\"\n\n{tail}"
    );
    let bytes = zip_of(&[("skin.toml", toml.as_bytes())]);
    let pkg = read_package(&bytes).unwrap();
    let v = pkg.skin.skin.variants;
    assert_eq!(v, Variants::default());
    assert_eq!(v.unlock, None);
}

#[test]
fn zip_slip_rejected() {
    let skin = cursed_toml();
    for bad in [
        "../evil.toml",
        "/etc/passwd",
        "fonts/../../x.ttf",
        "fonts\\x.ttf",
        "C:/x",
    ] {
        let bytes = zip_of(&[("skin.toml", skin.as_bytes()), (bad, b"x")]);
        assert!(matches!(refused(&bytes), PackageError::BadPath(_)), "{bad}");
    }
}

#[test]
fn zip_bomb_rejected() {
    let skin = cursed_toml();
    let zeros = vec![0u8; (MAX_FILE_BYTES + 1) as usize];
    let honest = zip_of(&[("skin.toml", skin.as_bytes()), ("fonts/big.ttf", &zeros)]);
    // Highly compressible: the archive itself is small.
    assert!(honest.len() < 64 * 1024);
    assert!(matches!(refused(&honest), PackageError::TooLarge(_)));
    // The same entry with its sizes rewritten to claim 1 KB.
    let declared = (MAX_FILE_BYTES + 1) as u32;
    let mut lying = honest.clone();
    let needle = declared.to_le_bytes();
    let mut replaced = 0;
    let mut i = 0;
    while i + 4 <= lying.len() {
        if lying[i..i + 4] == needle {
            lying[i..i + 4].copy_from_slice(&1024u32.to_le_bytes());
            replaced += 1;
        }
        i += 1;
    }
    assert!(replaced >= 2);
    let e = refused(&lying);
    assert!(
        matches!(
            e,
            PackageError::TooLarge(_) | PackageError::BadPath(_) | PackageError::NotAZip
        ),
        "{e:?}"
    );
    // Too many files.
    let many: Vec<(String, Vec<u8>)> = (0..MAX_FILES + 1)
        .map(|i| (format!("fonts/f{i}.ttf"), vec![1u8]))
        .collect();
    let refs: Vec<(&str, &[u8])> = many
        .iter()
        .map(|(n, d)| (n.as_str(), d.as_slice()))
        .collect();
    assert_eq!(refused(&zip_of(&refs)), PackageError::TooManyFiles);
}

#[test]
fn symlink_rejected() {
    let skin = cursed_toml();
    let mut out = Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut out);
        let o = zip::write::SimpleFileOptions::default();
        z.start_file("skin.toml", o).unwrap();
        z.write_all(skin.as_bytes()).unwrap();
        z.add_symlink("fonts/link.ttf", "/etc/passwd", o).unwrap();
        z.finish().unwrap();
    }
    assert!(matches!(
        refused(&out.into_inner()),
        PackageError::BadPath(_)
    ));
}

#[test]
fn unknown_file_rejected() {
    let skin = cursed_toml();
    for bad in [
        "run.sh",
        "fonts/evil.dylib",
        "images/x.png",
        "fonts/sub/x.ttf",
    ] {
        let bytes = zip_of(&[("skin.toml", skin.as_bytes()), (bad, b"x")]);
        let e = refused(&bytes);
        assert!(matches!(e, PackageError::UnknownFile(_)), "{bad}: {e:?}");
    }
    assert_eq!(refused(b"not a zip"), PackageError::NotAZip);
}

#[test]
fn too_new_skin_rejected() {
    let skin = cursed_toml().replace(
        "min_app_version = \"0.1.8\"",
        "min_app_version = \"99.0.0\"",
    );
    assert!(skin.contains("min_app_version = \"99.0.0\""));
    let bytes = zip_of(&[("skin.toml", skin.as_bytes())]);
    assert!(matches!(
        refused(&bytes),
        PackageError::Skin(SkinError::TooNew(_))
    ));
}

#[test]
fn nothing_written_on_failure() {
    // Covered by `refused` in every test above; also a missing skin.toml.
    let bytes = zip_of(&[("strings.toml", b"[strings]\n")]);
    assert!(matches!(refused(&bytes), PackageError::Skin(_)));
}

#[test]
fn exists_needs_replace() {
    let bytes = write_package(&SkinSource::Builtin(Builtin::Cursed)).unwrap();
    let pkg = read_package(&bytes).unwrap();
    let dir = tempfile::tempdir().unwrap();
    install(&pkg, dir.path(), false).unwrap();
    assert_eq!(
        install(&pkg, dir.path(), false).unwrap_err(),
        PackageError::Exists("cursed".into())
    );
    install(&pkg, dir.path(), true).unwrap();
    assert_eq!(tree(dir.path()), ["cursed", "skin.toml", "strings.toml"]);
}
