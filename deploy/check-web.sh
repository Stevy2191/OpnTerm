#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# Checks that an OpnTerm server serves an official build of the web client:
# every file of the release's bundle, fetched from the server's /app/, must
# have the hash the release lists. The list is checked against SHA256SUMS,
# and SHA256SUMS against the release signing key (the one the apps trust).
#
#   deploy/check-web.sh https://opnterm.example.com [--version X.Y.Z]
#
# The version defaults to the one the server reports. Needs curl, sha256sum
# and minisign or rsign (rsign2) for the signature. --skip-signature checks
# the hashes only (trusting GitHub's HTTPS for the list).
#
# A pass shows what the server sent to this computer, this time. A server
# that is hacked could serve other people something else; the apps do not
# depend on the server's code at all.
set -euo pipefail

# packaging/release-signing.pub (deploy/tests/check-web.bats checks they match).
RELEASE_KEY="RWT7zTzCeDI2lrmdBvKX+EhIRoCP8zyHivcaZ+pRyGZYNYj9wxlnbOIg"
REPO_URL="${OPNTERM_RELEASES:-https://github.com/Stevy2191/OpnTerm/releases/download}"

OPT_SERVER=""
OPT_VERSION=""
OPT_SKIP_SIG=0

die() {
    echo "check-web: $*" >&2
    exit 2
}

usage() {
    sed -n '4,18p' "$0" | sed 's/^# \{0,1\}//'
}

parse_args() {
    while [ $# -gt 0 ]; do
        case "$1" in
        --version)
            [ $# -ge 2 ] || die "--version needs a version"
            OPT_VERSION="${2#v}"
            shift 2
            ;;
        --skip-signature)
            OPT_SKIP_SIG=1
            shift
            ;;
        -h | --help)
            usage
            exit 0
            ;;
        -*) die "unknown option $1" ;;
        *)
            [ -z "$OPT_SERVER" ] || die "one server at a time"
            OPT_SERVER="${1%/}"
            shift
            ;;
        esac
    done
    [ -n "$OPT_SERVER" ] || die "which server? (deploy/check-web.sh https://opnterm.example.com)"
    case "$OPT_SERVER" in
    https://* | http://localhost* | http://127.0.0.1*) ;;
    *) die "the server address must start with https://" ;;
    esac
    if [ -n "$OPT_VERSION" ] && ! valid_version "$OPT_VERSION"; then
        die "\"$OPT_VERSION\" is not a version like 0.2.10"
    fi
}

valid_version() {
    printf '%s' "$1" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$'
}

# The version the server reports at /v1/info.
server_version() {
    local info v
    info="$(curl -fsS --max-time 20 "$OPT_SERVER/v1/info")" || die "no answer from $OPT_SERVER/v1/info"
    v="$(printf '%s' "$info" | sed -n 's/.*"server_version" *: *"\([^"]*\)".*/\1/p')"
    valid_version "$v" || die "the server did not report a version (use --version)"
    printf '%s\n' "$v"
}

# A path from the release's list, safe to put in a URL: letters, digits,
# dots, dashes, underscores and slashes; no "..", no leading slash.
safe_path() {
    printf '%s' "$1" | grep -Eq '^[A-Za-z0-9_][A-Za-z0-9._/-]*$' && ! printf '%s' "$1" | grep -q '\.\.'
}

verify_signature() {
    local dir="$1" tag="$2" comment
    if command -v minisign >/dev/null; then
        minisign -Vm "$dir/SHA256SUMS" -x "$dir/SHA256SUMS.minisig" -P "$RELEASE_KEY" >/dev/null ||
            die "SHA256SUMS is not signed by the OpnTerm release key"
    elif command -v rsign >/dev/null; then
        rsign verify -q -P "$RELEASE_KEY" -x "$dir/SHA256SUMS.minisig" "$dir/SHA256SUMS" >/dev/null ||
            die "SHA256SUMS is not signed by the OpnTerm release key"
    else
        die "install minisign or rsign2 to check the signature, or use --skip-signature"
    fi
    # The signed comment names the release, so an older release's files
    # cannot stand in for this one's.
    comment="$(sed -n 's/^trusted comment: //p' "$dir/SHA256SUMS.minisig")"
    [ "$comment" = "opnterm-release $tag" ] || die "the signature is for \"$comment\", not $tag"
}

# Checks the file list against SHA256SUMS.
verify_list() {
    local dir="$1" list="$2" want got
    want="$(awk -v f="$list" '$2 == f || $2 == "*" f { print $1 }' "$dir/SHA256SUMS")"
    [ -n "$want" ] || die "SHA256SUMS does not list $list"
    got="$(sha256sum "$dir/$list" | cut -d' ' -f1)"
    [ "$want" = "$got" ] || die "$list does not match SHA256SUMS"
}

# Fetches every listed file from the server and compares. Prints a line per
# file; returns 1 if any differs or is missing.
check_files() {
    local list="$1" bad=0 n=0 hash path got
    while read -r hash path; do
        [ -n "$path" ] || continue
        safe_path "$path" || die "odd path in the list: $path"
        n=$((n + 1))
        # pipefail: a failed download fails the whole substitution.
        if ! got="$(curl -fsS --max-time 60 "$OPT_SERVER/app/$path" | sha256sum | cut -d' ' -f1)"; then
            echo "MISSING  $path"
            bad=1
        elif [ "$got" != "$hash" ]; then
            echo "CHANGED  $path"
            bad=1
        else
            echo "ok       $path"
        fi
    done <"$list"
    [ "$n" -gt 0 ] || die "the list is empty"
    return "$bad"
}

main() {
    parse_args "$@"
    local v tag dir list
    v="${OPT_VERSION:-$(server_version)}"
    tag="v$v"
    list="opnterm-web-$v.files.sha256"
    dir="$(mktemp -d)"
    trap 'rm -rf "$dir"' EXIT
    echo "Checking $OPT_SERVER/app/ against OpnTerm $v"
    for f in SHA256SUMS SHA256SUMS.minisig "$list"; do
        curl -fsSL --max-time 60 -o "$dir/$f" "$REPO_URL/$tag/$f" ||
            die "could not download $f of release $tag (does it have a web bundle?)"
    done
    if [ "$OPT_SKIP_SIG" = 1 ]; then
        echo "warning: not checking the signature (--skip-signature)" >&2
    else
        verify_signature "$dir" "$tag"
    fi
    verify_list "$dir" "$list"
    if check_files "$dir/$list"; then
        echo "PASS: the server serves the official web client $v."
    else
        echo "FAIL: the server's web client is not the official $v build." >&2
        exit 1
    fi
}

if [ -z "${OPNTERM_CHECK_SOURCE_ONLY:-}" ]; then
    main "$@"
fi
