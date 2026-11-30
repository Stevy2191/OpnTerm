# Update signature fixtures

`SHA256SUMS` and `SHA256SUMS.minisig` were signed with a throwaway key whose
public half is `test.pub` (its secret key was deleted right after). The
trusted comment is `opnterm-release v0.2.3`, as the release workflow writes it.
This key is not the release key and must never be trusted by the app.
