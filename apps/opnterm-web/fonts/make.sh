#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Makes the web page's fonts from the app's own font files
# (apps/opnterm-mac/assets/fonts): Inter for the interface and JetBrains Mono
# for terminals, and the skins' own fonts (Steampunk: Crimson Pro, Courier
# Prime, Cinzel; Cursed: Cormorant Garamond, Grenze Gotisch), as WOFF2 cut down to the characters the page and terminals
# use (the browser falls back to the system's fonts for anything else). The
# results are committed, so building the page needs no font tools.
#
# Needs fonttools and brotli: python3 -m pip install fonttools brotli
# Run it again only when the app's fonts change.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SRC="$(cd "$HERE/../../opnterm-mac/assets/fonts" && pwd)"
SUBSET="${PYFTSUBSET:-pyftsubset}"

# Latin, Greek, punctuation, arrows, maths, technical symbols, box drawing,
# blocks and shapes; Powerline's symbols for the terminal.
TEXT="U+0000-024F,U+0370-03FF,U+2000-206F,U+20A0-20CF,U+2100-214F,U+2190-21FF"
TEXT="$TEXT,U+2200-22FF,U+2300-23FF,U+2500-259F,U+25A0-25FF,U+2600-26FF,U+2700-27BF"
MONO="$TEXT,U+E0A0-E0A3,U+E0B0-E0B3"

for f in Inter-Regular Inter-Medium Inter-SemiBold; do
  "$SUBSET" "$SRC/$f.otf" --unicodes="$TEXT" --layout-features='*' \
    --flavor=woff2 --output-file="$HERE/$f.woff2"
done
for f in JetBrainsMono-Regular JetBrainsMono-Bold; do
  "$SUBSET" "$SRC/$f.ttf" --unicodes="$MONO" --layout-features='*' \
    --flavor=woff2 --output-file="$HERE/$f.woff2"
done
# The skins' fonts: a browser fetches them only for the skin that uses them.
for f in CrimsonPro-Regular CrimsonPro-SemiBold Cinzel-Regular Cinzel-Bold \
  CormorantGaramond-Medium CormorantGaramond-SemiBold GrenzeGotisch-Regular GrenzeGotisch-Bold; do
  "$SUBSET" "$SRC/$f.ttf" --unicodes="$TEXT" --layout-features='*' \
    --flavor=woff2 --output-file="$HERE/$f.woff2"
done
for f in CourierPrime-Regular CourierPrime-Bold; do
  "$SUBSET" "$SRC/$f.ttf" --unicodes="$MONO" --layout-features='*' \
    --flavor=woff2 --output-file="$HERE/$f.woff2"
done
for f in Inter JetBrainsMono CrimsonPro Cinzel CormorantGaramond GrenzeGotisch CourierPrime; do
  cp "$SRC/$f-LICENSE.txt" "$HERE/"
done
