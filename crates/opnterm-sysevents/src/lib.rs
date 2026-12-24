// SPDX-License-Identifier: GPL-3.0-or-later
//! Tells the app when the computer is about to sleep or its screen locks,
//! so it can lock the vault (Settings > Security, on by default).
//!
//! - macOS: `NSWorkspace` sleep, wake and session notifications, and the
//!   `com.apple.screenIsLocked` / `com.apple.screenIsUnlocked` distributed
//!   notifications. Registering for
//!   them is the only `unsafe` code in OpnTerm, kept in `macos.rs`.
//! - Linux: logind over D-Bus (`PrepareForSleep`, and the session's `Lock`
//!   signal and `LockedHint` property).
//!
//! It also reads whether the system asks for reduced motion
//! ([`reduce_motion`]), which skips the unlock animation, and opens links
//! without bringing the browser to the front ([`open_url_behind`]).
//!
//! The app also notices a sleep afterwards with
//! `opnterm_vault::SleepDetector`, which needs no system support at all, so
//! a missing notification here only means the lock comes on wake.
#![cfg_attr(not(target_os = "macos"), forbid(unsafe_code))]
#![cfg_attr(target_os = "macos", deny(unsafe_code))]

/// Something that should lock the vault.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemEvent {
    /// The computer is about to sleep.
    WillSleep,
    /// The screen locked, or the user switched to another account.
    ScreenLocked,
    /// The screen unlocked, or the user switched back to this account.
    /// Only macOS reports it; "Unlock with my computer login" needs it.
    ScreenUnlocked,
    /// The computer woke from sleep. Only macOS reports it.
    Woke,
}

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as imp;

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "linux")]
use linux as imp;

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod imp {
    pub struct Watcher;
    pub fn watch(_: async_channel::Sender<super::SystemEvent>) -> Option<Watcher> {
        None
    }
    pub fn reduce_motion() -> Option<bool> {
        None
    }
    pub fn open_url_behind(_: &str) -> bool {
        false
    }
    pub fn key_event_text() -> Option<String> {
        None
    }
}

/// Keeps the notifications coming while it is alive.
pub struct Watcher {
    _inner: imp::Watcher,
}

/// Starts watching; events arrive on `events` (from any thread). `None`
/// when the system offers no way to watch (the wake-up check still works).
pub fn watch(events: async_channel::Sender<SystemEvent>) -> Option<Watcher> {
    imp::watch(events).map(|inner| Watcher { _inner: inner })
}

/// Whether the system asks apps to reduce motion, or `None` when it cannot
/// be read. It may block (on Linux a D-Bus call, or `gsettings`), so call it
/// off the UI thread.
///
/// - macOS: `NSWorkspace.accessibilityDisplayShouldReduceMotion` (System
///   Settings > Accessibility > Display > Reduce motion).
/// - Linux: the settings portal's `org.freedesktop.appearance`
///   `reduced-motion`, GNOME's `enable-animations` and KDE's
///   `AnimationDurationFactor`; without a portal, `gsettings`.
pub fn reduce_motion() -> Option<bool> {
    imp::reduce_motion()
}

/// Opens `url` in its app (the browser for a web page) without bringing
/// that app to the front, so the page opens where the browser already is
/// and OpnTerm stays in front. False when this system cannot do that or
/// `url` is not a URL: open it the usual way then.
///
/// - macOS: `NSWorkspace.openURL:configuration:completionHandler:` with
///   `activates` off. A plain open activates the browser, which raises
///   every one of its windows on every display over OpnTerm.
/// - Linux: false (`xdg-open` does not raise every browser window).
pub fn open_url_behind(url: &str) -> bool {
    imp::open_url_behind(url)
}

/// The text the key press being handled right now carries, on macOS: ""
/// for a dead key. Programs that type for you send text this way, with a
/// key number that means nothing. `None` elsewhere, off the main thread, or
/// when no key press is being handled.
pub fn key_event_text() -> Option<String> {
    imp::key_event_text()
}
