#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Builds the web client into <out-dir> (default dist/web): the page, its
# script and style, pkg/ with the WebAssembly module, and vendor/ with the
# terminal widget.
#
# Needs: rustup target wasm32-unknown-unknown, clang (for ring, once SSH is
# in), and wasm-bindgen-cli at the version in Cargo.lock. wasm-opt (from
# binaryen) is used when installed.
#
# Fails when the gzipped module is bigger than WEB_SIZE_BUDGET_KB (default
# 3584, raised from 1536 for the server sessions screens, from 1664 for the
# Dashboard and host metrics pages, from 1728 for the SSH config reader and
# workspace import and export, from 1792 for the host editor's
# algorithm sets, terminal settings and tunnels, from 1856 for the
# Discovery tab, from 1984 for its map of the switches, then from 2048 for
# the installer's admin account and sign-in by user name, then from 2112 for
# passkey unlock with sign-in passkeys, then from 2176 for the tmux
# sessions tab and pasting images, then from 2240 for a host's About:
# tags, colour and icon, nesting and features, then from 2304 for the
# colour themes, the accent colour and terminal themes, then from 2368 for
# the Services tool, then from 2432 for the Docker tool, then from 2496
# for the script library, then from 2560 for running scripts (#19, the Rhai
# engine, about 320 KiB gzipped), then from 2880 for backup destinations
# (#21, their editor and saving over SFTP), then from 2944 for
# notifications and push settings (#111), then from 3008 for approvals
# (#110): the requests, the rules editor and the gate), then from 3200 for
# the main-window redesign (rail, host drawer cards, pane cards, layout
# picker and shared keyboard, about 24 KiB), then from 3264 for the host
# editor's sections, search and inheritance rows (about 20 KiB), then from
# 3328 to 3584 for the Credentials page and key generation (about 105 KiB,
# with room for the Settings and tools pages), so size
# creep shows up in CI. CI measures it without
# wasm-opt; the server image runs wasm-opt.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
OUT="${1:-$ROOT/dist/web}"
BUDGET_KB="${WEB_SIZE_BUDGET_KB:-3584}"

cd "$ROOT"
WANT="$(awk '/^name = "wasm-bindgen"$/{getline; gsub(/"/,"",$3); print $3; exit}' Cargo.lock)"
HAVE="$(wasm-bindgen --version | awk '{print $2}')"
if [ "$WANT" != "$HAVE" ]; then
  echo "wasm-bindgen-cli $HAVE does not match wasm-bindgen $WANT in Cargo.lock;" >&2
  echo "install it with: cargo install wasm-bindgen-cli --version $WANT --locked" >&2
  exit 1
fi

# Source paths end up in the module (panic messages): make them the same
# wherever it is built, so builds compare equal and carry no builder's home
# folder.
CARGO_DIR="$(cd "${CARGO_HOME:-$HOME/.cargo}" 2>/dev/null && pwd || echo /cargo)"
# erase_components: Leptos keeps views behind one type instead of compiling
# code for every combination of tags (600 KiB less, gzipped).
cargo build --locked -p opnterm-web --target wasm32-unknown-unknown --profile web \
  --config "target.wasm32-unknown-unknown.rustflags=[\"--cfg=erase_components\", \"--remap-path-prefix=$ROOT=/opnterm\", \"--remap-path-prefix=$CARGO_DIR=/cargo\"]"
rm -rf "$OUT"
mkdir -p "$OUT/pkg"
# Without the function names (about 10 MB), which wasm-opt would drop
# too, so the size is the same where it is not installed (as in CI).
wasm-bindgen --target web --no-typescript --remove-name-section --out-dir "$OUT/pkg" \
  target/wasm32-unknown-unknown/web/opnterm-web.wasm
if command -v wasm-opt >/dev/null; then
  wasm-opt -Oz --enable-bulk-memory --enable-nontrapping-float-to-int \
    -o "$OUT/pkg/opnterm-web_bg.wasm" "$OUT/pkg/opnterm-web_bg.wasm"
fi
cp -R "$HERE"/static/. "$OUT/"
# The app's icons (tab, home screen, installed app), from the Linux packages.
mkdir -p "$OUT/icons"
cp "$ROOT"/packaging/linux/icons/opnterm-{32,256,512}.png "$OUT/icons/"
# The logo, on the Settings page's About.
cp "$ROOT"/packaging/logo/opnterm-icon.svg "$OUT/icons/"
# The apps' fonts (SIL Open Font License, licences beside them); see
# fonts/make.sh.
mkdir -p "$OUT/fonts"
cp "$HERE"/fonts/*.woff2 "$HERE"/fonts/*-LICENSE.txt "$OUT/fonts/"
# The terminal (xterm.js, MIT), vendored with its licence; see vendor/update.sh.
mkdir -p "$OUT/vendor"
cp "$HERE"/vendor/xterm.mjs "$HERE"/vendor/addon-fit.mjs "$HERE"/vendor/xterm.css \
  "$HERE"/vendor/LICENSE-xterm "$HERE"/vendor/LICENSE-addon-fit "$OUT/vendor/"

# Every script and stylesheet is asked for as `name?v=<version>`, the version
# being a hash of the build's files: a proxy that caches scripts (Nginx Proxy
# Manager's "Cache Assets") or a browser can then never pair a new module
# with old JavaScript after an update. The same build gives the same version.
V="$(cd "$OUT" && find . -type f -print0 | LC_ALL=C sort -z | xargs -0 sha256sum | sha256sum | cut -c1-16)"
for f in index.html main.js tear.js term.js; do
  sed -i.bak "s/__V__/$V/g" "$OUT/$f" && rm "$OUT/$f.bak"
done
if grep -rl "__V__" "$OUT" >/dev/null; then
  echo "a __V__ placeholder was left in the bundle" >&2
  exit 1
fi

SIZE_KB=$(( $(gzip -9 -c "$OUT/pkg/opnterm-web_bg.wasm" | wc -c) / 1024 ))
echo "web client: $(du -k "$OUT/pkg/opnterm-web_bg.wasm" | cut -f1) KiB, ${SIZE_KB} KiB gzipped (budget ${BUDGET_KB} KiB)"
if [ "$SIZE_KB" -gt "$BUDGET_KB" ]; then
  echo "the web client is over its size budget" >&2
  exit 1
fi
