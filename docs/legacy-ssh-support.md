# Legacy SSH algorithm support

Result of the Task 11 spike: each legacy algorithm was negotiated by a minimal
russh 0.65 client (features `des`, `dsa`) against the `sshd-legacy` fixture
(Alpine 3.12, OpenSSH 8.3p1, `127.0.0.1:2223`). In each run the algorithm under
test was the *only* one offered for its kind, and password auth had to succeed.
Test: `cargo test -p opnterm-ssh --test policy -- --include-ignored`.

| Algorithm | russh support | Negotiated against fixture | Note |
|---|---|---|---|
| diffie-hellman-group14-sha1 | yes | yes | |
| diffie-hellman-group1-sha1 | yes | yes | 1024-bit group; weak, legacy devices only |
| ssh-rsa (SHA-1) | yes | yes | |
| ssh-dss | yes | yes | needs russh feature `dsa` |
| aes128-cbc | yes | yes | |
| aes256-cbc | yes | yes | |
| 3des-cbc | yes | yes | needs russh feature `des` |
| hmac-sha1 | yes | yes | tested with cipher pinned to aes128-ctr so the MAC is actually used |

All legacy algorithms negotiate, so `is_supported` returns true for every
`SshAlgorithm` variant. Anything that later fails gets `is_supported = false`
and the UI shows it greyed out with `UNSUPPORTED_NOTE` ("Not supported yet").
