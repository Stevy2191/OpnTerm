# APK update fixtures

`SHA256SUMS` lists `OpnTerm-0.2.3.apk` (a stand-in file) and was signed, as
`SHA256SUMS.minisig`, with a throwaway key whose public half is `test.pub`; its
secret key was deleted right after. The trusted comment is
`opnterm-release v0.2.3`, as the release workflow writes it. This key is not
the release key and must never be trusted by the app.
