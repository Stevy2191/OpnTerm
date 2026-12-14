// SPDX-License-Identifier: GPL-3.0-or-later
//! The Metrics page's detail command and parser.
use opnterm_metrics::{
    ContainerState, DETAIL_COMMAND, DockerState, HostDetail, Logins, PROBE_COMMAND, parse_detail,
    parse_probe,
};

fn text(name: &str) -> String {
    let path = format!(
        "{}/tests/fixtures/detail/{name}.txt",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn fixture(name: &str) -> HostDetail {
    let d = parse_detail(&text(name));
    assert_sane(&d);
    d
}

fn close(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() < 0.01,
        "{actual} is not {expected}"
    );
}

fn mounts(d: &HostDetail) -> Vec<&str> {
    d.filesystems.iter().map(|f| f.mount.as_str()).collect()
}

fn names<T>(list: &[T], name: impl Fn(&T) -> &str) -> Vec<&str> {
    list.iter().map(name).collect()
}

/// Every float is finite and in range, and the detail survives JSON.
fn assert_sane(d: &HostDetail) {
    let pct = |v: f32| assert!(v.is_finite() && (0.0..=100.0).contains(&v), "{v}");
    if let Some(c) = &d.cpu {
        c.per_core.iter().copied().for_each(pct);
        if let Some(t) = c.total {
            [t.busy, t.user, t.system, t.iowait, t.irq, t.steal]
                .into_iter()
                .for_each(pct);
        }
    }
    for b in &d.block_devices {
        b.busy_percent.into_iter().for_each(pct);
        if let Some(l) = b.latency_ms {
            assert!(l.is_finite() && l >= 0.0, "{l}");
        }
    }
    if let Some(load) = d.system.load {
        assert!(load.iter().all(|l| l.is_finite()));
    }
    let p = d.history_point(1);
    if let Some(c) = p.cpu {
        pct(c);
    }
    let json = serde_json::to_string(d).unwrap();
    let back: HostDetail = serde_json::from_str(&json).unwrap();
    assert_eq!(&back, d);
}

#[test]
fn command_is_read_only_posix_sh_with_one_sleep() {
    assert_eq!(DETAIL_COMMAND.matches("sleep").count(), 1);
    assert!(!DETAIL_COMMAND.contains("sudo"));
    assert!(!DETAIL_COMMAND.contains("[[ "), "no bashisms");
    // Nothing is written anywhere but /dev/null.
    for redirect in DETAIL_COMMAND.match_indices('>') {
        let rest = &DETAIL_COMMAND[redirect.0 + 1..];
        assert!(
            rest.starts_with("/dev/null") || rest.starts_with("&1"),
            "{}",
            &rest[..rest.len().min(20)]
        );
    }
    assert!(DETAIL_COMMAND.ends_with("echo '@@end'\n"));
}

#[test]
fn ubuntu() {
    let d = fixture("ubuntu");
    let cpu = d.cpu.as_ref().unwrap();
    assert_eq!(
        cpu.model.as_deref(),
        Some("AMD EPYC 7763 64-Core Processor")
    );
    // The second reading's counters, for a share between two runs.
    let c = cpu.counters.unwrap();
    assert!(c.total > c.idle && c.idle > 0);
    assert_eq!(cpu.cores, Some(2));
    let t = cpu.total.unwrap();
    close(t.busy, 53.33);
    close(t.user, 33.33);
    close(t.system, 16.67);
    close(t.iowait, 6.67);
    close(t.irq, 3.33);
    close(t.steal, 0.0);
    assert_eq!(cpu.per_core.len(), 2);
    close(cpu.per_core[0], 63.89);
    close(cpu.per_core[1], 37.5);

    let mem = d.mem.as_ref().unwrap();
    assert_eq!(mem.total_kib, 4_015_000);
    assert_eq!(mem.used_kib, 2_000_000);
    assert_eq!(mem.available_kib, Some(2_015_000));
    assert_eq!(mem.cached_kib, Some(1_500_000));
    assert_eq!(mem.buffers_kib, Some(102_000));
    assert_eq!(mem.swap_used_kib, 262_144);
    assert_eq!(mem.committed_kib, Some(3_500_000));
    assert_eq!(mem.slab_kib, Some(210_000));

    assert_eq!(mounts(&d), ["/", "/boot/efi"]);
    assert_eq!(d.filesystems[0].fs_type.as_deref(), Some("ext4"));
    assert_eq!(d.filesystems[0].source, "/dev/nvme0n1p2");
    assert_eq!(d.filesystems[0].avail_kib, 46_054_852);
    assert_eq!(d.filesystems[1].fs_type.as_deref(), Some("vfat"));

    assert_eq!(names(&d.block_devices, |b| &b.name), ["nvme0n1"]);
    let nvme = &d.block_devices[0];
    assert_eq!(nvme.model.as_deref(), Some("Samsung SSD 980 PRO 1TB"));
    assert_eq!(nvme.rotational, Some(false));
    assert_eq!(nvme.removable, Some(false));
    assert_eq!(nvme.size_bytes, Some(107_374_182_400));
    assert_eq!(nvme.read_bps, Some(1_048_576));
    assert_eq!(nvme.write_bps, Some(2_097_152));
    close(nvme.busy_percent.unwrap(), 25.0);
    close(nvme.latency_ms.unwrap(), 0.6667);

    assert_eq!(
        names(&d.interfaces, |i| &i.name),
        ["lo", "eth0", "docker0", "vethab12cd"]
    );
    let eth0 = &d.interfaces[1];
    assert!(eth0.physical && !eth0.has_master);
    assert!(!d.interfaces[2].physical, "docker0");
    assert!(d.interfaces[3].has_master, "the veth is in a bridge");
    assert_eq!(eth0.state.as_deref(), Some("up"));
    assert_eq!(eth0.mac.as_deref(), Some("52:54:00:12:34:56"));
    assert_eq!(
        eth0.addresses,
        ["10.0.0.5/24", "fe80::5054:ff:fe12:3456/64"]
    );
    assert_eq!((eth0.rx_bps, eth0.tx_bps), (Some(125_000), Some(25_000)));

    let s = &d.system;
    assert_eq!(s.hostname.as_deref(), Some("web-01"));
    assert_eq!(s.os_pretty.as_deref(), Some("Ubuntu 24.04.1 LTS"));
    assert_eq!(s.kernel.as_deref(), Some("Linux 6.8.0-49-generic"));
    assert_eq!(s.arch.as_deref(), Some("x86_64"));
    assert_eq!(s.uptime_secs, Some(350_736));
    assert_eq!(s.load, Some([0.52, 0.58, 0.59]));
    assert_eq!(s.virtualization.as_deref(), Some("kvm"));
    match &d.docker {
        DockerState::Containers(c) => {
            assert_eq!(c.len(), 3);
            assert_eq!(c[0].state, ContainerState::Healthy);
            assert_eq!(c[2].state, ContainerState::Exited(1));
        }
        other => panic!("{other:?}"),
    }

    let Logins::Records(logins) = &d.logins else {
        panic!("{:?}", d.logins)
    };
    assert_eq!(logins.len(), 3, "reboot lines are not logins");
    assert_eq!(logins[0].user, "alice");
    assert_eq!(logins[0].tty.as_deref(), Some("pts/0"));
    assert_eq!(logins[0].from.as_deref(), Some("203.0.113.7"));
    assert_eq!(logins[0].at_secs, Some(1_796_202_764));
    assert!(logins[0].still_logged_in);
    assert_eq!(logins[1].user, "bob");
    assert_eq!(logins[1].at_secs, Some(1_796_158_865), "offset applied");
    assert!(!logins[1].still_logged_in);
    assert_eq!(logins[2].user, "root");
    assert_eq!(logins[2].from, None, "a local login");
    assert_eq!(logins[2].at_secs, Some(1_795_835_110));

    // History: real interfaces only, whole-host disk total.
    let p = d.history_point(42);
    assert_eq!(p.at_ms, 42);
    close(p.cpu.unwrap(), 53.33);
    assert_eq!(p.mem_used_kib, Some(2_000_000));
    assert_eq!(p.disk_total_kib, Some(102_626_232 + 523_248));
    assert_eq!(p.disk_used_kib, Some(51_313_116 + 6_220));
    assert_eq!((p.net_in_bps, p.net_out_bps), (Some(125_000), Some(25_000)));
    assert_eq!(
        (p.disk_read_bps, p.disk_write_bps),
        (Some(1_048_576), Some(2_097_152))
    );
}

#[test]
fn debian_without_wtmp_or_docker() {
    let d = fixture("debian");
    let t = d.cpu.as_ref().unwrap().total.unwrap();
    close(t.busy, 18.0);
    close(t.steal, 2.0);
    assert_eq!(d.cpu.as_ref().unwrap().cores, Some(1));
    assert_eq!(
        mounts(&d),
        ["/"],
        "devtmpfs and the bind mount are left out"
    );
    assert_eq!(names(&d.block_devices, |b| &b.name), ["sda", "sdb"]);
    let sda = &d.block_devices[0];
    assert_eq!(sda.model.as_deref(), Some("QEMU HARDDISK"));
    assert_eq!(sda.rotational, Some(true));
    assert_eq!((sda.read_bps, sda.write_bps), (Some(0), Some(0)));
    assert_eq!(sda.busy_percent, Some(0.0));
    assert_eq!(sda.latency_ms, None, "no I/O completed");
    assert_eq!(d.block_devices[1].removable, Some(true));
    assert_eq!(d.block_devices[1].model, None);
    assert_eq!(d.interfaces[1].rx_bps, Some(2048));
    assert_eq!(d.logins, Logins::Unreadable);
    assert_eq!(d.docker, DockerState::Absent);
    assert_eq!(
        d.system.os_pretty.as_deref(),
        Some("Debian GNU/Linux 12 (bookworm)")
    );
}

#[test]
fn fedora_btrfs_and_lvm() {
    let d = fixture("fedora");
    let cpu = d.cpu.as_ref().unwrap();
    close(cpu.total.unwrap().busy, 15.84);
    assert_eq!(cpu.per_core.len(), 4);
    assert_eq!(mounts(&d), ["/", "/boot", "/boot/efi"]);
    assert_eq!(d.filesystems[0].fs_type.as_deref(), Some("btrfs"));
    assert_eq!(names(&d.block_devices, |b| &b.name), ["nvme0n1"]);
    // 800 sectors over the 1.02 s between the two readings.
    assert_eq!(d.block_devices[0].read_bps, Some(401_568));
    assert_eq!(d.system.virtualization, None, "`none` is no virtualization");
    let Logins::Records(l) = &d.logins else {
        panic!()
    };
    assert_eq!(l.len(), 2);
    assert!(l[0].still_logged_in);
    let mem = d.mem.as_ref().unwrap();
    assert_eq!(mem.swap_used_kib, 0);
    assert_eq!(mem.shmem_kib, Some(500_000));
}

#[test]
fn alpine_busybox() {
    let d = fixture("alpine_busybox");
    let cpu = d.cpu.as_ref().unwrap();
    assert_eq!(cpu.model, None);
    assert_eq!(cpu.cores, Some(1));
    // `df -T` refused: the plain retry, without types.
    assert_eq!(mounts(&d), ["/", "/boot"]);
    assert!(d.filesystems.iter().all(|f| f.fs_type.is_none()));
    let vda = &d.block_devices[0];
    assert_eq!(vda.name, "vda");
    assert_eq!(vda.write_bps, Some(40_960));
    close(vda.busy_percent.unwrap(), 0.5);
    close(vda.latency_ms.unwrap(), 0.5);
    let eth0 = d.interfaces.iter().find(|i| i.name == "eth0").unwrap();
    assert_eq!((eth0.rx_bps, eth0.tx_bps), (Some(1000), Some(500)));
    assert_eq!(
        eth0.addresses,
        ["10.1.2.3/24"],
        "link lines are not addresses"
    );
    assert_eq!(d.system.arch.as_deref(), Some("aarch64"));
    assert_eq!(d.system.virtualization, None);
    let Logins::Records(l) = &d.logins else {
        panic!("{:?}", d.logins)
    };
    assert_eq!(l.len(), 2, "the header is not a login");
    assert_eq!(l[0].from.as_deref(), Some("192.0.2.10"));
    assert_eq!(l[0].when, "Wed Dec 2 10:01");
    assert_eq!(l[0].at_secs, None);
    assert!(l[0].still_logged_in);
    assert_eq!(l[1].tty.as_deref(), Some("ttyS0"));
    assert_eq!(l[1].from, None);
}

#[test]
fn container_without_sys_block() {
    let d = fixture("container");
    // Whole disks from /proc/diskstats; partitions left out.
    assert_eq!(names(&d.block_devices, |b| &b.name), ["sda", "nvme1n1"]);
    assert_eq!(d.block_devices[0].model, None);
    assert_eq!(d.block_devices[0].size_bytes, None);
    assert_eq!(names(&d.interfaces, |i| &i.name), ["lo", "eth0"]);
    assert_eq!(d.interfaces[1].rx_bps, Some(2000));
    assert_eq!(d.interfaces[1].state, None);
    // No device-backed interface: all but loopback count.
    assert_eq!(d.history_point(1).net_in_bps, Some(2000));
    assert_eq!(d.logins, Logins::NoCommand);
    assert_eq!(d.system.virtualization.as_deref(), Some("docker"));
    close(d.cpu.as_ref().unwrap().total.unwrap().busy, 35.0);
    assert!(d.found_anything());
}

#[test]
fn missing_sections_and_truncation() {
    let d = parse_detail("");
    assert_eq!(d, HostDetail::default());
    assert!(!d.found_anything());
    assert_eq!(d.logins, Logins::Missing);
    // A switch CLI.
    assert!(!parse_detail("% Invalid input detected at '^' marker.\n").found_anything());
    // Cut off after the first readings: no rates, no split, but the core
    // count from the first reading's lines.
    let full = text("ubuntu");
    let cut = &full[..full.find("@@t2").unwrap()];
    let d = parse_detail(cut);
    assert_sane(&d);
    let cpu = d.cpu.as_ref().unwrap();
    assert_eq!(cpu.total, None);
    assert!(cpu.per_core.is_empty());
    assert_eq!(cpu.cores, Some(2));
    assert!(d.interfaces.iter().all(|i| i.rx_bps.is_none()));
    assert_eq!(d.logins, Logins::Missing);
    // Every cut of every fixture parses without panicking.
    for name in ["ubuntu", "debian", "fedora", "alpine_busybox", "container"] {
        let full = text(name);
        for (i, _) in full.char_indices() {
            assert_sane(&parse_detail(&full[..i]));
        }
    }
}

#[test]
fn garbage_never_panics_or_produces_nan() {
    let max = u64::MAX;
    let cases = [
        // Counters that overflow, go backwards, or are not numbers.
        format!(
            "@@cpu1\ncpu {max} {max} {max} {max} {max} {max} {max} {max}\ncpu0 1 2 3 4\n\
             @@cpu2\ncpu 0 0 0 0 0 0 0 0\ncpu0 {max} {max} {max} {max}\n@@nproc\n0\n"
        ),
        "@@cpu1\ncpu NaN inf -1 4\ncpu99999999999 1 1 1 1\n@@cpu2\ncpu 1 1 1 1\n".into(),
        "@@cpu1\ncpu 1 1 1 1\n@@cpu2\ncpu 1 1 1 1\n".into(),
        format!(
            "@@t1\nnan 1\n@@t2\ninf 2\n@@disk1\n 8 0 sda 0 0 0 0 0 0 0 0 0 0 0\n\
             @@disk2\n 8 0 sda {max} 0 {max} {max} {max} 0 {max} {max} 0 {max} 0\n\
             @@net1\n eth0: 0 0 0 0 0 0 0 0 0\n@@net2\n eth0: {max} 0 0 0 0 0 0 0 {max}\n"
        ),
        format!(
            "@@t1\n0 0\n@@t2\n0.0000001 0\n@@disk1\n 8 0 sdz 5 0 5 5 5 0 5 5 0 5 0\n\
             @@disk2\n 8 0 sdz 1 0 1 1 1 0 1 1 0 1 0\n@@block\nsdz|{max}|7|x|\n|||\n|\n"
        ),
        "@@meminfo\nMemTotal: -5 kB\n@@meminfo\nMemTotal: 18446744073709551615 kB\nMemAvailable: 1 kB\n"
            .into(),
        "@@df\nFilesystem Type 1024-blocks Used Available Capacity Mounted on\nx 1 1 1 1% \n  \n\
         only-one-token 5 5 5 5% /m\n"
            .into(),
        "@@load\nNaN NaN NaN\n@@t1\n-1 0\n@@t2\n1e400 0\n".into(),
        "@@logins\nx 2026-13-45T99:99:99+99:99\ny pts 2026-12-02T10:00:00+0x:00\n\
         z pts 9999-12-31T23:59:59-23:59\nw a 0000-01-01T00:00:00Z\n\u{1F600}\u{1F600} t \u{e9}\n"
            .into(),
        "@@addr\n1:\n2: eth0 inet\n3: @ inet6 x\n@@ifaces\n|||\n\u{0}|\u{7}|\n".into(),
        "@@@@\n@@\n@@end\n@@cpu1\n@@cpu1\n@@cpu2\n".into(),
        format!("@@osrel\nPRETTY_NAME=\"{}\"\n", "\u{e9}".repeat(500)),
    ];
    for case in &cases {
        let d = parse_detail(case);
        assert_sane(&d);
    }
    // Text fields are bounded and never split a character.
    let d = parse_detail(&cases[cases.len() - 1]);
    let os = d.system.os_pretty.unwrap();
    assert!(os.len() <= 200 && os.chars().all(|c| c == '\u{e9}'));
    // Overflowing and backwards counters give no figure rather than nonsense.
    let d = parse_detail(&cases[0]);
    let cpu = d.cpu.unwrap();
    assert_eq!(cpu.total, None);
    assert!(cpu.per_core.is_empty());
    assert_eq!(cpu.cores, Some(1), "nproc 0 falls back to the core lines");

    // Pseudo-random lines, and random bytes made text.
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let pieces = [
        "@@cpu1",
        "@@cpu2",
        "@@disk1",
        "@@disk2",
        "@@net1",
        "@@net2",
        "@@t1",
        "@@t2",
        "@@df",
        "@@block",
        "@@logins",
        "@@meminfo",
        "@@addr",
        "@@ifaces",
        "cpu",
        "cpu0",
        "sda",
        ":",
        "|",
        "%",
        "-",
        "18446744073709551615",
        "0",
        "1",
        "NaN",
        "inf",
        "eth0:",
        "T",
        "+",
        "\t",
        " ",
        "2026-12-02T10:00:00Z",
        "Wed",
        "still logged in",
        "MemTotal:",
        "kB",
        "\u{e9}",
    ];
    for _ in 0..3000 {
        let mut s = String::new();
        for _ in 0..(next() % 60) {
            s.push_str(pieces[(next() % pieces.len() as u64) as usize]);
            s.push(if next() % 4 == 0 { '\n' } else { ' ' });
        }
        assert_sane(&parse_detail(&s));
        let bytes: Vec<u8> = (0..(next() % 300)).map(|_| next() as u8).collect();
        assert_sane(&parse_detail(&String::from_utf8_lossy(&bytes)));
    }
}

#[test]
fn probe_history_point_is_the_dashboard_total() {
    let p = parse_probe(
        "@@cpu\ncpu 1 0 1 8\ncpu 2 0 2 16\n@@mem\nMemTotal: 1000 kB\nMemAvailable: 400 kB\n\
         @@df\nFilesystem 1024-blocks Used Available Capacity Mounted on\n\
         /dev/sda1 1000 250 750 25% /\n/dev/sdb1 3000 750 2250 25% /data\n@@end\n",
    );
    let h = p.history_point(7);
    assert_eq!(h.at_ms, 7);
    close(h.cpu.unwrap(), 20.0);
    assert_eq!((h.mem_used_kib, h.mem_total_kib), (Some(600), Some(1000)));
    assert_eq!(
        (h.disk_used_kib, h.disk_total_kib),
        (Some(1000), Some(4000))
    );
    assert_eq!(
        (h.net_in_bps, h.disk_read_bps),
        (None, None),
        "not in the probe"
    );
    // No disks: no total (not zero).
    let h = parse_probe("@@uptime\n5 5\n").history_point(1);
    assert_eq!((h.disk_used_kib, h.disk_total_kib), (None, None));
    // The probe and the detail share their sections' format.
    assert!(PROBE_COMMAND.contains("df -P -k") && DETAIL_COMMAND.contains("df -P -k"));
}

/// Two `/proc/net/dev` readings, one second apart, with these
/// (name, received, sent) byte counts in the second.
fn net(ifaces: &[(&str, u64, u64)], kinds: &[&str]) -> String {
    let mut s = String::from("@@t1\n10.0 0\n@@net1\n");
    for (n, _, _) in ifaces {
        s += &format!("{n}: 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0\n");
    }
    s += "@@t2\n11.0 0\n@@net2\n";
    for (n, rx, tx) in ifaces {
        s += &format!("{n}: {rx} 0 0 0 0 0 0 0 {tx} 0 0 0 0 0 0 0\n");
    }
    s += "@@ifkind\n";
    for k in kinds {
        s += &format!("/sys/class/net/{k}\n");
    }
    s
}

#[test]
fn network_total_counts_each_byte_once() {
    let total = |text: &str| {
        let p = parse_detail(text).history_point(1);
        (p.net_in_bps, p.net_out_bps)
    };
    // A bond: its two ports are devices, the bond is not; each port counts.
    let bond = net(
        &[
            ("lo", 9, 9),
            ("eth0", 100, 10),
            ("eth1", 200, 20),
            ("bond0", 300, 30),
        ],
        &["eth0/device", "eth0/master", "eth1/device", "eth1/master"],
    );
    assert_eq!(total(&bond), (Some(300), Some(30)));
    // A bridge with a VM's tap and a VLAN: only the card counts.
    let bridge = net(
        &[
            ("eno1", 500, 50),
            ("br0", 400, 40),
            ("vnet0", 100, 10),
            ("eno1.20", 50, 5),
        ],
        &["eno1/device", "eno1/master", "vnet0/master"],
    );
    assert_eq!(total(&bridge), (Some(500), Some(50)));
    // No devices visible (a container): everything but loopback and
    // enslaved interfaces.
    let container = net(
        &[
            ("lo", 9, 9),
            ("eth0", 70, 7),
            ("veth1", 30, 3),
            ("wg0", 5, 1),
        ],
        &["veth1/master"],
    );
    assert_eq!(total(&container), (Some(75), Some(8)));
    // Per-interface rates stay as they are for display.
    let d = parse_detail(&bond);
    let bond0 = d.interfaces.iter().find(|i| i.name == "bond0").unwrap();
    assert_eq!(bond0.rx_bps, Some(300));
}

#[test]
fn interfaces_read_in_one_go_scale() {
    // Thousands of interfaces (a busy container host): bounded, no panic.
    let mut text = String::from("@@ifaces\n");
    for i in 0..3000 {
        text += &format!("/sys/class/net/veth{i}/operstate:up\n");
    }
    text += "/sys/class/net/eth0/address:52:54:00:00:00:01\n";
    text += "/sys/class/net/bad name/operstate:up\n/sys/class/net//x:y\n/etc/passwd:x\n";
    text += "@@ifkind\n/sys/class/net/veth1/master\n/sys/class/net/veth2/master:odd\n";
    let d = parse_detail(&text);
    assert_eq!(d.interfaces.len(), 256);
    assert!(d.interfaces[1].has_master);
    assert!(
        !d.interfaces[2].has_master,
        "a path with a value is not a kind line"
    );
    assert_sane(&d);
}

#[test]
fn a_user_named_user_is_a_login() {
    let d = parse_detail(
        "@@logins\nUSER       TTY      HOST             LOGIN        TIME\n\
         user     pts/0        192.0.2.1        2026-12-02T09:00:00+00:00   still logged in\n\
         User     tty1                          Tue Dec  1 09:00 - 09:05  (00:05)\n",
    );
    let Logins::Records(l) = &d.logins else {
        panic!("{:?}", d.logins)
    };
    assert_eq!(l.len(), 2);
    assert_eq!(l[0].user, "user");
    assert_eq!(l[1].user, "User");
}

#[test]
fn emmc_areas_and_multipath_paths_are_not_disks() {
    let stats = |names: &[&str]| {
        names
            .iter()
            .map(|n| format!(" 1 0 {n} 1 0 8 1 1 0 8 1 0 1 2 0 0 0 0 0 0\n"))
            .collect::<String>()
    };
    let names = [
        "mmcblk0",
        "mmcblk0p1",
        "mmcblk0boot0",
        "mmcblk0boot1",
        "mmcblk0rpmb",
        "nvme0n1",
        "nvme0c0n1",
        "nvme0n1p1",
    ];
    // Without /sys/block: from /proc/diskstats.
    let text = format!("@@disk1\n{}@@disk2\n{}", stats(&names), stats(&names));
    let d = parse_detail(&text);
    assert_eq!(names_of(&d), ["mmcblk0", "nvme0n1"]);
    // From /sys/block (the shell skips them too; the parser as well).
    let block: String = names
        .iter()
        .filter(|n| !n.contains('p') || n.ends_with("rpmb"))
        .map(|n| format!("{n}|100|0|0|\n"))
        .collect();
    let d = parse_detail(&format!("@@block\n{block}"));
    assert_eq!(names_of(&d), ["mmcblk0", "nvme0n1"]);
    assert!(DETAIL_COMMAND.contains("mmcblk*boot*|mmcblk*rpmb|nvme*c*n*"));
}

fn names_of(d: &HostDetail) -> Vec<&str> {
    d.block_devices.iter().map(|b| b.name.as_str()).collect()
}

#[test]
fn disk_total_is_the_dashboard_total() {
    // The same mounts, typed (detail) and untyped (probe): a bind mount,
    // a tmpfs called `none`, and a source with a space.
    let rows = [
        ("/dev/sda1", "ext4", "1000 400 600 40% /"),
        ("/dev/sda1", "ext4", "1000 400 600 40% /srv/bind"),
        ("none", "tmpfs", "64 0 64 0% /mnt/scratch"),
        ("map auto_home", "autofs", "0 0 0 100% /home"),
        ("tmpfs", "tmpfs", "100 1 99 1% /run/user/0"),
        ("//nas/share", "cifs", "5000 1000 4000 20% /mnt/nas"),
    ];
    let mut typed =
        String::from("@@df\nFilesystem Type 1024-blocks Used Available Capacity Mounted on\n");
    let mut plain =
        String::from("@@df\nFilesystem 1024-blocks Used Available Capacity Mounted on\n");
    for (src, ty, rest) in rows {
        typed += &format!("{src} {ty} {rest}\n");
        plain += &format!("{src} {rest}\n");
    }
    let d = parse_detail(&typed);
    let p = parse_probe(&plain);
    assert_eq!(
        mounts(&d),
        p.disks.iter().map(|x| x.mount.as_str()).collect::<Vec<_>>()
    );
    assert_eq!(mounts(&d), ["/", "/mnt/scratch", "/mnt/nas"]);
    assert_eq!(d.filesystems[0].fs_type.as_deref(), Some("ext4"));
    let (dh, ph) = (d.history_point(1), p.history_point(1));
    assert_eq!(
        (dh.disk_used_kib, dh.disk_total_kib),
        (ph.disk_used_kib, ph.disk_total_kib)
    );
    assert_eq!(dh.disk_total_kib, Some(1000 + 64 + 5000));
    // The probe parses typed output the same way too.
    // Typed rows also keep the filesystem type (for the ignore list, #127).
    let typed_probe = parse_probe(&typed);
    let no_type = |disks: &[opnterm_metrics::Disk]| -> Vec<opnterm_metrics::Disk> {
        disks
            .iter()
            .cloned()
            .map(|d| opnterm_metrics::Disk { fs_type: None, ..d })
            .collect()
    };
    assert_eq!(no_type(&typed_probe.disks), p.disks);
    assert_eq!(
        typed_probe
            .disks
            .iter()
            .map(|d| d.fs_type.as_deref())
            .collect::<Vec<_>>(),
        [Some("ext4"), Some("tmpfs"), Some("cifs")]
    );
}
