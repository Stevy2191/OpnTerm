// SPDX-License-Identifier: GPL-3.0-or-later
//! What every app says about PowerShell (WinRM) hosts.

/// The known-hosts algorithm of a certificate. The entry's fingerprint is
/// the certificate's SHA-256, 64 lower-case hex digits.
pub const CERT_ALGORITHM: &str = "x509-sha256";

/// Asked before a host is set to HTTP, with Cancel and [`USE_HTTP`].
pub const HTTP_WARNING: &str = "Over HTTP the session is still encrypted, but nothing proves \
    which machine answered, and someone on the network could attack the sign-in. Use it only on \
    a network you trust.";

pub const USE_HTTP: &str = "Use HTTP";

/// Sets up an HTTPS listener. To be run on the host, as administrator.
pub const HTTPS_SETUP: &str = "\
$c = New-SelfSignedCertificate -DnsName $env:COMPUTERNAME -CertStoreLocation Cert:\\LocalMachine\\My
New-Item -Path WSMan:\\localhost\\Listener -Transport HTTPS -Address * -CertificateThumbPrint $c.Thumbprint -Force
New-NetFirewallRule -DisplayName 'WinRM HTTPS' -Direction Inbound -Protocol TCP -LocalPort 5986 -Action Allow
";

pub const COPY_SETUP: &str = "Copy setup command";
pub const HTTP_FOR_HOST: &str = "Use HTTP for this host";

pub const NO_HTTPS_ANSWER: &str = "Nothing answered on the HTTPS port. Windows Server listens \
    only on HTTP until a certificate is set up.";

/// What [`COPY_SETUP`] is for.
pub const SETUP_NOTE: &str = "The setup command makes a certificate and opens port 5986. Run it \
    on the host, in PowerShell as administrator.";

/// A sign-in Windows refused. It is never tried again by itself, which could
/// lock the account.
pub const SIGN_IN_REFUSED: &str =
    "Windows refused the sign-in. Check the username, the domain and the password.";

/// Under a certificate asked about.
pub const CERTIFICATE_NOTE: &str = "Check it against the certificate on the host. Once trusted, \
    it is saved for all your devices and checked every time.";

/// Whether a known-hosts algorithm, as a question names it, is a
/// certificate's.
pub fn is_certificate(algorithm: &str) -> bool {
    algorithm == CERT_ALGORITHM
}

/// The digits in groups of four, for comparing by eye.
pub fn grouped(hex: &str) -> String {
    let digits: Vec<char> = hex.chars().collect();
    let groups: Vec<String> = digits.chunks(4).map(|g| g.iter().collect()).collect();
    groups.join(" ")
}

/// The question about a certificate seen for the first time: its title, and
/// its lines, the digits last. `address`: with the port.
pub fn certificate_text(name: &str, address: &str, hex: &str) -> (String, Vec<String>) {
    (
        format!("First connection to {name}"),
        vec![
            format!("{address} identifies itself with this certificate (SHA-256):"),
            grouped(hex),
        ],
    )
}

/// The warning about a certificate that is not the one trusted before.
pub fn certificate_changed_text() -> (&'static str, &'static str) {
    (
        "Warning: the certificate has changed",
        "The host showed a different certificate than the one you trusted before. Someone may be \
         intercepting the connection, or the host has a new certificate. OpnTerm did not sign in.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_are_these() {
        assert_eq!(
            HTTP_WARNING,
            "Over HTTP the session is still encrypted, but nothing proves which machine answered, and someone on the network could attack the sign-in. Use it only on a network you trust."
        );
        let lines: Vec<&str> = HTTPS_SETUP.lines().collect();
        assert_eq!(
            lines,
            [
                r"$c = New-SelfSignedCertificate -DnsName $env:COMPUTERNAME -CertStoreLocation Cert:\LocalMachine\My",
                r"New-Item -Path WSMan:\localhost\Listener -Transport HTTPS -Address * -CertificateThumbPrint $c.Thumbprint -Force",
                "New-NetFirewallRule -DisplayName 'WinRM HTTPS' -Direction Inbound -Protocol TCP -LocalPort 5986 -Action Allow",
            ]
        );
        let (title, text) = certificate_text("win-01", "win-01:5986", &"ab12".repeat(16));
        assert_eq!(title, "First connection to win-01");
        assert_eq!(
            text[0],
            "win-01:5986 identifies itself with this certificate (SHA-256):"
        );
        assert_eq!(text[1], ["ab12"; 16].join(" "));
    }
}
