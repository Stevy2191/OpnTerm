// SPDX-License-Identifier: GPL-3.0-or-later
//! The Docker tool's commands and readers (#106), on output recorded from
//! Docker 29, and (ignored) on this computer's own Docker.

use opnterm_core::docker::*;

const PS: &str = r#"{"Command":"\"nginx -g 'daemon off;'\"","ID":"aaa111","Image":"nginx:1.27","Labels":"com.docker.compose.project.config_files=/srv/shop/compose.yml,com.docker.compose.project.working_dir=/srv/shop,com.docker.compose.project=shop,com.docker.compose.service=web,com.docker.compose.depends_on=","Mounts":"shop_static","Names":"shop-web-1","Networks":"shop_default","Ports":"0.0.0.0:8080->80/tcp","State":"running","Status":"Up 3 hours (healthy)"}
{"ID":"bbb222","Image":"postgres:16","Labels":"com.docker.compose.project=shop,com.docker.compose.service=db","Mounts":"shop_db","Names":"shop-db-1","Networks":"shop_default","Ports":"5432/tcp","State":"exited","Status":"Exited (1) 5 minutes ago"}
{"ID":"ccc333","Image":"alpine","Labels":"","Mounts":"","Names":"scratch","Networks":"bridge","Ports":"","State":"paused","Status":"Up 2 days (Paused)"}
WARNING: something Docker printed
@@opnterm-docker@@
{"BlockIO":"1.72MB / 262kB","CPUPerc":"0.52%","Container":"aaa111","ID":"aaa111","MemPerc":"0.10%","MemUsage":"12.3MiB / 1.9GiB","Name":"shop-web-1","NetIO":"123kB / 184kB","PIDs":"3"}
"#;

const RESOURCES: &str = r#"{"Containers":"1","CreatedSince":"3 weeks ago","ID":"5e1698098732","Repository":"nginx","Size":"192MB","Tag":"1.27"}
{"CreatedSince":"2 months ago","ID":"91ef0af61f39","Repository":"alpine","Size":"7.8MB","Tag":"latest"}
{"CreatedSince":"1 year ago","ID":"0123456789abcdef","Repository":"<none>","Size":"5MB","Tag":"<none>"}
@@opnterm-docker@@
{"Driver":"local","Links":"N/A","Name":"shop_db","Size":"N/A"}
{"Driver":"local","Links":"N/A","Name":"old_cache","Size":"N/A"}
@@opnterm-docker@@
{"Images":[],"Containers":[],"Volumes":[{"Name":"shop_db","Size":"48.2MB","Links":"1"},{"Name":"old_cache","Size":"0B","Links":"0"}],"BuildCache":[]}
@@opnterm-docker@@
{"Driver":"bridge","ID":"9d754a310653","Name":"bridge"}
{"Driver":"bridge","ID":"1a2b3c4d5e6f","Name":"shop_default"}
{"Driver":"host","ID":"77aa","Name":"host"}
"#;

const INSPECT: &str = r#"[
    {
        "Id": "aaa111",
        "Created": "2026-12-01T10:00:00.000000000Z",
        "State": {"Status": "running", "StartedAt": "2026-12-08T07:00:00.000000000Z"},
        "RestartCount": 2,
        "HostConfig": {"RestartPolicy": {"Name": "on-failure", "MaximumRetryCount": 5}},
        "Mounts": [
            {"Type": "volume", "Name": "shop_static", "Source": "/var/lib/docker/volumes/shop_static/_data", "Destination": "/usr/share/nginx/html", "RW": false},
            {"Type": "bind", "Source": "/srv/shop/nginx.conf", "Destination": "/etc/nginx/nginx.conf", "RW": true}
        ],
        "Config": {
            "Image": "nginx:1.27",
            "Env": ["PATH=/usr/sbin:/usr/bin", "API_KEY=s3cret=yes"],
            "Entrypoint": ["/docker-entrypoint.sh"],
            "Cmd": ["nginx", "-g", "daemon off;"],
            "Labels": {"com.docker.compose.service": "web", "a.first": "1"}
        },
        "NetworkSettings": {"Networks": {"shop_default": {"IPAddress": "172.18.0.3"}}}
    }
]"#;

