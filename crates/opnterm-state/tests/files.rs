// SPDX-License-Identifier: GPL-3.0-or-later
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use opnterm_core::files::{FileEntry, FileKind};
use opnterm_state::*;

fn e(name: &str, kind: FileKind, size: Option<u64>) -> FileEntry {
    FileEntry {
        name: name.into(),
        kind,
        size,
        modified: None,
        mode: None,
        owner: None,
        link_target: None,
    }
}

#[test]
fn folders_first_then_names() {
    let list = vec![
        e("zeta.txt", FileKind::File, Some(1)),
        e(".env", FileKind::File, Some(1)),
        e("Docs", FileKind::Folder, None),
        e("alpha.txt", FileKind::File, Some(1)),
        e("bin", FileKind::Folder, None),
    ];
    let names = |v: Vec<FileEntry>| v.into_iter().map(|e| e.name).collect::<Vec<_>>();
    assert_eq!(
        names(visible_entries(&list, false)),
        ["bin", "Docs", "alpha.txt", "zeta.txt"]
    );
    assert_eq!(
        names(visible_entries(&list, true)),
        ["bin", "Docs", ".env", "alpha.txt", "zeta.txt"]
    );
}

#[test]
fn sizes() {
    assert_eq!(bytes_text(0), "0 bytes");
    assert_eq!(bytes_text(1), "1 byte");
    assert_eq!(bytes_text(999), "999 bytes");
    assert_eq!(bytes_text(2_048), "2 KB");
    assert_eq!(bytes_text(340_000_000), "340 MB");
    assert_eq!(bytes_text(1_100_000_000), "1.1 GB");
    assert_eq!(bytes_text(999_600), "1.0 MB");
    assert_eq!(size_text(&e("d", FileKind::Folder, Some(4096))), "\u{2014}");
    assert_eq!(size_text(&e("f", FileKind::File, None)), "\u{2014}");
}

#[test]
fn dates_relative_to_now() {
    use chrono::{Local, TimeZone};
    let at = |y, m, d, h, min| {
        Local
            .with_ymd_and_hms(y, m, d, h, min, 0)
            .single()
            .unwrap()
            .timestamp() as u64
    };
    let now: SystemTime = SystemTime::UNIX_EPOCH + Duration::from_secs(at(2026, 11, 29, 15, 0));
    assert_eq!(
        modified_text(Some(at(2026, 11, 29, 9, 12)), now),
        "Today 09:12"
    );
    assert_eq!(
        modified_text(Some(at(2026, 11, 28, 22, 0)), now),
        "Yesterday"
    );
    assert_eq!(modified_text(Some(at(2026, 11, 2, 8, 0)), now), "Nov 2");
    assert_eq!(
        modified_text(Some(at(2024, 3, 5, 8, 0)), now),
        "Mar 5, 2024"
    );
    assert_eq!(modified_text(None, now), "");
}

#[test]
fn permissions() {
    let mut d = e("d", FileKind::Folder, None);
    d.mode = Some(0o755);
    assert_eq!(mode_text(&d), "drwxr-xr-x");
    let mut f = e("f", FileKind::File, Some(1));
    f.mode = Some(0o640);
    assert_eq!(mode_text(&f), "-rw-r-----");
    assert_eq!(mode_text(&e("x", FileKind::File, None)), "");
    let mut link = e("bin", FileKind::Folder, None);
    link.mode = Some(0o777);
    link.link_target = Some("usr/bin".into());
    assert_eq!(mode_text(&link), "lrwxrwxrwx");
}

#[test]
fn remote_paths() {
    assert_eq!(remote_parent("/opt/stacks/OpnTerm"), "/opt/stacks");
    assert_eq!(remote_parent("/opt"), "/");
    assert_eq!(remote_parent("/"), "/");
    assert_eq!(remote_parent("/opt/stacks/"), "/opt");
    assert_eq!(remote_join("/", "etc"), "/etc");
    assert_eq!(remote_join("/opt", "stacks"), "/opt/stacks");
    let home = "/home/sysadmin";
    assert_eq!(remote_resolve("~", "/opt", home), home);
    assert_eq!(remote_resolve("~/x", "/opt", home), "/home/sysadmin/x");
    assert_eq!(remote_resolve("/etc", "/opt", home), "/etc");
    assert_eq!(remote_resolve("stacks", "/opt", home), "/opt/stacks");
    assert_eq!(remote_resolve("  ", "/opt", home), "/opt");
}

