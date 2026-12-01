#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Renders OpnTerm's icon PNGs from the SVG masters (run generate.py first):
# Linux hicolor sizes, the macOS .icns and icon.png. Needs Node with
# Playwright's Chromium, and Python 3.
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

node "$HERE/render.js" "$HERE/opnterm-icon.svg" "$ROOT/packaging/linux/icons/opnterm-" 32 48 64 128 256 512
node "$HERE/render.js" "$HERE/opnterm-icon-macos.svg" "$TMP/mac-" 16 32 64 128 256 512 1024
cp "$TMP/mac-1024.png" "$ROOT/apps/opnterm-mac/assets/icon.png"
python3 "$HERE/icns.py" "$ROOT/apps/opnterm-mac/assets/icon.icns" "$TMP/mac-"
echo "rendered icons"