#[test]
fn containers_group_by_project_with_their_use() {
    let list = parse_containers(PS);
    let names: Vec<_> = list.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["scratch", "shop-db-1", "shop-web-1"]);
    let web = &list[2];
    assert_eq!(web.state, ContainerState::Healthy);
    assert_eq!(web.uptime(), "3 hours");
    assert_eq!(web.cpu.as_deref(), Some("0.52%"));
    assert_eq!(web.memory.as_deref(), Some("12.3MiB / 1.9GiB"));
    let p = web.project.as_ref().unwrap();
    assert_eq!(p.name, "shop");
    assert_eq!(p.dir.as_deref(), Some("/srv/shop"));
    assert_eq!(p.files, ["/srv/shop/compose.yml"]);
    assert_eq!(web.service.as_deref(), Some("web"));
    assert_eq!(list[1].state, ContainerState::Exited(1));
    assert!(list[1].cpu.is_none());
    assert_eq!(list[0].state, ContainerState::Paused);

    let g = grouped(&list, ContainerFilter::All, "");
    assert_eq!(g.len(), 2);
    assert_eq!(g[0].0.map(|p| p.name.as_str()), Some("shop"));
    assert_eq!(g[0].1.len(), 2);
    assert!(g[1].0.is_none());
    let problems = grouped(&list, ContainerFilter::Problems, "");
    assert_eq!(problems[0].1[0].name, "shop-db-1");
    assert_eq!(grouped(&list, ContainerFilter::Stopped, "").len(), 1);
    assert_eq!(
        grouped(&list, ContainerFilter::All, "postgres")[0].1[0].name,
        "shop-db-1"
    );
    assert_eq!(grouped(&list, ContainerFilter::All, "SHOP")[0].1.len(), 2);
}

#[test]
fn actions_fit_ask_and_build_safe_commands() {
    let list = parse_containers(PS);
    let (paused, db, web) = (&list[0], &list[1], &list[2]);
    assert!(ContainerAction::Start.fits(db) && !ContainerAction::Start.fits(web));
    assert!(ContainerAction::Unpause.fits(paused) && !ContainerAction::Pause.fits(paused));
    assert!(ContainerAction::Pause.fits(web) && !ContainerAction::Unpause.fits(web));
    assert!(ContainerAction::Stop.confirm(web).is_none());
    let (q, body) = ContainerAction::Remove.confirm(web).unwrap();
    assert_eq!(q, "Remove the container shop-web-1?");
    assert!(body.starts_with("It is stopped"));
    assert_eq!(
        ContainerAction::Restart.done_text(web),
        "Restarted shop-web-1."
    );

    let c = action_command(ContainerAction::Remove, "shop-web-1", &Access::user()).unwrap();
    assert!(c.contains("docker rm -f") && c.contains("exit 127"), "{c}");
    assert!(action_command(ContainerAction::Stop, "x;reboot", &Access::user()).is_none());

    let p = web.project.clone().unwrap();
    let up = project_command(ProjectAction::Up, &p, &Access::user()).unwrap();
    assert!(
        up.contains(r"cd '\''/srv/shop'\''")
            && up.contains(r"compose -p '\''shop'\'' -f '\''/srv/shop/compose.yml'\'' up -d"),
        "{up}"
    );
    assert!(ProjectAction::Down.confirm(&p).is_some() && ProjectAction::Pull.confirm(&p).is_none());
    let bad = Project {
        name: "a b".into(),
        ..Project::default()
    };
    assert!(project_command(ProjectAction::Down, &bad, &Access::user()).is_none());
}

#[test]
fn logs_follow_without_repeating_lines() {
    let out =
        "2026-12-08T10:00:00.100000000Z starting\n2026-12-08T10:00:01.200000000Z ready on :80\n";
    let mut kept = parse_logs(out);
    assert_eq!(kept[1].text, "ready on :80");
    assert_eq!(
        kept[1].shown(true),
        "2026-12-08T10:00:01.200000000Z ready on :80"
    );
    assert_eq!(last_time(&kept), Some("2026-12-08T10:00:01.200000000Z"));
    // --since gives the last second again.
    let again =
        "2026-12-08T10:00:01.200000000Z ready on :80\n2026-12-08T10:00:05.000000000Z GET /\n";
    add_logs(&mut kept, parse_logs(again), 100);
    assert_eq!(kept.len(), 3);
    assert_eq!(shown_logs(&kept, "get", false), ["GET /"]);
    add_logs(
        &mut kept,
        parse_logs("2026-12-08T10:00:06.000000000Z a\n"),
        2,
    );
    assert_eq!(kept.len(), 2);
    let c = logs_command("web", 99999, None, &Access::user()).unwrap();
    assert!(
        c.contains("--tail 5000") && c.contains("--timestamps"),
        "{c}"
    );
    let f = logs_command("web", 10, Some("2026-12-08T10:00:01.2Z"), &Access::user()).unwrap();
    assert!(f.contains("--since"), "{f}");
    assert_eq!(logs_file_name("shop/web 1"), "shop-web-1-logs.txt");
}

