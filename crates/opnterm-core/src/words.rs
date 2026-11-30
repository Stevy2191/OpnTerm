// SPDX-License-Identifier: GPL-3.0-or-later
//! Words for the user's own computer, which differ between macOS and Linux
//! ("this Mac" on a Mac, "this computer" elsewhere).

/// "this Mac" / "this computer", for the middle of a sentence.
pub const THIS_COMPUTER: &str = if cfg!(target_os = "macos") {
    "this Mac"
} else {
    "this computer"
};

/// "This Mac" / "This computer", for the start of a sentence or a label.
pub const THIS_COMPUTER_TITLE: &str = if cfg!(target_os = "macos") {
    "This Mac"
} else {
    "This computer"
};

/// The app that manages local files: "Finder" / "the file manager".
pub const FILE_MANAGER: &str = if cfg!(target_os = "macos") {
    "Finder"
} else {
    "the file manager"
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_match_the_platform() {
        if cfg!(target_os = "macos") {
            assert_eq!(THIS_COMPUTER, "this Mac");
            assert_eq!(THIS_COMPUTER_TITLE, "This Mac");
            assert_eq!(FILE_MANAGER, "Finder");
        } else {
            assert_eq!(THIS_COMPUTER, "this computer");
            assert_eq!(THIS_COMPUTER_TITLE, "This computer");
            assert_eq!(FILE_MANAGER, "the file manager");
        }
    }
}
