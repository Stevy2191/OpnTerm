#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Refreshes the vendored terminal (xterm.js and its fit addon, both MIT) in
# this folder from the npm registry. Each tarball is checked against the
# integrity hash below before anything is unpacked; to update, change the
# versions and hashes (from `npm view <pkg>@<version> dist.integrity`), run
# this, and check the page still loads under the CSP.
#
# The files are kept in the repository so builds need no network and give
# the same bytes every time.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

XTERM_VERSION=6.0.0
XTERM_SHA512=TQwDdQGtwwDt+2cgKDLn0IRaSxYu1tSUjgKarSDkUM0ZNiSRXFpjxEsvc/Zgc5kq5omJ+V0a8/kIM2WD3sMOYg==
FIT_VERSION=0.11.0
FIT_SHA512=jYcgT6xtVYhnhgxh3QgYDnnNMYTcf8ElbxxFzX0IZo+vabQqSPAjC3c1wJrKB5E19VwQei89QCiZZP86DCPF7g==

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

fetch() { # name version sha512 -> $TMP/<name>/package
  local name="$1" version="$2" want="$3"
  local tgz="$TMP/$name.tgz"
  curl -fsSL "https://registry.npmjs.org/@xterm/$name/-/$name-$version.tgz" -o "$tgz"
  local have
  have="$(openssl dgst -sha512 -binary "$tgz" | base64 -w0)"
  if [ "$have" != "$want" ]; then
    echo "@xterm/$name $version: checksum mismatch" >&2
    exit 1
  fi
  mkdir -p "$TMP/$name"
  tar -xzf "$tgz" -C "$TMP/$name"
}

fetch xterm "$XTERM_VERSION" "$XTERM_SHA512"
fetch addon-fit "$FIT_VERSION" "$FIT_SHA512"

# Without the source map comments: the maps are not shipped.
sed '/^\/\/# sourceMappingURL=/d' "$TMP/xterm/package/lib/xterm.mjs" >"$HERE/xterm.mjs"
cp "$TMP/xterm/package/css/xterm.css" "$HERE/xterm.css"
cp "$TMP/xterm/package/LICENSE" "$HERE/LICENSE-xterm"
sed '/^\/\/# sourceMappingURL=/d' "$TMP/addon-fit/package/lib/addon-fit.mjs" >"$HERE/addon-fit.mjs"
cp "$TMP/addon-fit/package/LICENSE" "$HERE/LICENSE-addon-fit"
echo "xterm $XTERM_VERSION and addon-fit $FIT_VERSION vendored in $HERE"
