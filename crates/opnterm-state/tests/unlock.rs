// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_state::*;

#[test]
fn password_rules() {
    assert_eq!(
        check_new_password("short", "short"),
        Err(PasswordIssue::TooShort { min: 12 })
    );
    assert_eq!(
        check_new_password("123456789012", "123456789013"),
        Err(PasswordIssue::Mismatch)
    );
    assert_eq!(check_new_password("123456789012", "123456789012"), Ok(()));
    // chars, not bytes: 11 multibyte chars is too short
    assert!(check_new_password("ééééééééééé", "ééééééééééé").is_err());
    assert!(check_new_password("éééééééééééé", "éééééééééééé").is_ok());
}
