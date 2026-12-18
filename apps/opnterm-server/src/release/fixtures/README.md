# Server-image manifest fixtures

`server-image.json` and `server-image.json.minisig` were signed with a
throwaway key whose public half is `test.pub` (the secret key was deleted
right after), with the trusted comment `opnterm-release v0.6.2`, as the release
workflow writes it. This key is not the release key and must never be trusted.
