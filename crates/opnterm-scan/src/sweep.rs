// SPDX-License-Identifier: GPL-3.0-or-later
//! Step 1 of a scan: which addresses answer. Only a few addresses are
//! worked on at a time, so results stream in a steady order instead of every
//! address finishing together at the end. The same port loop serves step 2
//! (identifying), sharing one limit on connections.

use std::future::Future;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinSet;

use crate::PortState;

/// What the port checks report.
#[derive(Debug)]
pub(crate) enum Hit {
    /// A port accepted a connection; `banner` is the SSH version line it sent.
    Open {
        addr: Ipv4Addr,
        port: u16,
        banner: Option<String>,
    },
    /// All the ports of `addr` are tried. `refused`: something refused a
    /// connection and nothing accepted one.
    Done { addr: Ipv4Addr, refused: bool },
}

/// Tries `ports` of every address in `targets`, working on at most
/// `max(1, concurrency / ports.len())` addresses at a time, in order.
/// Open ports and finished addresses go to `out` as they happen. Dropping
/// the future stops everything it started.
#[cfg(test)]
pub(crate) async fn find<P, F>(
    targets: Vec<Ipv4Addr>,
    ports: &[u16],
    concurrency: usize,
    probe: P,
    out: mpsc::Sender<Hit>,
) where
    P: Fn(SocketAddr) -> F + Clone + Send + Sync + 'static,
    F: Future<Output = (PortState, Option<String>)> + Send + 'static,
{
    let sem = Arc::new(Semaphore::new(concurrency.max(1)));
    find_shared(targets, ports, concurrency, sem, probe, out).await;
}

/// [`find`] with a connection limit shared with other work.
pub(crate) async fn find_shared<P, F>(
    targets: Vec<Ipv4Addr>,
    ports: &[u16],
    concurrency: usize,
    sem: Arc<Semaphore>,
    probe: P,
    out: mpsc::Sender<Hit>,
) where
    P: Fn(SocketAddr) -> F + Clone + Send + Sync + 'static,
    F: Future<Output = (PortState, Option<String>)> + Send + 'static,
{
    let at_once = (concurrency.max(1) / ports.len().max(1)).max(1);
    let ports: Arc<[u16]> = ports.into();
    let mut hosts: JoinSet<()> = JoinSet::new();
    let mut targets = targets.into_iter();
    loop {
        while hosts.len() < at_once
            && let Some(addr) = targets.next()
        {
            let (ports, sem, probe, out) = (ports.clone(), sem.clone(), probe.clone(), out.clone());
            hosts.spawn(async move {
                if let Some(t) = try_ports(addr, &ports, &sem, &probe, &out).await {
                    let refused = t.refused && t.open.is_empty();
                    let _ = out.send(Hit::Done { addr, refused }).await;
                }
            });
        }
        if hosts.join_next().await.is_none() {
            break;
        }
    }
}

/// What trying the ports of one address found.
pub(crate) struct Tried {
    pub open: Vec<u16>,
    /// Something refused a connection and nothing accepted one.
    pub refused: bool,
}

/// Tries `ports` of `addr`, each open one reported to `out` as it is found.
/// `None` when `out` is closed.
pub(crate) async fn try_ports<P, F>(
    addr: Ipv4Addr,
    ports: &[u16],
    sem: &Arc<Semaphore>,
    probe: &P,
    out: &mpsc::Sender<Hit>,
) -> Option<Tried>
where
    P: Fn(SocketAddr) -> F + Sync,
    F: Future<Output = (PortState, Option<String>)> + Send + 'static,
{
    let mut set: JoinSet<(u16, PortState, Option<String>)> = JoinSet::new();
    let (mut open, mut refused) = (Vec::new(), false);
    let mut take = |(port, state, banner): (u16, PortState, Option<String>)| match state {
        PortState::Open => {
            open.push(port);
            Some(Hit::Open { addr, port, banner })
        }
        PortState::Refused => {
            refused = true;
            None
        }
        PortState::Silent => None,
    };
    for &port in ports {
        let permit = sem.clone().acquire_owned().await.ok()?;
        let fut = probe(SocketAddr::from((addr, port)));
        set.spawn(async move {
            let _permit = permit;
            let (state, banner) = fut.await;
            (port, state, banner)
        });
        while let Some(Ok(r)) = set.try_join_next() {
            if let Some(h) = take(r) {
                out.send(h).await.ok()?;
            }
        }
    }
    while let Some(Ok(r)) = set.join_next().await {
        if let Some(h) = take(r) {
            out.send(h).await.ok()?;
        }
    }
    open.sort_unstable();
    Some(Tried { open, refused })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::time::Instant;

    /// 254 silent addresses; each probe sleeps 500 ms, then Silent.
    #[tokio::test(start_paused = true)]
    async fn a_quiet_network_is_steady_and_quick() {
        let targets: Vec<Ipv4Addr> = (1..=254).map(|i| Ipv4Addr::new(10, 0, 0, i)).collect();
        let (tx, mut rx) = mpsc::channel(64);
        let probe = |_: SocketAddr| async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            (PortState::Silent, None)
        };
        let start = Instant::now();
        let run = find(targets, crate::FIND_PORTS, 128, probe, tx);
        let collect = async {
            let mut times = Vec::new();
            while let Some(h) = rx.recv().await {
                if let Hit::Done { refused, .. } = h {
                    assert!(!refused);
                    times.push(Instant::now());
                }
            }
            times
        };
        let ((), times) = tokio::join!(run, collect);
        assert_eq!(times.len(), 254);
        let total = *times.last().unwrap() - start;
        let longest_gap = times
            .windows(2)
            .map(|w| w[1] - w[0])
            .chain([times[0] - start])
            .max()
            .unwrap();
        assert!(total <= Duration::from_secs(10), "{total:?}");
        assert!(longest_gap <= Duration::from_secs(1), "{longest_gap:?}");
    }
}
