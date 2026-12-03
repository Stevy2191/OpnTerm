#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Refreshes the manufacturer table that "Scan network" uses to name a
# device from its MAC address: downloads the IEEE registry (MA-L, MA-M and
# MA-S) and writes crates/opnterm-scan/data/oui.txt.gz, which is compiled
# into the app. Run it before each release and commit the result.
#
# The file has one line per assignment, sorted: the prefix in upper-case hex
# (6 digits for MA-L, 7 for MA-M, 9 for MA-S), a tab and the organisation
# name with spaces trimmed and collapsed. gzip -n keeps it reproducible.
#
# Needs curl, python3 and gzip.
set -euo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
out="$root/crates/opnterm-scan/data/oui.txt.gz"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp" "$out.tmp"' EXIT

base="https://standards-oui.ieee.org"
for f in oui/oui.csv oui28/mam.csv oui36/oui36.csv; do
    echo "Downloading $base/$f"
    curl --fail --silent --show-error --location --retry 3 \
        -o "$tmp/$(basename "$f")" "$base/$f"
done

python3 -I - "$tmp/oui.csv" "$tmp/mam.csv" "$tmp/oui36.csv" >"$tmp/oui.txt" <<'PY'
import csv, re, sys

digits = {"MA-L": 6, "MA-M": 7, "MA-S": 9}
table = {}
for path in sys.argv[1:]:
    with open(path, newline="", encoding="utf-8") as f:
        for row in csv.DictReader(f):
            n = digits.get(row["Registry"].strip())
            prefix = row["Assignment"].strip().upper()
            name = re.sub(r"\s+", " ", row["Organization Name"]).strip()
            if n is None or not name or not re.fullmatch(r"[0-9A-F]{%d}" % n, prefix):
                continue
            table[prefix] = name
if len(table) < 10000:
    sys.exit(f"only {len(table)} assignments: the download looks wrong")
for prefix in sorted(table):
    print(f"{prefix}\t{table[prefix]}")
PY

# Written next to the old file, then moved over it, so a failed run never
# leaves half a file.
gzip -9n <"$tmp/oui.txt" >"$out.tmp"
mv -f "$out.tmp" "$out"
echo "Wrote $(wc -l <"$tmp/oui.txt" | tr -d ' ') assignments to $out ($(wc -c <"$out" | tr -d ' ') bytes)"
