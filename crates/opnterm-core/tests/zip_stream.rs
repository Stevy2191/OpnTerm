// SPDX-License-Identifier: GPL-3.0-or-later
//! The archive a multi-file download is written as, read back by another
//! implementation.

use std::io::Read;

use opnterm_core::zip_stream::ZipStream;

#[test]
fn an_archive_written_in_pieces_opens_elsewhere() {
    let mut z = ZipStream::new();
    let mut out = z.folder("logs", Some(1_766_448_000));
    out.extend(z.start_file("logs/caf\u{e9}.txt", Some(11), Some(1_766_448_000)));
    for part in ["hello ", "world"] {
        z.data(part.as_bytes());
        out.extend(part.as_bytes());
    }
    out.extend(z.end_file().unwrap());
    out.extend(z.start_file("empty", None, None));
    out.extend(z.end_file().unwrap());
    // Larger than ZIP's old limits: written with the wide fields.
    out.extend(z.start_file("wide", Some(5 << 30), None));
    z.data(b"abc");
    out.extend(b"abc");
    out.extend(z.end_file().unwrap());
    out.extend(z.finish());

    let mut a = zip::ZipArchive::new(std::io::Cursor::new(out)).unwrap();
    let names: Vec<String> = a.file_names().map(|n| n.unwrap().into_owned()).collect();
    assert_eq!(names, ["logs/", "logs/caf\u{e9}.txt", "empty", "wide"]);
    let mut read = |name: &str| {
        let mut s = String::new();
        a.by_name(name).unwrap().read_to_string(&mut s).unwrap();
        s
    };
    assert_eq!(read("logs/caf\u{e9}.txt"), "hello world");
    assert_eq!(read("empty"), "");
    assert_eq!(read("wide"), "abc");
    let f = a.by_name("logs/caf\u{e9}.txt").unwrap();
    let t = f.last_modified().unwrap();
    assert_eq!((t.year(), t.month(), t.day()), (2025, 12, 23));
}

#[test]
fn more_files_than_the_old_limit_still_open() {
    let mut z = ZipStream::new();
    let mut out = Vec::new();
    for i in 0..66_000 {
        out.extend(z.start_file(&format!("f{i}"), Some(0), None));
        out.extend(z.end_file().unwrap());
    }
    out.extend(z.finish());
    let a = zip::ZipArchive::new(std::io::Cursor::new(out)).unwrap();
    assert_eq!(a.len(), 66_000);
}
