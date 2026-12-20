// SPDX-License-Identifier: GPL-3.0-or-later
//! Windows build numbers (from the file-sharing challenge) as the names
//! people know.

/// The name of the Windows with build number `build`, shown with the
/// number (`Windows 11 (22631)`). A build that client and server editions
/// share names both (`Windows 10 or Server 2019`); with `server` true
/// only the server's name is shown. `None` for a build that is not known.
pub fn windows_name(build: u16, server: bool) -> Option<String> {
    // (client name, server name) of a shared build; one name for the rest.
    let shared = |client: &str, srv: &str| {
        if server {
            format!("Windows {srv}")
        } else {
            format!("Windows {client} or {srv}")
        }
    };
    let name = match build {
        2600 => "Windows XP".to_string(),
        3790 => "Windows Server 2003".to_string(),
        6000..=6003 => shared("Vista", "Server 2008"),
        7600 | 7601 => shared("7", "Server 2008 R2"),
        9200 => shared("8", "Server 2012"),
        9600 => shared("8.1", "Server 2012 R2"),
        14393 => shared("10", "Server 2016"),
        17763 => shared("10", "Server 2019"),
        20348 => "Windows Server 2022".to_string(),
        25398 => "Windows Server 23H2".to_string(),
        26100 => shared("11", "Server 2025"),
        10240..=19999 => "Windows 10".to_string(),
        22000.. => "Windows 11".to_string(),
        _ => return None,
    };
    Some(format!("{name} ({build})"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_names() {
        assert_eq!(
            windows_name(22631, false).as_deref(),
            Some("Windows 11 (22631)")
        );
        assert_eq!(
            windows_name(17763, false).as_deref(),
            Some("Windows 10 or Server 2019 (17763)")
        );
        assert_eq!(
            windows_name(17763, true).as_deref(),
            Some("Windows Server 2019 (17763)")
        );
        assert_eq!(windows_name(0, false), None);
    }

    #[test]
    fn the_table() {
        let n = |b, s| windows_name(b, s).unwrap();
        assert_eq!(n(2600, false), "Windows XP (2600)");
        assert_eq!(n(3790, false), "Windows Server 2003 (3790)");
        assert_eq!(n(6002, false), "Windows Vista or Server 2008 (6002)");
        assert_eq!(n(6002, true), "Windows Server 2008 (6002)");
        assert_eq!(n(7601, false), "Windows 7 or Server 2008 R2 (7601)");
        assert_eq!(n(9200, false), "Windows 8 or Server 2012 (9200)");
        assert_eq!(n(9600, true), "Windows Server 2012 R2 (9600)");
        assert_eq!(n(14393, false), "Windows 10 or Server 2016 (14393)");
        assert_eq!(n(19045, true), "Windows 10 (19045)");
        assert_eq!(n(20348, false), "Windows Server 2022 (20348)");
        assert_eq!(n(25398, true), "Windows Server 23H2 (25398)");
        assert_eq!(n(26100, false), "Windows 11 or Server 2025 (26100)");
        assert_eq!(n(26100, true), "Windows Server 2025 (26100)");
        assert_eq!(n(26200, false), "Windows 11 (26200)");
        assert_eq!(windows_name(1234, false), None);
        assert_eq!(windows_name(8000, false), None);
        assert_eq!(windows_name(20000, false), None);
        assert_eq!(windows_name(21999, false), None);
    }
}
