// SPDX-License-Identifier: GPL-3.0-or-later
//! End-to-end: the bridge signs in to the test SSH server, runs a command
//! and reads it back from the screen, the way the Android app does.
//! Needs the fixtures: `docker compose -f tests/fixtures/compose.yml up -d`.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use opnterm_mobile::{
    Core, DockerAction, DockerFilter, DockerListing, DockerResourceKind, FeatureSetting,
    HostAboutInput, HostInput, NetworkChoice, Prompt, Screen, ServiceActionKind, ServicesFilter,
    ServicesListing, Session, SessionListener, TmuxListing, services_shown,
};

#[derive(Debug)]
enum Event {
    Screen,
    Prompt(Prompt),
    Connected,
    Closed(String),
}

struct Listener(std::sync::Mutex<Sender<Event>>);

impl Listener {
    fn new() -> (Arc<Self>, Receiver<Event>) {
        let (tx, rx) = channel();
        (Arc::new(Listener(std::sync::Mutex::new(tx))), rx)
    }
    fn push(&self, e: Event) {
        let _ = self.0.lock().unwrap().send(e);
    }
}

impl SessionListener for Listener {
    fn on_screen_changed(&self) {
        self.push(Event::Screen);
    }
    fn on_prompt(&self, prompt: Prompt) {
        self.push(Event::Prompt(prompt));
    }
    fn on_connected(&self) {
        self.push(Event::Connected);
    }
    fn on_closed(&self, reason: String) {
        self.push(Event::Closed(reason));
    }
}

const WAIT: Duration = Duration::from_secs(20);

