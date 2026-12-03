// SPDX-License-Identifier: GPL-3.0-or-later
//! Host metrics for the Dashboard: the read-only probe command run over SSH,
//! its parser, and the serializable sample types with their merge rule.
//!
//! GUI-free so the server can reuse it unchanged.

pub mod api;
pub mod attention;
pub mod detail;
pub mod probe;
pub mod sample;
pub mod status;

pub use attention::{Attention, attention};
pub use detail::{
    BlockDevice, CpuDetail, CpuSplit, DETAIL_COMMAND, Filesystem, HostDetail, Login, Logins,
    MemDetail, NetInterface, SystemInfo, parse_detail,
};
pub use opnterm_core::metrics_history::HistoryPoint;
pub use probe::{
    Container, ContainerState, CpuCounters, Disk, DockerState, Mem, PROBE_COMMAND, ProbeResult,
    parse_probe,
};
pub use sample::{HostSample, HostStatus, MetricsIssue, ProbeError, SampleSource, newer};
pub use status::{CHECK_TIMEOUT, CheckError, NEXT_ADDRESS_DELAY, tcp_check, tcp_check_addrs};
