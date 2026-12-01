#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Packs PNGs into a macOS .icns: icns.py <out.icns> <png-prefix> (prefix16.png ... prefix1024.png)."""
import struct
import sys

out, prefix = sys.argv[1], sys.argv[2]
# icns type -> pixel size of the PNG it holds (retina types reuse the larger PNGs).
TYPES = [("icp4", 16), ("icp5", 32), ("icp6", 64), ("ic07", 128), ("ic08", 256), ("ic09", 512),
         ("ic10", 1024), ("ic11", 32), ("ic12", 64), ("ic13", 256), ("ic14", 512)]
chunks = b""
for kind, size in TYPES:
    data = open(f"{prefix}{size}.png", "rb").read()
    chunks += kind.encode() + struct.pack(">I", len(data) + 8) + data
with open(out, "wb") as f:
    f.write(b"icns" + struct.pack(">I", len(chunks) + 8) + chunks)
print("wrote", out)
