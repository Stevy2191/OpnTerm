// SPDX-License-Identifier: GPL-3.0-or-later
//! macOS: sleep, screen lock and fast user switching notifications, and
//! opening links without activating the browser.
#![allow(unsafe_code)]

use std::ptr::NonNull;

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2_app_kit::{NSApplication, NSEventType, NSWorkspace, NSWorkspaceOpenConfiguration};
use objc2_foundation::{
    NSDistributedNotificationCenter, NSNotification, NSNotificationCenter, NSString, NSURL,
    ns_string,
};

use crate::SystemEvent;

type Token = Retained<ProtocolObject<dyn NSObjectProtocol>>;

pub struct Watcher {
    observers: Vec<(Retained<NSNotificationCenter>, Token)>,
}

impl Drop for Watcher {
    fn drop(&mut self) {
        for (center, token) in &self.observers {
            // SAFETY: `token` is the observer object this same center
            // returned from `addObserverForName:object:queue:usingBlock:`,
            // which is the type `removeObserver:` expects.
            unsafe { center.removeObserver(token.as_ref()) };
        }
    }
}

fn observe(
    center: &Retained<NSNotificationCenter>,
    name: &NSString,
    event: SystemEvent,
    events: &async_channel::Sender<SystemEvent>,
) -> (Retained<NSNotificationCenter>, Token) {
    let events = events.clone();
    let block = RcBlock::new(move |_: NonNull<NSNotification>| {
        // Full or closed channel: the app has an event queued or is gone.
        let _ = events.try_send(event);
    });
    // SAFETY: no sender filter (`obj` is `None`, so no type to match); no
    // queue (`None`: the block runs on the posting thread, which is fine
    // because it only calls `try_send` on a channel that is `Send + Sync`);
    // and the block is sendable: it owns only that sender and a `Copy` enum.
    let token = unsafe {
        center.addObserverForName_object_queue_usingBlock(Some(name), None, None, &block)
    };
    (center.clone(), token)
}

pub fn key_event_text() -> Option<String> {
    let app = NSApplication::sharedApplication(MainThreadMarker::new()?);
    let event = app.currentEvent()?;
    // `characters` may only be asked of a key event.
    if event.r#type() != NSEventType::KeyDown {
        return None;
    }
    Some(event.characters()?.to_string())
}

pub fn watch(events: async_channel::Sender<SystemEvent>) -> Option<Watcher> {
    let workspace = NSWorkspace::sharedWorkspace().notificationCenter();
    let distributed: Retained<NSNotificationCenter> =
        Retained::into_super(NSDistributedNotificationCenter::defaultCenter());
    // The values of `NSWorkspaceWillSleepNotification` and
    // `NSWorkspaceSessionDidResignActiveNotification` are their own names;
    // using the strings avoids reading the extern statics.
    let observers = vec![
        observe(
            &workspace,
            ns_string!("NSWorkspaceWillSleepNotification"),
            SystemEvent::WillSleep,
            &events,
        ),
        observe(
            &workspace,
            ns_string!("NSWorkspaceSessionDidResignActiveNotification"),
            SystemEvent::ScreenLocked,
            &events,
        ),
        observe(
            &distributed,
            ns_string!("com.apple.screenIsLocked"),
            SystemEvent::ScreenLocked,
            &events,
        ),
        // The way back in: the screen unlocks, the user switches back, or
        // the computer wakes.
        observe(
            &distributed,
            ns_string!("com.apple.screenIsUnlocked"),
            SystemEvent::ScreenUnlocked,
            &events,
        ),
        observe(
            &workspace,
            ns_string!("NSWorkspaceSessionDidBecomeActiveNotification"),
            SystemEvent::ScreenUnlocked,
            &events,
        ),
        observe(
            &workspace,
            ns_string!("NSWorkspaceDidWakeNotification"),
            SystemEvent::Woke,
            &events,
        ),
    ];
    Some(Watcher { observers })
}

/// System Settings > Accessibility > Display > Reduce motion. `NSWorkspace`
/// may be used from any thread.
pub fn reduce_motion() -> Option<bool> {
    Some(NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion())
}

/// See [`crate::open_url_behind`]. Asynchronous: the open's result is not
/// waited for (as with a plain `openURL:`).
pub fn open_url_behind(url: &str) -> bool {
    let Some(url) = NSURL::URLWithString(&NSString::from_str(url)) else {
        return false;
    };
    let config = NSWorkspaceOpenConfiguration::configuration();
    config.setActivates(false);
    NSWorkspace::sharedWorkspace().openURL_configuration_completionHandler(&url, &config, None);
    true
}
