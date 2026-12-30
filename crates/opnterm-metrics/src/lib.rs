// SPDX-License-Identifier: GPL-3.0-or-later
//! Host metrics for the Dashboard: the read-only probe command run over SSH,
//! its parser, and the serializable sample types with their merge rule.
//!
//! GUI-free so the server can reuse it unchanged. Without the default
//! `check` feature (the TCP up/down check, which needs tokio's network)
//! it builds for the web client too.

pub mod api;
pub mod attention;
pub mod bar;
pub mod containers;
pub mod detail;
pub mod probe;
pub mod sample;
#[cfg(feature = "check")]
pub mod status;

pub use attention::{
    AlertScope, Attention, attention, attention_in, mount_ignored, ring_disk, ring_disk_in,
};
pub use bar::{
    BAR_COMMAND, BAR_EVERY_MS, BAR_TRIES, BarPoller, BarSample, BarStats, RootDisk, parse_bar,
};
pub use detail::{
    BlockDevice, CpuDetail, CpuSplit, DETAIL_COMMAND, Filesystem, HostDetail, Login, Logins,
    MemDetail, NetInterface, SystemInfo, parse_detail,
};
pub use opnterm_core::history_point::HistoryPoint;
pub use probe::{
    Container, ContainerState, CpuCounters, Disk, DockerState, Mem, PROBE_COMMAND, ProbeResult,
    parse_probe, probe_command, probe_command_in,
};
pub use sample::{
    HostSample, HostStatus, MetricsIssue, ProbeError, SampleSource, newer, no_figures,
};
#[cfg(feature = "check")]
pub use status::{CHECK_TIMEOUT, CheckError, NEXT_ADDRESS_DELAY, tcp_check, tcp_check_addrs};