#[test]
fn stats_inspect_and_shell() {
    let s = parse_stats(PS.split("@@opnterm-docker@@").nth(1).unwrap()).unwrap();
    assert_eq!(
        s.rows()[1],
        ("Memory", "12.3MiB / 1.9GiB (0.10%)".to_string())
    );
    let i = parse_inspect(INSPECT).unwrap();
    assert_eq!(i.image, "nginx:1.27");
    assert_eq!(i.command, "/docker-entrypoint.sh nginx -g daemon off;");
    assert_eq!(i.restart_policy, "on-failure (at most 5)");
    assert_eq!(i.restarts, 2);
    assert_eq!(i.env[1], ("API_KEY".to_string(), "s3cret=yes".to_string()));
    assert_eq!(
        i.mounts,
        [
            "volume shop_static \u{2192} /usr/share/nginx/html (ro)",
            "bind /srv/shop/nginx.conf \u{2192} /etc/nginx/nginx.conf (rw)"
        ]
    );
    assert_eq!(i.networks, ["shop_default 172.18.0.3"]);
    assert_eq!(i.labels[0].0, "a.first");
    let sh = shell_command("shop-web-1", true).unwrap();
    assert!(
        sh.starts_with("sudo docker exec -it 'shop-web-1' sh -c"),
        "{sh}"
    );
    assert!(shell_command("a b", false).is_none());
}

#[test]
fn resources_say_what_uses_them() {
    let r = parse_resources(RESOURCES, &parse_containers(PS));
    let img: Vec<_> = r
        .images
        .iter()
        .map(|i| (i.name.as_str(), i.used_by.clone()))
        .collect();
    assert_eq!(img[0], ("nginx:1.27", vec!["shop-web-1".to_string()]));
    assert_eq!(img[1], ("alpine:latest", vec!["scratch".to_string()]));
    assert_eq!(img[2].0, "<none> (0123456789ab)");
    assert_eq!(r.volumes[0].size, "48.2MB");
    assert_eq!(r.volumes[0].used_by, ["shop-db-1"]);
    assert!(r.volumes[1].used_by.is_empty());
    assert_eq!(r.networks[1].used_by, ["shop-db-1", "shop-web-1"]);
    assert_eq!(r.networks[0].used_by, ["scratch"]);
    assert_eq!(
        prune_done(
            ResourceKind::Volumes,
            "Deleted Volumes:\nold_cache\n\nTotal reclaimed space: 0B\n"
        ),
        "Removed unused volumes: 0B freed."
    );
    assert!(prune_command(ResourceKind::Volumes, &Access::user()).contains("volume prune -a -f"));
}

#[test]
fn errors_say_what_to_do() {
    let denied = "permission denied while trying to connect to the Docker daemon socket at unix:///var/run/docker.sock";
    assert!(denied_text_is_permission(denied));
    assert_eq!(error_text("", Some(NO_DOCKER_STATUS)), NO_DOCKER_TEXT);
    assert_eq!(
        error_text("x\nError: No such container: y\n", Some(1)),
        "Error: No such container: y"
    );
}

fn denied_text_is_permission(out: &str) -> bool {
    denied(out) && error_text(out, Some(1)) == NO_PERMISSION_TEXT
}

