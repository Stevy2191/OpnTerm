// SPDX-License-Identifier: GPL-3.0-or-later
//! Running network scans: the app installs a [`NetworkScanner`] that runs
//! them on its async runtime and hands their events to the UI thread. The
//! Discovery tab ([`crate::discovery`]) starts them; it replaced the
//! "Scan network" dialog, whose add-hosts logic it reuses (`scan_import`).

use std::net::Ipv4Addr;
use std::rc::Rc;

use gpui::{App, Global};
use opnterm_scan::{ScanEvent, ScanOptions};

/// Called with each event of a running scan.
pub type ScanEvents = Box<dyn FnMut(ScanEvent, &mut App)>;

/// Stops a running scan when dropped.
pub struct ScanHandle(Option<Box<dyn FnOnce()>>);

impl ScanHandle {
    pub fn new(cancel: impl FnOnce() + 'static) -> Self {
        ScanHandle(Some(Box::new(cancel)))
    }
}

impl Drop for ScanHandle {
    fn drop(&mut self) {
        if let Some(cancel) = self.0.take() {
            cancel();
        }
    }
}

/// Runs scans on the app's async runtime (the UI crate has none).
pub trait NetworkScanner {
    fn start(
        &self,
        targets: Vec<Ipv4Addr>,
        opts: ScanOptions,
        cx: &mut App,
        on_event: ScanEvents,
    ) -> ScanHandle;

    /// Asks `devices` and this computer's gateways over SNMP only
    /// (`opnterm_scan::ask_snmp`); the events end with `Asked`, then
    /// `Finished`.
    fn ask_snmp(
        &self,
        devices: Vec<opnterm_scan::Device>,
        community: opnterm_scan::Community,
        cx: &mut App,
        on_event: ScanEvents,
    ) -> ScanHandle;
}

/// The installed [`NetworkScanner`], as a GPUI global.
#[derive(Clone)]
pub struct ScannerHandle(pub Rc<dyn NetworkScanner>);

impl Global for ScannerHandle {}