#[test]
fn local_paths_and_listing() {
    let home = Path::new("/Users/sam");
    assert_eq!(local_display(Path::new("/Users/sam"), Some(home)), "~");
    assert_eq!(
        local_display(Path::new("/Users/sam/Downloads"), Some(home)),
        "~/Downloads"
    );
    assert_eq!(local_display(Path::new("/opt"), Some(home)), "/opt");
    assert_eq!(
        local_resolve("~/Desktop", Path::new("/tmp"), Some(home)),
        PathBuf::from("/Users/sam/Desktop")
    );
    assert_eq!(
        local_resolve("x", Path::new("/tmp"), Some(home)),
        PathBuf::from("/tmp/x")
    );

    let dir = std::env::temp_dir().join(format!("opnterm-files-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    std::fs::write(dir.join("a.txt"), b"hello").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(dir.join("sub"), dir.join("link-to-sub")).unwrap();
    let mut list = read_local_dir(&dir).unwrap();
    sort_entries(&mut list);
    let a = list.iter().find(|e| e.name == "a.txt").unwrap();
    assert_eq!((a.kind, a.size), (FileKind::File, Some(5)));
    assert!(a.modified.is_some());
    assert_eq!(
        list.iter().find(|e| e.name == "sub").unwrap().kind,
        FileKind::Folder
    );
    #[cfg(unix)]
    assert_eq!(
        list.iter().find(|e| e.name == "link-to-sub").unwrap().kind,
        FileKind::Folder
    );
    let err = read_local_dir(&dir.join("missing")).unwrap_err();
    assert!(err.ends_with("it does not exist"), "{err}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn transfer_rows() {
    let mut r = TransferRow {
        id: 1,
        name: "backup.tar.gz".into(),
        direction: Direction::Download,
        done: 61_000_000,
        total: Some(340_000_000),
        state: TransferState::Running,
    };
    assert_eq!(r.label(), "\u{2193} backup.tar.gz");
    assert_eq!(r.status_text(), "61 MB of 340 MB");
    assert!((r.fraction().unwrap() - 0.179).abs() < 0.01);
    r.state = TransferState::Done;
    assert_eq!(r.status_text(), "Done \u{b7} 340 MB");
    assert_eq!(r.fraction(), Some(1.0));
    let rows = vec![
        r.clone(),
        TransferRow {
            id: 2,
            state: TransferState::Running,
            ..r.clone()
        },
        TransferRow {
            id: 3,
            state: TransferState::Running,
            ..r
        },
    ];
    assert_eq!(transfers_summary(&rows), "2 active \u{b7} 1 finished");
    assert_eq!(transfers_summary(&[]), "");
}

#[test]
fn delete_questions() {
    let (t, b) = delete_question(&["old.log".into()], 0);
    assert_eq!(t, "Delete \u{201c}old.log\u{201d}?");
    assert_eq!(b, "This cannot be undone.");
    let (t, b) = delete_question(&["a".into(), "b".into(), "c".into()], 1);
    assert_eq!(t, "Delete 2 files and 1 folder?");
    assert!(b.starts_with("Folders are deleted"));
}

#[test]
fn shell_folder_sources() {
    // OSC 7 wins.
    assert_eq!(
        shell_folder(Some("/opt/stacks/OpnTerm"), Some("x@y: ~"), None).as_deref(),
        Some("/opt/stacks/OpnTerm")
    );
    // Ubuntu's default title: "user@host: dir".
    assert_eq!(
        shell_folder(
            None,
            Some("sysadmin@media-server: /opt/stacks/OpnTerm"),
            None
        )
        .as_deref(),
        Some("/opt/stacks/OpnTerm")
    );
    assert_eq!(
        shell_folder(None, Some("sysadmin@media-server: ~/apps"), None).as_deref(),
        Some("~/apps")
    );
    // A title that is not user@host (vim, htop) falls through to the prompt.
    assert_eq!(
        shell_folder(
            None,
            Some("vim notes.md"),
            Some("sysadmin@media-server:/etc$ ")
        )
        .as_deref(),
        Some("/etc")
    );
    // Prompt with a command typed after it; root prompt.
    assert_eq!(
        shell_folder(None, None, Some("sysadmin@media:/opt/stacks$ ls -la")).as_deref(),
        Some("/opt/stacks")
    );
    assert_eq!(
        shell_folder(None, None, Some("root@nas:~# ")).as_deref(),
        Some("~")
    );
    // Nothing usable.
    assert_eq!(shell_folder(None, None, Some("core-sw01#")), None);
    assert_eq!(shell_folder(None, Some("htop"), Some("$ ")), None);
    assert_eq!(shell_folder(None, None, Some("echo a@b: c$ d")), None);
}

#[test]
fn breadcrumbs_and_ancestors() {
    assert_eq!(breadcrumbs("/"), vec![("/".to_string(), "/".to_string())]);
    let b = breadcrumbs("/opt/stacks/app");
    let labels: Vec<_> = b.iter().map(|(l, _)| l.as_str()).collect();
    let paths: Vec<_> = b.iter().map(|(_, p)| p.as_str()).collect();
    assert_eq!(labels, ["/", "opt", "stacks", "app"]);
    assert_eq!(paths, ["/", "/opt", "/opt/stacks", "/opt/stacks/app"]);
    assert_eq!(ancestors("/opt/stacks"), ["/", "/opt", "/opt/stacks"]);
}

#[test]
fn back_and_forward() {
    let mut h = History::default();
    assert!(!h.can_back());
    h.visit("/home", "/opt");
    h.visit("/opt", "/opt/stacks");
    assert_eq!(h.back("/opt/stacks").as_deref(), Some("/opt"));
    assert_eq!(h.back("/opt").as_deref(), Some("/home"));
    assert!(!h.can_back() && h.can_forward());
    assert_eq!(h.forward("/home").as_deref(), Some("/opt"));
    // A new visit clears forward.
    h.visit("/opt", "/etc");
    assert!(!h.can_forward());
    // Visiting the same folder or from nothing is not history.
    h.visit("/etc", "/etc");
    h.visit("", "/x");
    assert_eq!(h.back("/etc").as_deref(), Some("/opt"));
}

#[test]
fn sorting_searching_and_tiles() {
    let mut big = e("big.iso", FileKind::File, Some(3_800_000_000));
    big.modified = Some(10);
    let mut small = e("a.txt", FileKind::File, Some(5));
    small.modified = Some(20);
    let mut link = e("bin", FileKind::Folder, None);
    link.link_target = Some("usr/bin".into());
    let list = vec![
        big.clone(),
        small.clone(),
        link.clone(),
        e("etc", FileKind::Folder, None),
        e(".env", FileKind::File, Some(1)),
    ];
    let names = |v: Vec<FileEntry>| v.into_iter().map(|e| e.name).collect::<Vec<_>>();
    assert_eq!(
        names(shown_entries(&list, false, "", SortBy::Name, true)),
        ["bin", "etc", "a.txt", "big.iso"]
    );
    assert_eq!(
        names(shown_entries(&list, false, "", SortBy::Size, false)),
        ["etc", "bin", "big.iso", "a.txt"]
    );
    assert_eq!(
        names(shown_entries(&list, false, "", SortBy::Modified, false)),
        ["etc", "bin", "a.txt", "big.iso"]
    );
    assert_eq!(
        names(shown_entries(&list, true, "ENV", SortBy::Name, true)),
        [".env"]
    );
    assert_eq!(tile_subtitle(&link), "\u{2192} usr/bin");
    assert_eq!(tile_subtitle(&big), "3.8 GB");
    assert_eq!(tile_subtitle(&e("etc", FileKind::Folder, None)), "");
    assert_eq!(items_text(24, 24, false), "24 items");
    assert_eq!(items_text(1, 1, false), "1 item");
    assert_eq!(items_text(3, 24, true), "3 of 24 items");
    assert_eq!(SortBy::ALL.map(SortBy::label), ["Name", "Size", "Modified"]);
}

#[test]
fn edit_on_mac_paths_and_stamps() {
    let base = Path::new("/tmp/OpnTerm Edit");
    assert_eq!(
        edit_copy_path(base, 7, "/etc/nginx/nginx.conf"),
        PathBuf::from("/tmp/OpnTerm Edit/7/nginx.conf")
    );
    assert_eq!(
        edit_copy_path(base, 1, "/"),
        PathBuf::from("/tmp/OpnTerm Edit/1/file")
    );
    let mut f = e("app.yml", FileKind::File, Some(120));
    f.modified = Some(1000);
    assert_eq!(stamp_of(&f), (Some(1000), Some(120)));
    assert!(!remote_changed(
        (Some(1000), Some(120)),
        (Some(1000), Some(120))
    ));
    assert!(remote_changed(
        (Some(1000), Some(120)),
        (Some(1001), Some(120))
    ));
    assert!(remote_changed(
        (Some(1000), Some(120)),
        (Some(1000), Some(121))
    ));
}

fn names(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn click_selection_modes() {
    let order = names(&["a", "b", "c", "d", "e"]);
    let (c, a) = click_selection(&[], None, &order, "b", ClickMode::Single);
    assert_eq!((c.clone(), a.as_deref()), (names(&["b"]), Some("b")));
    // ⌘-click adds, in view order.
    let (c, a) = click_selection(&c, a.as_deref(), &order, "d", ClickMode::Toggle);
    assert_eq!((c.clone(), a.as_deref()), (names(&["b", "d"]), Some("d")));
    let (c2, _) = click_selection(&c, a.as_deref(), &order, "a", ClickMode::Toggle);
    assert_eq!(c2, names(&["a", "b", "d"]));
    // ⌘-click on a chosen item removes it.
    let (c, a) = click_selection(&c, a.as_deref(), &order, "d", ClickMode::Toggle);
    assert_eq!((c.clone(), a.as_deref()), (names(&["b"]), Some("b")));
    // Shift-click: anchor to clicked, either direction.
    let (c, a) = click_selection(&c, a.as_deref(), &order, "e", ClickMode::Range);
    assert_eq!((c, a.as_deref()), (names(&["b", "c", "d", "e"]), Some("b")));
    let (c, _) = click_selection(&[], Some("d"), &order, "a", ClickMode::Range);
    assert_eq!(c, names(&["a", "b", "c", "d"]));
    // No anchor: acts like a plain click.
    let (c, _) = click_selection(&[], None, &order, "c", ClickMode::Range);
    assert_eq!(c, names(&["c"]));
}

#[test]
fn the_delete_question_counts_files_and_folders() {
    let n = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(delete_question(&n(&["a", "b"]), 0).0, "Delete 2 files?");
    assert_eq!(delete_question(&n(&["a", "b"]), 2).0, "Delete 2 folders?");
    assert_eq!(
        delete_question(&n(&["a", "b", "c"]), 2).0,
        "Delete 1 file and 2 folders?"
    );
}

#[test]
fn the_header_box_chooses_all_or_none() {
    use opnterm_core::files::{download_name, toggle_all};
    let n = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let shown = n(&["a", "b"]);
    assert_eq!(toggle_all(&[], &shown), shown);
    assert_eq!(toggle_all(&n(&["b"]), &shown), shown);
    assert_eq!(toggle_all(&shown, &shown), n(&[]));
    assert_eq!(toggle_all(&[], &[]), n(&[]));
    assert_eq!(download_name("/var/log/", &shown), "log.zip");
    assert_eq!(download_name("/", &shown), "Files.zip");
    assert_eq!(download_name("/var/log", &n(&["nginx"])), "nginx.zip");
}
