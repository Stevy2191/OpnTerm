// SPDX-License-Identifier: GPL-3.0-or-later
//! System notifications: the notices of server accounts (#111), shown by
//! the system (Notification Center on
//! macOS, the desktop's notification service on Linux). Shown from a
//! thread of their own, as the system call can wait; a failure (no
//! notification service) is ignored.

/// Shows each (title, body) as a system notification (server notices,
/// #111).
pub fn show_texts(texts: Vec<(String, String)>) {
    if texts.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        #[cfg(target_os = "macos")]
        {
            static APP: std::sync::Once = std::sync::Once::new();
            APP.call_once(|| {
                let _ = notify_rust::set_application("io.github.stevy2191.opnterm");
            });
        }
        for (title, body) in texts {
            let _ = notify_rust::Notification::new()
                .appname("OpnTerm")
                .summary(&title)
                .body(&body)
                .show();
        }
    });
}