fn text(screen: &Screen) -> String {
    screen
        .lines
        .iter()
        .map(|l| l.runs.iter().map(|r| r.text.as_str()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Answers questions the way `answers` says until the session connects.
/// Returns the prompts seen.
fn connect(session: &Session, events: &Receiver<Event>, password: Option<&str>) -> Vec<Prompt> {
    connect_saving(session, events, password, "nothing")
}

/// [`connect`], the login typed saved for `save`.
fn connect_saving(
    session: &Session,
    events: &Receiver<Event>,
    password: Option<&str>,
    save: &str,
) -> Vec<Prompt> {
    let mut seen = Vec::new();
    loop {
        match events
            .recv_timeout(WAIT)
            .expect("no event from the session")
        {
            Event::Connected => return seen,
            Event::Closed(r) => panic!("closed while connecting: {r}"),
            Event::Screen => {}
            Event::Prompt(p) => {
                match &p {
                    Prompt::HostKey { id, .. } => session.answer_host_key(*id, true),
                    Prompt::Credentials { id, .. } => session.answer_credentials(
                        *id,
                        "opnterm".into(),
                        password.expect("unexpected credentials prompt").into(),
                        save.into(),
                    ),
                    Prompt::KeyboardInteractive { id, fields, .. } => session
                        .answer_keyboard_interactive(
                            *id,
                            fields.iter().map(|_| "opnterm".to_string()).collect(),
                        ),
                }
                seen.push(p);
            }
        }
    }
}

fn wait_for(session: &Session, events: &Receiver<Event>, needle: &str) -> Screen {
    let deadline = Instant::now() + WAIT;
    loop {
        let screen = session.screen();
        if text(&screen).contains(needle) {
            return screen;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(
            !left.is_zero(),
            "never saw {needle:?}; screen:\n{}",
            text(&screen)
        );
        if let Ok(Event::Closed(r)) = events.recv_timeout(left) {
            panic!("closed: {r}");
        }
    }
}

fn host(core: &Core, password: Option<&str>) -> String {
    core.save_host(HostInput {
        id: None,
        name: "test sshd".into(),
        address: "127.0.0.1".into(),
        port: Some(2222),
        protocol: "ssh".into(),
        username: "opnterm".into(),
        password: password.map(str::to_string),
        network: NetworkChoice::Inherit,
        workspace_id: None,
        tmux: None,
        private_key: None,
        key_passphrase: None,
        jump_host_id: None,
        about: None,
        credential_id: None,
        sections: None,
        winrm_http: None,
    })
    .unwrap()
}

#[test]
#[ignore = "needs docker"]
fn signs_in_runs_a_command_and_remembers_the_host_key() {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(dir.path().to_string_lossy().into_owned()).unwrap();
    core.create_vault("correct horse".into()).unwrap();
    let id = host(&core, Some("opnterm"));

    let (listener, events) = Listener::new();
    let session = core.clone().connect(id.clone(), 80, 24, listener).unwrap();
    let prompts = connect(&session, &events, None);
    assert!(
        matches!(prompts.as_slice(), [Prompt::HostKey { fingerprint, .. }] if fingerprint.starts_with("SHA256:")),
        "{prompts:?}"
    );
    session.send_text("echo bridge-$((40+2))\n".into());
    let screen = wait_for(&session, &events, "bridge-42");
    assert_eq!((screen.cols, screen.rows), (80, 24));

    session.resize(100, 30);
    session.send_text("stty size\n".into());
    wait_for(&session, &events, "30 100");

    session.disconnect();
    let closed = loop {
        if let Event::Closed(r) = events.recv_timeout(WAIT).unwrap() {
            break r;
        }
    };
    assert!(!closed.is_empty());
    assert!(!session.is_connected());

    // The trusted key was saved: no question the second time.
    let (listener, events) = Listener::new();
    let again = core.clone().connect(id, 80, 24, listener).unwrap();
    assert!(connect(&again, &events, None).is_empty());
    again.disconnect();
}

#[test]
#[ignore = "needs docker"]
fn asks_for_the_password_when_none_is_saved() {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(dir.path().to_string_lossy().into_owned()).unwrap();
    core.create_vault("correct horse".into()).unwrap();
    let id = host(&core, None);

    let (listener, events) = Listener::new();
    let session = core.clone().connect(id, 80, 24, listener).unwrap();
    let prompts = connect(&session, &events, Some("opnterm"));
    assert!(
        prompts
            .iter()
            .any(|p| matches!(p, Prompt::Credentials { username: Some(u), .. } if u == "opnterm")),
        "{prompts:?}"
    );
    session.send_text("echo asked-ok\n".into());
    wait_for(&session, &events, "asked-ok");
    session.disconnect();
}

#[test]
#[ignore = "needs docker"]
fn a_typed_login_can_be_saved_for_the_next_time() {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(dir.path().to_string_lossy().into_owned()).unwrap();
    core.create_vault("correct horse".into()).unwrap();
    let id = host(&core, None);

    let (listener, events) = Listener::new();
    let session = core.clone().connect(id.clone(), 80, 24, listener).unwrap();
    let prompts = connect_saving(&session, &events, Some("opnterm"), "host");
    let offered = prompts.iter().find_map(|p| match p {
        Prompt::Credentials { save, .. } => {
            Some(save.iter().map(|c| c.label.clone()).collect::<Vec<_>>())
        }
        _ => None,
    });
    assert_eq!(offered.unwrap(), ["This host", "Don\u{2019}t save"]);
    session.disconnect();

    let (listener, events) = Listener::new();
    let again = core.clone().connect(id, 80, 24, listener).unwrap();
    assert!(connect(&again, &events, None).is_empty(), "asked again");
    again.disconnect();
}

#[test]
#[ignore = "needs docker"]
fn a_wrong_password_closes_with_a_reason() {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(dir.path().to_string_lossy().into_owned()).unwrap();
    core.create_vault("correct horse".into()).unwrap();
    let id = host(&core, Some("not-the-password"));

    let (listener, events) = Listener::new();
    let session = core.clone().connect(id, 80, 24, listener).unwrap();
    let reason = loop {
        match events.recv_timeout(WAIT).expect("no event") {
            Event::Prompt(Prompt::HostKey { id, .. }) => session.answer_host_key(id, true),
            Event::Prompt(other) => session.cancel_prompt(match other {
                Prompt::Credentials { id, .. } | Prompt::KeyboardInteractive { id, .. } => id,
                Prompt::HostKey { id, .. } => id,
            }),
            Event::Closed(r) => break r,
            Event::Connected => panic!("signed in with a wrong password"),
            Event::Screen => {}
        }
    };
    assert!(!reason.is_empty());
    assert!(!session.is_connected());
}

/// The bug report: typing past the edge at an installer's prompt (plain line
/// mode, the system echoes the erasing) and then erasing it all.
#[test]
#[ignore = "needs docker"]
fn erasing_typed_text_works_across_a_wrapped_line() {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(dir.path().to_string_lossy().into_owned()).unwrap();
    core.create_vault("correct horse".into()).unwrap();
    let id = host(&core, Some("opnterm"));
    let (listener, events) = Listener::new();
    let session = core.clone().connect(id, 20, 10, listener).unwrap();
    connect(&session, &events, None);
    // Split strings, so the echoed command line doesn't match the waits.
    session.send_text(
        "clear; stty sane; printf 'Na''me: '; read -r x; echo \"go\"\"t [$x]\"\n".into(),
    );
    wait_for(&session, &events, "Name: ");
    // 20 columns: "Name: " plus 20 characters wraps onto the next line.
    // Letters outside hex, so a container's hostname in the prompt
    // (0abcf68f5f84) can't look like text left over.
    session.send_text("zyxwvutsrqponmlkjihg".into());
    wait_for(&session, &events, "jihg");
    for _ in 0..20 {
        session.send_key(opnterm_mobile::KeyCode::Backspace, false, false, false);
    }
    session.send_text("ok\n".into());
    let screen = wait_for(&session, &events, "got [");
    let all = text(&screen);
    assert!(all.contains("got [ok]"), "{all}");
    // Nothing that was erased is left on screen.
    assert!(!all.contains("zyx") && !all.contains("jihg"), "{all}");
    session.disconnect();
}

#[test]
#[ignore = "needs docker"]
fn tmux_list_rename_attach_and_end() {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(dir.path().to_string_lossy().into_owned()).unwrap();
    core.create_vault("correct horse".into()).unwrap();
    let id = host(&core, Some("opnterm"));
    let names = |list: &Session| match list.tmux_sessions().unwrap() {
        TmuxListing::Sessions { list } => list.into_iter().map(|s| s.name).collect::<Vec<_>>(),
        TmuxListing::NoTmux => panic!("the fixture has tmux"),
    };

    // A terminal in a new session, named after the host.
    let (listener, events) = Listener::new();
    let term = core
        .clone()
        .connect_tmux(id.clone(), None, Vec::new(), 80, 24, listener)
        .unwrap();
    connect(&term, &events, None);
    std::thread::sleep(Duration::from_secs(2));
    term.send_text("export MARK=phone-$((40+2))\n".into());

    // The list: that session; renamed.
    let (listener, events) = Listener::new();
    let list = core.clone().open_tmux(id.clone(), listener).unwrap();
    connect(&list, &events, None);
    assert!(
        names(&list).contains(&"opnterm-test-sshd".to_string()),
        "{:?}",
        names(&list)
    );
    let sid = match list.tmux_sessions().unwrap() {
        TmuxListing::Sessions { list } => {
            list.into_iter()
                .find(|s| s.name == "opnterm-test-sshd")
                .unwrap()
                .id
        }
        TmuxListing::NoTmux => unreachable!(),
    };
    list.tmux_rename(sid.clone(), "phone work".into()).unwrap();
    assert!(names(&list).contains(&"phone work".to_string()));
    assert!(list.tmux_rename(sid.clone(), " ".into()).is_err());
    term.disconnect();

    // Attaching to it by name finds the same shell.
    let (listener, events) = Listener::new();
    let again = core
        .clone()
        .connect_tmux(
            id.clone(),
            Some("phone work".into()),
            Vec::new(),
            80,
            24,
            listener,
        )
        .unwrap();
    connect(&again, &events, None);
    std::thread::sleep(Duration::from_secs(2));
    again.send_text("echo $MARK-again\n".into());
    wait_for(&again, &events, "phone-42-again");
    again.disconnect();

    // Ended: gone from the list.
    list.tmux_end(sid).unwrap();
    assert!(!names(&list).contains(&"phone work".to_string()));
    list.disconnect();
}

/// The services-box fixture (port 2250): a pretend systemd with sudo
/// (#107). Its state lives in the container, so this leaves web running.
#[test]
#[ignore = "needs docker"]
fn services_list_act_through_sudo_and_read_logs() {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(dir.path().to_string_lossy().into_owned()).unwrap();
    core.create_vault("correct horse".into()).unwrap();
    let mut input = HostInput {
        id: None,
        name: "services box".into(),
        address: "127.0.0.1".into(),
        port: Some(2250),
        protocol: "ssh".into(),
        username: "opnterm".into(),
        password: Some("opnterm".into()),
        network: NetworkChoice::Inherit,
        workspace_id: None,
        tmux: None,
        private_key: None,
        key_passphrase: None,
        jump_host_id: None,
        about: None,
        credential_id: None,
        sections: None,
        winrm_http: None,
    };
    let id = core.save_host(input.clone()).unwrap();
    let (listener, events) = Listener::new();
    let list = core.clone().open_tmux(id.clone(), listener).unwrap();
    connect(&list, &events, None);

    // The list, failed first; pins on top.
    let ServicesListing::Services { list: all } = list.services_list().unwrap() else {
        panic!("the fixture pretends to be systemd");
    };
    let names =
        |l: Vec<opnterm_mobile::ServiceInfo>| l.into_iter().map(|s| s.name).collect::<Vec<_>>();
    let shown = |pins: Vec<String>| {
        names(services_shown(
            all.clone(),
            ServicesFilter::All,
            String::new(),
            pins,
        ))
    };
    assert_eq!(shown(vec![]), ["backup", "cron", "idle", "web"]);
    let pins = core
        .toggle_service_pin(id.clone(), "web.service".into())
        .unwrap();
    assert_eq!(core.pinned_services(id.clone()).unwrap(), pins);
    assert_eq!(shown(pins), ["web", "backup", "cron", "idle"]);
    let web = all.iter().find(|s| s.name == "web").unwrap().clone();

    // Without a sudo password it says one is needed; with it, it works.
    let e = core
        .service_action(
            list.clone(),
            id.clone(),
            web.clone(),
            ServiceActionKind::Restart,
        )
        .unwrap_err()
        .to_string();
    assert!(e.contains("This needs root"), "{e}");
    input.id = Some(id.clone());
    input.password = None;
    input.about = Some(HostAboutInput {
        folder_id: None,
        tags: vec![],
        colour: None,
        icon: None,
        parent_id: None,
        notes: String::new(),
        sudo_password: Some("opnterm".into()),
        then_through: vec![],
        features: vec![FeatureSetting {
            key: "services".into(),
            on: Some(true),
        }],
        files_path: None,
        terminal_theme: None,
    });
    core.save_host(input).unwrap();
    // Saving the host keeps its pins.
    assert_eq!(core.pinned_services(id.clone()).unwrap(), ["web.service"]);
    let done = core
        .service_action(
            list.clone(),
            id.clone(),
            web.clone(),
            ServiceActionKind::Restart,
        )
        .unwrap();
    assert_eq!(done, "Restarted web.");

    // Status and unit file.
    let rows = list.service_detail("web.service".into()).unwrap();
    let pid = rows.iter().find(|r| r.label == "Main PID").unwrap();
    assert_eq!(pid.value, "100");
    let unit = list.service_unit_file("web.service".into()).unwrap();
    assert!(unit.contains("ExecStart=/usr/bin/web"), "{unit}");

    // The log: hidden from the user, read through sudo, then followed.
    let logs = |after: Option<String>, root: bool| {
        core.service_logs(
            list.clone(),
            id.clone(),
            "web.service".into(),
            200,
            String::new(),
            String::new(),
            after,
            root,
        )
        .unwrap()
    };
    let hidden = logs(None, false);
    assert!(hidden.partial && hidden.lines.is_empty(), "{hidden:?}");
    let seen = logs(None, true);
    assert!(!seen.partial, "{seen:?}");
    assert!(
        seen.lines.iter().any(|l| l.contains("restart done")),
        "{seen:?}"
    );
    core.service_action(
        list.clone(),
        id.clone(),
        web.clone(),
        ServiceActionKind::Reload,
    )
    .unwrap();
    let more = logs(seen.cursor.clone(), true);
    assert!(
        more.lines.len() == 1 && more.lines[0].contains("reload done"),
        "{more:?}"
    );
    list.disconnect();
}

#[test]
#[ignore = "needs docker"]
fn pasting_an_image_copies_it_and_types_its_path() {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(dir.path().to_string_lossy().into_owned()).unwrap();
    core.create_vault("correct horse".into()).unwrap();
    let id = host(&core, Some("opnterm"));
    let (listener, events) = Listener::new();
    let term = core.clone().connect(id, 120, 24, listener).unwrap();
    connect(&term, &events, None);
    wait_for(&term, &events, "$");
    term.send_text("wc -c ".into());
    let png = vec![0x89u8, b'P', b'N', b'G', 0, 1, 2, 3, 4, 5, 6, 7];
    let note = term
        .clone()
        .paste_images(
            vec![opnterm_mobile::PastedImage {
                mime: "image/png".into(),
                name: String::new(),
                bytes: png,
            }],
            String::new(),
        )
        .unwrap();
    assert!(note.starts_with("Image pasted as /"), "{note}");
    assert!(note.contains("/.cache/opnterm/paste/"), "{note}");
    term.send_text("\n".into());
    wait_for(&term, &events, "12 /");
    // Not an image: refused, nothing typed.
    assert!(
        term.clone()
            .paste_images(
                vec![opnterm_mobile::PastedImage {
                    mime: "text/plain".into(),
                    name: "a.txt".into(),
                    bytes: b"x".to_vec(),
                }],
                String::new(),
            )
            .is_err()
    );
    term.disconnect();
}

struct Progress(std::sync::Mutex<u64>);
impl opnterm_mobile::TransferListener for Progress {
    fn on_progress(&self, done: u64) {
        *self.0.lock().unwrap() = done;
    }
}

#[test]
#[ignore = "needs docker"]
fn files_lists_copies_renames_and_deletes() {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(dir.path().to_string_lossy().into_owned()).unwrap();
    core.create_vault("correct horse".into()).unwrap();
    let id = host(&core, Some("opnterm"));
    let (listener, events) = Listener::new();
    let term = core.clone().connect(id, 120, 24, listener).unwrap();
    connect(&term, &events, None);
    wait_for(&term, &events, "$");

    let files = term.clone().open_files().unwrap();
    let home = files.home().unwrap();
    let work = format!("files-test-{}", std::process::id());
    files.new_folder(home.clone(), work.clone()).unwrap();
    let folder = format!("{home}/{work}");
    assert!(files.is_folder(folder.clone()).unwrap());
    let listed = files.list(home.clone()).unwrap();
    assert!(
        listed.iter().any(|f| f.name == work && f.folder),
        "{listed:?}"
    );

    // Up and back down.
    let local = dir.path().join("up.txt");
    std::fs::write(&local, b"hello files").unwrap();
    let progress = Arc::new(Progress(std::sync::Mutex::new(0)));
    let remote = files
        .upload(
            local.to_string_lossy().into_owned(),
            folder.clone(),
            "up.txt".into(),
            progress.clone(),
        )
        .unwrap();
    assert_eq!(remote, format!("{folder}/up.txt"));
    assert_eq!(*progress.0.lock().unwrap(), 11);
    let back = dir.path().join("back.txt");
    let n = files
        .download(
            remote.clone(),
            back.to_string_lossy().into_owned(),
            progress,
        )
        .unwrap();
    assert_eq!(n, 11);
    assert_eq!(std::fs::read(&back).unwrap(), b"hello files");

    files.rename(remote, "renamed.txt".into()).unwrap();
    let inside = files.list(folder.clone()).unwrap();
    assert_eq!(
        inside.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(),
        ["renamed.txt"]
    );
    assert_eq!(inside[0].size, Some(11));
    assert!(files.rename(inside[0].path.clone(), "a/b".into()).is_err());

    files.delete(folder.clone(), true).unwrap();
    assert!(!files.list(home).unwrap().iter().any(|f| f.name == work));
    files.disconnect();
    term.disconnect();
}

#[test]
#[ignore = "needs docker"]
fn signs_in_with_an_ssh_key_and_keeps_it_on_edit() {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(dir.path().to_string_lossy().into_owned()).unwrap();
    core.create_vault("correct horse".into()).unwrap();
    let key = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/keys/id_ed25519"
    ))
    .unwrap();
    // The test key has a passphrase.
    assert!(opnterm_mobile::check_ssh_key(key.clone(), None).is_err());
    assert!(opnterm_mobile::check_ssh_key(key.clone(), Some("nope".into())).is_err());
    let public = opnterm_mobile::check_ssh_key(key.clone(), Some("opnterm".into())).unwrap();
    let input = |id: Option<String>, private_key: Option<String>| HostInput {
        id,
        name: "test sshd".into(),
        address: "127.0.0.1".into(),
        port: Some(2222),
        protocol: "ssh".into(),
        username: "opnterm".into(),
        password: None,
        network: NetworkChoice::Inherit,
        workspace_id: None,
        tmux: None,
        private_key,
        key_passphrase: None,
        jump_host_id: None,
        about: None,
        credential_id: None,
        sections: None,
        winrm_http: None,
    };
    // A wrong passphrase is refused when saving.
    let mut wrong = input(None, Some(key.clone()));
    wrong.key_passphrase = Some("nope".into());
    assert!(core.save_host(wrong).is_err());
    let mut first = input(None, Some(key));
    first.key_passphrase = Some("opnterm".into());
    let id = core.save_host(first).unwrap();
    // An edit that doesn't touch the key keeps it.
    core.save_host(input(Some(id.clone()), None)).unwrap();
    let h = core
        .hosts()
        .unwrap()
        .into_iter()
        .find(|h| h.id == id)
        .unwrap();
    // Shown from the key's clear part (without its comment).
    let shown = h.public_key.unwrap();
    assert!(public.starts_with(&shown), "{shown} / {public}");

    // Signs in with the key: no password asked.
    let (listener, events) = Listener::new();
    let term = core.clone().connect(id.clone(), 120, 24, listener).unwrap();
    let asked = connect(&term, &events, None);
    assert!(
        asked.iter().all(|p| matches!(p, Prompt::HostKey { .. })),
        "{asked:?}"
    );
    wait_for(&term, &events, "$");
    term.disconnect();

    // Removed: back to asking every time.
    core.save_host(input(Some(id.clone()), Some(String::new())))
        .unwrap();
    let h = core
        .hosts()
        .unwrap()
        .into_iter()
        .find(|h| h.id == id)
        .unwrap();
    assert_eq!(h.public_key, None);
}

#[test]
#[ignore = "needs docker"]
fn connects_through_a_jump_host() {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(dir.path().to_string_lossy().into_owned()).unwrap();
    core.create_vault("correct horse".into()).unwrap();
    let jump = host(&core, Some("opnterm"));
    // From inside the fixture, the target is the fixture itself.
    let target = core
        .save_host(HostInput {
            id: None,
            name: "behind the jump host".into(),
            address: "127.0.0.1".into(),
            port: Some(2222),
            protocol: "ssh".into(),
            username: "opnterm".into(),
            password: Some("opnterm".into()),
            network: NetworkChoice::Inherit,
            workspace_id: None,
            tmux: None,
            private_key: None,
            key_passphrase: None,
            jump_host_id: Some(jump.clone()),
            about: None,
            credential_id: None,
            sections: None,
            winrm_http: None,
        })
        .unwrap();
    let h = core
        .hosts()
        .unwrap()
        .into_iter()
        .find(|h| h.id == target)
        .unwrap();
    assert_eq!(h.jump_host_id.as_deref(), Some(jump.as_str()));

    let (listener, events) = Listener::new();
    let term = core
        .clone()
        .connect(target.clone(), 120, 24, listener)
        .unwrap();
    connect(&term, &events, None);
    wait_for(&term, &events, "$");
    // Through the jump host, the target sees a connection from itself.
    term.send_text("echo from-$SSH_CLIENT\n".into());
    wait_for(&term, &events, "from-127.0.0.1 ");
    term.disconnect();

    // Not itself, and not a host that isn't there.
    let mut bad = HostInput {
        id: Some(target.clone()),
        name: "behind the jump host".into(),
        address: "127.0.0.1".into(),
        port: Some(2222),
        protocol: "ssh".into(),
        username: "opnterm".into(),
        password: None,
        network: NetworkChoice::Inherit,
        workspace_id: None,
        tmux: None,
        private_key: None,
        key_passphrase: None,
        jump_host_id: Some(target.clone()),
        about: None,
        credential_id: None,
        sections: None,
        winrm_http: None,
    };
    assert!(core.save_host(bad.clone()).is_err());
    bad.jump_host_id = Some(String::new());
    core.save_host(bad).unwrap();
    let h = core
        .hosts()
        .unwrap()
        .into_iter()
        .find(|h| h.id == target)
        .unwrap();
    assert_eq!(h.jump_host_id, None);
}

#[test]
fn closing_a_server_tab_follows_the_setting() {
    use opnterm_mobile::{
        ServerCloseAction, server_close_action, server_close_choices, server_close_texts,
    };
    let keys: Vec<String> = server_close_choices()
        .into_iter()
        .map(|c| c[0].clone())
        .collect();
    assert_eq!(keys, ["end", "keep", "ask"]);
    assert_eq!(
        server_close_action("end".into(), false),
        ServerCloseAction::End
    );
    assert_eq!(
        server_close_action("end".into(), true),
        ServerCloseAction::KeepTmux
    );
    assert_eq!(
        server_close_action("keep".into(), false),
        ServerCloseAction::Keep
    );
    assert_eq!(
        server_close_action("ask".into(), true),
        ServerCloseAction::Ask
    );
    assert_eq!(
        server_close_action("".into(), false),
        ServerCloseAction::End
    );
    let t = server_close_texts("Media Server".into());
    assert!(t.ask_title.contains("Media Server"));
    assert!(t.kept_tmux.contains("tmux"));
}

/// The docker-box fixture (port 2251): a pretend docker that refuses the
/// user, with sudo (#106). Its state lives in the container, so this leaves
/// shop-db-1 running.
#[test]
#[ignore = "needs docker"]
fn docker_list_act_through_sudo_and_read() {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(dir.path().to_string_lossy().into_owned()).unwrap();
    core.create_vault("correct horse".into()).unwrap();
    let mut input = HostInput {
        id: None,
        name: "docker box".into(),
        address: "127.0.0.1".into(),
        port: Some(2251),
        protocol: "ssh".into(),
        username: "opnterm".into(),
        password: Some("opnterm".into()),
        network: NetworkChoice::Inherit,
        workspace_id: None,
        tmux: None,
        private_key: None,
        key_passphrase: None,
        jump_host_id: None,
        about: None,
        credential_id: None,
        sections: None,
        winrm_http: None,
    };
    let id = core.save_host(input.clone()).unwrap();
    let (listener, events) = Listener::new();
    let conn = core.clone().open_tmux(id.clone(), listener).unwrap();
    connect(&conn, &events, None);

    // Without a sudo password: the user may not use Docker.
    assert_eq!(
        core.docker_list(conn.clone(), id.clone(), false).unwrap(),
        DockerListing::Denied
    );
    input.id = Some(id.clone());
    input.password = None;
    input.about = Some(HostAboutInput {
        folder_id: None,
        tags: vec![],
        colour: None,
        icon: None,
        parent_id: None,
        notes: String::new(),
        sudo_password: Some("opnterm".into()),
        then_through: vec![],
        features: vec![FeatureSetting {
            key: "docker".into(),
            on: Some(true),
        }],
        files_path: None,
        terminal_theme: None,
    });
    core.save_host(input).unwrap();
    // With one, it switches to sudo by itself and says so.
    let DockerListing::Containers { list, sudo } =
        core.docker_list(conn.clone(), id.clone(), false).unwrap()
    else {
        panic!("the fixture pretends to be docker");
    };
    assert!(sudo);
    let groups = opnterm_mobile::docker_grouped(list.clone(), DockerFilter::All, String::new());
    assert_eq!(groups[0].project.as_ref().unwrap().name, "shop");
    let db = list.iter().find(|c| c.name == "shop-db-1").unwrap().clone();

    let said = core
        .docker_action(
            conn.clone(),
            id.clone(),
            true,
            db.clone(),
            DockerAction::Stop,
        )
        .unwrap();
    assert_eq!(said, "Stopped shop-db-1.");
    let said = core
        .docker_action(conn.clone(), id.clone(), true, db, DockerAction::Start)
        .unwrap();
    assert_eq!(said, "Started shop-db-1.");

    let logs = core
        .docker_logs(conn.clone(), id.clone(), true, "worker".into(), 200, None)
        .unwrap();
    assert_eq!(
        logs.last().unwrap().text,
        "worker: out of memory, giving up"
    );
    let stats = core
        .docker_stats(conn.clone(), id.clone(), true, "shop-web-1".into())
        .unwrap();
    assert_eq!(stats[0].value, "0.52%");
    let inspect = core
        .docker_inspect(conn.clone(), id.clone(), true, "shop-web-1".into())
        .unwrap();
    assert!(inspect.env.iter().any(|e| e.label == "DB_PASSWORD"));
    let r = core
        .docker_resources(conn.clone(), id.clone(), true, list)
        .unwrap();
    assert!(
        r.volumes
            .iter()
            .any(|v| v.name == "shop_db" && v.used_by == ["shop-db-1"])
    );
    let said = core
        .docker_prune(conn.clone(), id.clone(), true, DockerResourceKind::Networks)
        .unwrap();
    assert_eq!(said, "Removed unused networks.");
}

/// Waits until run `id` is over; its detail.
fn run_over(core: &Core, id: &str) -> opnterm_mobile::RunDetail {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let d = core.run_detail(id.into()).expect("the run");
        if !d.run.live {
            return d;
        }
        assert!(Instant::now() < deadline, "the run never ended: {d:?}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[test]
#[ignore = "needs docker"]
fn runs_scripts_on_hosts_keeps_files_and_cancels() {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(dir.path().to_string_lossy().into_owned()).unwrap();
    core.create_vault("correct horse".into()).unwrap();
    let a = host(&core, Some("opnterm"));
    let b = host(&core, Some("opnterm"));
    // Runs sign in without asking: trust the host key first.
    let (listener, events) = Listener::new();
    let session = core.clone().connect(a.clone(), 80, 24, listener).unwrap();
    connect(&session, &events, None);
    session.disconnect();

    let hello = core
        .import_script(
            None,
            "hello.sh".into(),
            b"#!/bin/sh\n# @param who\necho \"hello {who} from $(id -un)\"\n".to_vec(),
        )
        .unwrap();
    let id = core
        .clone()
        .start_run(opnterm_mobile::RunInput {
            script_id: hello.clone(),
            host_ids: vec![a.clone(), b.clone()],
            values: [("who".to_string(), "phone".to_string())].into(),
            sudo: false,
            sudo_password: None,
            parallel: 2,
            destination_id: None,
        })
        .unwrap();
    let d = run_over(&core, &id);
    assert_eq!(d.run.outcome, "Done", "{d:?}");
    assert_eq!(d.hosts.len(), 2);
    for h in &d.hosts {
        assert!(h.log.contains("hello phone from opnterm"), "{}", h.log);
        assert!(h.summary.contains("exit 0"), "{}", h.summary);
    }
    let targets = core.run_targets(hello).unwrap();
    assert_eq!(targets.len(), 2);

    // A device script: its file is kept on the phone.
    let grab = core
        .import_script(
            None,
            "grab.rhai".into(),
            b"let out = send(\"echo rhai-$((40+2))\");\nwrite_file(\"out.txt\", out);\n".to_vec(),
        )
        .unwrap();
    let id = core
        .clone()
        .start_run(opnterm_mobile::RunInput {
            script_id: grab,
            host_ids: vec![a.clone()],
            values: Default::default(),
            sudo: false,
            sudo_password: None,
            parallel: 1,
            destination_id: None,
        })
        .unwrap();
    let d = run_over(&core, &id);
    assert_eq!(d.run.outcome, "Done", "{d:?}");
    assert_eq!(d.hosts[0].files, vec!["out.txt".to_string()]);
    let f = core.run_file(id.clone(), 0, "out.txt".into()).unwrap();
    assert!(String::from_utf8_lossy(&f.bytes).contains("rhai-42"));

    // Cancel.
    let wait = core
        .import_script(
            None,
            "wait.sh".into(),
            b"#!/bin/sh\necho started\nsleep 60\n".to_vec(),
        )
        .unwrap();
    let id = core
        .clone()
        .start_run(opnterm_mobile::RunInput {
            script_id: wait,
            host_ids: vec![a],
            values: Default::default(),
            sudo: false,
            sudo_password: None,
            parallel: 1,
            destination_id: None,
        })
        .unwrap();
    let deadline = Instant::now() + WAIT;
    while !core.run_detail(id.clone()).unwrap().hosts[0]
        .log
        .contains("started")
    {
        assert!(Instant::now() < deadline, "never started");
        std::thread::sleep(Duration::from_millis(100));
    }
    core.cancel_run(id.clone());
    let d = run_over(&core, &id);
    assert_eq!(d.run.outcome, "Cancelled", "{d:?}");

    // Kept: a new Core on the same folder lists the three runs.
    assert_eq!(core.runs().len(), 3);
    drop(core);
    let again = Core::open(dir.path().to_string_lossy().into_owned()).unwrap();
    let runs = again.runs();
    assert_eq!(runs.len(), 3);
    assert_eq!(runs[0].outcome, "Cancelled");
}

/// A file's text in the SSH fixture (`opnterm-sshd-modern`, port 2222).
fn on_sshd(cmd: &str) -> String {
    let out = std::process::Command::new("docker")
        .args(["exec", "opnterm-sshd-modern", "sh", "-c", cmd])
        .output()
        .expect("docker");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn destination(kind: &str, name: &str) -> opnterm_mobile::DestinationInput {
    opnterm_mobile::DestinationInput {
        id: None,
        workspace_id: None,
        name: name.into(),
        kind: kind.into(),
        folder_path: String::new(),
        host_id: None,
        sftp_path: String::new(),
        server: String::new(),
        share: String::new(),
        smb_path: String::new(),
        credential_id: None,
        pattern: String::new(),
        keep: "all".into(),
        keep_n: 0,
        only_changed: false,
    }
}

#[test]
#[ignore = "needs docker"]
fn runs_save_to_backup_destinations() {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(dir.path().to_string_lossy().into_owned()).unwrap();
    core.create_vault("correct horse".into()).unwrap();
    let a = host(&core, Some("opnterm"));
    let (listener, events) = Listener::new();
    let session = core.clone().connect(a.clone(), 80, 24, listener).unwrap();
    connect(&session, &events, None);
    session.disconnect();

    // An SFTP destination (in the vault) and a folder on the phone.
    let folder = format!("mdest-{}", std::process::id());
    let sftp = core
        .save_destination(opnterm_mobile::DestinationInput {
            host_id: Some(a.clone()),
            sftp_path: folder.clone(),
            keep: "last".into(),
            keep_n: 1,
            ..destination("sftp", "Lab SFTP")
        })
        .unwrap();
    let local = tempfile::tempdir().unwrap();
    let phone = core
        .save_destination(opnterm_mobile::DestinationInput {
            folder_path: local.path().to_string_lossy().into_owned(),
            only_changed: true,
            ..destination("folder", "Phone")
        })
        .unwrap();
    let list = core.destinations().unwrap();
    assert_eq!(list.len(), 2, "{list:?}");
    assert!(list.iter().any(|d| d.id == sftp
        && !d.on_phone
        && d.summary == format!("SFTP \u{b7} test sshd:{folder}")));
    assert!(list.iter().any(|d| d.id == phone && d.on_phone));
    core.test_destination(core.destination(sftp.clone()).unwrap())
        .unwrap();
    let bad = opnterm_mobile::DestinationInput {
        folder_path: "/no/such/folder".into(),
        ..destination("folder", "Nowhere")
    };
    assert!(core.test_destination(bad).is_err());

    // A host script's output to SFTP, twice: the last one is kept.
    let hello = core
        .import_script(
            None,
            "hello.sh".into(),
            b"#!/bin/sh\necho \"hello from $(id -un)\"\n".to_vec(),
        )
        .unwrap();
    for _ in 0..2 {
        let id = core
            .clone()
            .start_run(opnterm_mobile::RunInput {
                script_id: hello.clone(),
                host_ids: vec![a.clone()],
                values: Default::default(),
                sudo: false,
                sudo_password: None,
                parallel: 1,
                destination_id: Some(sftp.clone()),
            })
            .unwrap();
        let d = run_over(&core, &id);
        assert_eq!(d.run.outcome, "Done", "{d:?}");
        assert!(
            d.hosts[0].log.contains("output.txt: saved"),
            "{}",
            d.hosts[0].log
        );
        std::thread::sleep(Duration::from_millis(1100));
    }
    let files = on_sshd(&format!("find /home/opnterm/{folder} -type f"));
    assert_eq!(files.lines().count(), 1, "{files}");
    assert!(
        files.starts_with(&format!("/home/opnterm/{folder}/hello/test sshd/")),
        "{files}"
    );
    assert!(
        on_sshd(&format!(
            "find /home/opnterm/{folder} -type f -exec cat {{}} +"
        ))
        .contains("hello from opnterm")
    );
    on_sshd(&format!("rm -rf /home/opnterm/{folder}"));

    // A device script's file to the phone's folder, twice: unchanged.
    let grab = core
        .import_script(
            None,
            "grab.rhai".into(),
            b"let out = send(\"echo rhai-$((40+2))\");\nwrite_file(\"out.txt\", out);\n".to_vec(),
        )
        .unwrap();
    for round in 0..2 {
        let id = core
            .clone()
            .start_run(opnterm_mobile::RunInput {
                script_id: grab.clone(),
                host_ids: vec![a.clone()],
                values: Default::default(),
                sudo: false,
                sudo_password: None,
                parallel: 1,
                destination_id: Some(phone.clone()),
            })
            .unwrap();
        let d = run_over(&core, &id);
        assert_eq!(d.run.outcome, "Done", "{d:?}");
        let want = if round == 0 {
            "out.txt: saved"
        } else {
            "not saved again"
        };
        assert!(d.hosts[0].log.contains(want), "{}", d.hosts[0].log);
        std::thread::sleep(Duration::from_millis(1100));
    }
    let saved: Vec<_> = walk(local.path());
    assert_eq!(saved.len(), 1, "{saved:?}");
    assert!(
        std::fs::read_to_string(&saved[0])
            .unwrap()
            .contains("rhai-42")
    );

    // A folder destination moved to SFTP leaves the phone's list.
    let mut moved = core.destination(phone.clone()).unwrap();
    moved.kind = "sftp".into();
    moved.host_id = Some(a.clone());
    core.save_destination(moved).unwrap();
    let list = core.destinations().unwrap();
    assert!(list.iter().all(|d| !d.on_phone), "{list:?}");
    core.delete_destination(phone).unwrap();
    core.delete_destination(sftp).unwrap();
    assert!(core.destinations().unwrap().is_empty());
}

fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else {
            out.push(p);
        }
    }
    out
}

/// Host Metrics (#109): one read over a command connection finds the
/// host's CPU, memory, uptime and OS; a local host has no stored history.
#[test]
#[ignore = "needs docker"]
fn host_metrics_reads_the_host() {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(dir.path().to_string_lossy().into_owned()).unwrap();
    core.create_vault("correct horse".into()).unwrap();
    let id = host(&core, Some("opnterm"));
    let (listener, events) = Listener::new();
    let conn = core.clone().open_tmux(id.clone(), listener).unwrap();
    connect(&conn, &events, None);

    let m = core.host_metrics(conn.clone(), id.clone()).unwrap();
    assert!(m.found_anything, "{m:?}");
    assert!(m.memory.is_some(), "{m:?}");
    assert!(m.uptime.is_some(), "{m:?}");
    assert!(m.os.is_some(), "{m:?}");
    assert!(!m.disks.is_empty(), "{m:?}");
    assert!(m.point.mem.is_some(), "{m:?}");
    assert!(core.host_metrics_history(id).unwrap().is_empty());
    conn.disconnect();
}

/// Tunnels (#109): once the host key is trusted, a host's saved forward
/// runs with no terminal, carries a connection, and stops.
#[test]
#[ignore = "needs docker"]
fn a_tunnel_runs_the_hosts_forwards_and_stops() {
    use std::io::Read;
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(dir.path().to_string_lossy().into_owned()).unwrap();
    core.create_vault("correct horse".into()).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let id = core
        .save_host(HostInput {
            id: None,
            name: "tunnel sshd".into(),
            address: "127.0.0.1".into(),
            port: Some(2222),
            protocol: "ssh".into(),
            username: "opnterm".into(),
            password: Some("opnterm".into()),
            network: NetworkChoice::Inherit,
            workspace_id: None,
            tmux: None,
            private_key: None,
            key_passphrase: None,
            jump_host_id: None,
            about: None,
            credential_id: None,
            winrm_http: None,
            sections: Some(opnterm_mobile::HostSectionsInput {
                keepalive: String::new(),
                scrollback: String::new(),
                font_size: String::new(),
                log_session: None,
                device_profile: String::new(),
                sudo_autofill: None,
                metrics: None,
                // To the container's own sshd.
                forwards: vec![opnterm_mobile::ForwardInfo {
                    kind: "local".into(),
                    listen_port: port,
                    host: "127.0.0.1".into(),
                    port: 2222,
                    allow_others: false,
                    enabled: true,
                    text: String::new(),
                }],
                start_tunnels: false,
                tmux: None,
                use_agent: None,
                agent_forwarding: None,
                command_history: None,
                su_autofill: None,
                container_alerts: None,
                job_alerts: None,
                keepalive_max_misses: String::new(),
                on_drop: String::new(),
                on_exit: String::new(),
                status_checks: String::new(),
                startup_snippet: None,
                main_mount: None,
                proxy_command: None,
                ignore_mounts: None,
                watch_paths: Vec::new(),
                env: Vec::new(),
                quick_actions: Vec::new(),
                legacy_algorithms: None,
            }),
        })
        .unwrap();
    assert!(core.tunnel_approvals(id.clone()).unwrap().is_empty());

    // Not started yet: the saved forward, stopped.
    let t = core.host_tunnel(id.clone()).unwrap();
    assert!(!t.running);
    assert_eq!(t.forwards.len(), 1);

    // Trust the host key once, as connecting does.
    let (listener, events) = Listener::new();
    let term = core.clone().connect(id.clone(), 80, 24, listener).unwrap();
    connect(&term, &events, None);
    term.disconnect();

    core.clone().start_tunnel(id.clone(), false).unwrap();
    let deadline = Instant::now() + WAIT;
    loop {
        let t = core.host_tunnel(id.clone()).unwrap();
        if t.phase == "Connected" && t.forwards[0].detail.starts_with("Listening") {
            break;
        }
        assert!(Instant::now() < deadline, "never connected: {t:?}");
        std::thread::sleep(Duration::from_millis(200));
    }
    assert_eq!(core.tunnels_active(), 1);
    assert_eq!(core.tunnels_running().len(), 1);

    // Through the forward: the sshd's greeting.
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(WAIT)).unwrap();
    let mut buf = [0u8; 7];
    s.read_exact(&mut buf).unwrap();
    assert_eq!(&buf, b"SSH-2.0");

    core.stop_tunnel(id.clone());
    assert!(core.tunnels_running().is_empty());
    assert_eq!(core.tunnels_active(), 0);
    assert!(!core.host_tunnel(id).unwrap().running);
}