/// This computer's Docker, read only: `cargo test -p opnterm-core --test
/// docker -- --ignored --nocapture`.
#[test]
#[ignore = "needs docker"]
fn this_computer() {
    let sh = |c: String| {
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(format!("{c} 2>&1"))
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    // `sh -c <quoted>` as the host runs it.
    let run = |c: String| sh(c);
    let list = parse_containers(&run(list_command(&Access::user())));
    println!("{} containers", list.len());
    assert!(!list.is_empty());
    for (p, cs) in grouped(&list, ContainerFilter::All, "") {
        println!("{:?}: {}", p.map(|p| &p.name), cs.len());
    }
    let c = list.iter().find(|c| c.state.up()).unwrap();
    println!("{} {} {:?} {:?}", c.name, c.uptime(), c.cpu, c.memory);
    let i = parse_inspect(&run(inspect_command(&c.id, &Access::user()).unwrap())).unwrap();
    println!("{} {:?}", i.image, i.networks);
    let s = parse_stats(&run(stats_command(&c.id, &Access::user()).unwrap())).unwrap();
    println!("{:?}", s.rows());
    let logs = parse_logs(&run(logs_command(&c.id, 5, None, &Access::user()).unwrap()));
    println!("{} log lines, last {:?}", logs.len(), last_time(&logs));
    let r = parse_resources(&run(resources_command(&Access::user())), &list);
    println!(
        "{} images, {} volumes, {} networks; first image {:?}",
        r.images.len(),
        r.volumes.len(),
        r.networks.len(),
        r.images.first()
    );
    assert!(!r.images.is_empty() && !r.networks.is_empty());
}

/// On the docker-box fixture's pretend docker (`tests/fixtures`, port
/// 2251), as the fixture user: refused, then through sudo. Run with the
/// fixtures up: `cargo test -p opnterm-core --test docker -- --ignored`.
#[test]
#[ignore = "needs docker"]
fn fixture() {
    let run = |c: String| {
        let out = std::process::Command::new("docker")
            .args(["exec", "-u", "opnterm", "opnterm-sshd-docker", "sh", "-c"])
            .arg(c)
            .output()
            .unwrap();
        let mut s = String::from_utf8_lossy(&out.stdout).into_owned();
        s.push_str(&String::from_utf8_lossy(&out.stderr));
        (s, out.status.code().map(|c| c as u32))
    };
    let (out, status) = run(list_command(&Access::user()));
    assert!(denied(&out), "{out}");
    assert!(parse_containers(&out).is_empty());
    assert_eq!(error_text(&out, status), NO_PERMISSION_TEXT);
    // A wrong password is refused too.
    let (out, _) = run(list_command(&Access::sudo("wrong")));
    assert!(denied(&out), "{out}");

    let sudo = Access::sudo("opnterm");
    let list = parse_containers(&run(list_command(&sudo)).0);
    let names: Vec<&str> = list.iter().map(|c| c.name.as_str()).collect();
    assert!(
        names.contains(&"shop-web-1") && names.contains(&"worker"),
        "{names:?}"
    );
    let groups = grouped(&list, ContainerFilter::All, "");
    assert_eq!(groups[0].0.map(|p| p.name.as_str()), Some("shop"));
    let worker = list.iter().find(|c| c.name == "worker").unwrap();
    assert_eq!(worker.state, ContainerState::Exited(1));
    let web = list.iter().find(|c| c.name == "shop-web-1").unwrap();
    assert!(web.cpu.is_some());

    // Stop and start again (the fixture keeps its state between runs).
    let (out, status) = run(action_command(ContainerAction::Stop, "shop-db-1", &sudo).unwrap());
    assert_eq!(status, Some(0), "{out}");
    let db = |l: &[Container]| {
        l.iter()
            .find(|c| c.name == "shop-db-1")
            .unwrap()
            .state
            .clone()
    };
    assert_eq!(
        db(&parse_containers(&run(list_command(&sudo)).0)),
        ContainerState::Exited(0)
    );
    run(action_command(ContainerAction::Start, "shop-db-1", &sudo).unwrap());
    assert_eq!(
        db(&parse_containers(&run(list_command(&sudo)).0)),
        ContainerState::Running
    );
    let shop = groups[0].0.unwrap().clone();
    let (out, status) = run(project_command(ProjectAction::Up, &shop, &sudo).unwrap());
    assert_eq!(status, Some(0), "{out}");

    let logs = parse_logs(&run(logs_command("worker", 200, None, &sudo).unwrap()).0);
    assert_eq!(
        logs.last().unwrap().text,
        "worker: out of memory, giving up"
    );
    let since = last_time(&logs[..2]).unwrap().to_string();
    let later = parse_logs(&run(logs_command("worker", 200, Some(&since), &sudo).unwrap()).0);
    let mut kept = logs[..2].to_vec();
    add_logs(&mut kept, later, 100);
    assert_eq!(kept, logs);

    let s = parse_stats(&run(stats_command("shop-web-1", &sudo).unwrap()).0).unwrap();
    assert_eq!(s.cpu, "0.52%");
    let i = parse_inspect(&run(inspect_command("shop-web-1", &sudo).unwrap()).0).unwrap();
    assert_eq!(i.restart_policy, "unless-stopped");
    assert!(i.env.iter().any(|(k, _)| k == "DB_PASSWORD"));

    let r = parse_resources(&run(resources_command(&sudo)).0, &list);
    let vol = r.volumes.iter().find(|v| v.name == "shop_db").unwrap();
    assert_eq!(
        (vol.size.as_str(), vol.used_by.as_slice()),
        ("48.2MB", &["shop-db-1".to_string()][..])
    );
    assert!(
        r.networks
            .iter()
            .any(|n| n.name == "shop_default" && n.used_by.len() == 2)
    );
}
