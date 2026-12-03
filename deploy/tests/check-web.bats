#!/usr/bin/env bats
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# Tests for deploy/check-web.sh. Run from the repository root:
#   bats deploy/tests/check-web.bats
# curl, minisign and rsign are replaced by stubs on PATH: no network.

setup() {
    REPO=$(cd "$BATS_TEST_DIRNAME/../.." && pwd)
    STUBS=$BATS_TEST_TMPDIR/stubs
    SERVED=$BATS_TEST_TMPDIR/served
    RELEASE=$BATS_TEST_TMPDIR/release/v1.2.3
    mkdir -p "$STUBS" "$SERVED/pkg" "$RELEASE"
    # The bundle the server serves, and the release's list of it.
    printf '<!doctype html>' >"$SERVED/index.html"
    printf 'wasm bytes' >"$SERVED/pkg/app_bg.wasm"
    (cd "$SERVED" && sha256sum index.html pkg/app_bg.wasm) >"$RELEASE/opnterm-web-1.2.3.files.sha256"
    (cd "$RELEASE" && sha256sum opnterm-web-1.2.3.files.sha256) >"$RELEASE/SHA256SUMS"
    printf 'untrusted comment: x\nsig\ntrusted comment: opnterm-release v1.2.3\nsig2\n' \
        >"$RELEASE/SHA256SUMS.minisig"
    # curl: the release from $RELEASE, the server from $SERVED; -o or stdout.
    cat >"$STUBS/curl" <<STUB
#!/usr/bin/env bash
out=""; url=""
while [ \$# -gt 0 ]; do
  case "\$1" in -o) out="\$2"; shift 2 ;; --max-time) shift 2 ;; -*) shift ;; *) url="\$1"; shift ;; esac
done
case "\$url" in
  https://releases.test/*) f="$BATS_TEST_TMPDIR/release/\${url#https://releases.test/}" ;;
  https://term.test/v1/info) echo '{"server_version":"1.2.3","api_version":1}'; exit 0 ;;
  https://term.test/app/*) f="$SERVED/\${url#https://term.test/app/}" ;;
  *) exit 6 ;;
esac
[ -f "\$f" ] || exit 22
if [ -n "\$out" ]; then cp "\$f" "\$out"; else cat "\$f"; fi
STUB
    chmod +x "$STUBS/curl"
    printf '#!/usr/bin/env bash\nexit 0\n' >"$STUBS/minisign"
    chmod +x "$STUBS/minisign"
    ORIG_PATH=$PATH
    PATH=$STUBS:$PATH
    export OPNTERM_RELEASES=https://releases.test
    OPNTERM_CHECK_SOURCE_ONLY=1 source "$REPO/deploy/check-web.sh"
}

teardown() {
    PATH=$ORIG_PATH
}

@test "the embedded key is the release signing key" {
    [ "$RELEASE_KEY" = "$(sed -n 2p "$REPO/packaging/release-signing.pub")" ]
}

@test "parse_args wants an https server and a real version" {
    parse_args https://term.test/ --version v1.2.3
    [ "$OPT_SERVER" = https://term.test ]
    [ "$OPT_VERSION" = 1.2.3 ]
    OPT_SERVER="" OPT_VERSION=""
    run parse_args http://term.test
    [ "$status" -eq 2 ]
    [[ "$output" == *"https://"* ]]
    run parse_args https://term.test --version 1.2
    [ "$status" -eq 2 ]
    run parse_args
    [ "$status" -eq 2 ]
}

@test "safe_path takes bundle paths only" {
    safe_path index.html
    safe_path pkg/opnterm-web_bg.wasm
    safe_path vendor/LICENSE-xterm
    ! safe_path ../etc/passwd
    ! safe_path /etc/passwd
    ! safe_path 'a b'
    ! safe_path 'x?y=1'
    ! safe_path '.hidden'
}

@test "a server serving the release passes" {
    run main https://term.test
    [ "$status" -eq 0 ]
    [[ "$output" == *"against OpnTerm 1.2.3"* ]]
    [[ "$output" == *"ok       pkg/app_bg.wasm"* ]]
    [[ "$output" == *"PASS"* ]]
}

@test "a changed or missing file fails" {
    printf 'other bytes' >"$SERVED/pkg/app_bg.wasm"
    rm "$SERVED/index.html"
    run main https://term.test
    [ "$status" -eq 1 ]
    [[ "$output" == *"MISSING  index.html"* ]]
    [[ "$output" == *"CHANGED  pkg/app_bg.wasm"* ]]
    [[ "$output" == *"FAIL"* ]]
}

@test "a list that does not match SHA256SUMS is refused" {
    echo "0000  extra" >>"$RELEASE/opnterm-web-1.2.3.files.sha256"
    run main https://term.test
    [ "$status" -eq 2 ]
    [[ "$output" == *"does not match SHA256SUMS"* ]]
}

@test "a signature for another release is refused" {
    sed -i 's/v1.2.3/v1.2.2/' "$RELEASE/SHA256SUMS.minisig"
    run main https://term.test
    [ "$status" -eq 2 ]
    [[ "$output" == *"not v1.2.3"* ]]
}

@test "a bad signature is refused" {
    printf '#!/usr/bin/env bash\nexit 1\n' >"$STUBS/minisign"
    run main https://term.test
    [ "$status" -eq 2 ]
    [[ "$output" == *"not signed by the OpnTerm release key"* ]]
}

@test "without minisign or rsign it asks for one" {
    rm "$STUBS/minisign"
    PATH=$STUBS:$(dirname "$(command -v bash)"):/usr/bin:/bin
    if command -v minisign >/dev/null || command -v rsign >/dev/null; then
        skip "minisign or rsign is installed here"
    fi
    run main https://term.test
    [ "$status" -eq 2 ]
    [[ "$output" == *"install minisign"* ]]
    run main https://term.test --skip-signature
    [ "$status" -eq 0 ]
    [[ "$output" == *"not checking the signature"* ]]
}
