# OpnTerm logo

The mark is "Torn": a terminal torn open onto raw metal oxidising from copper to
verdigris, with a `>_` prompt. It nods to Rust through the metal, not the Rust
logo (a Rust Foundation trademark that can't be part of another product's logo).

| File | Use |
|---|---|
| `opnterm-icon.svg` | Master square icon |
| `opnterm-icon-macos.svg` | The same on Apple's icon grid (margin and shadow) |
| `opnterm-wordmark.svg` | Icon with "OpnTerm" (text in `currentColor`) |

Colours: copper `#e8823f`, rust `#b9532a`, verdigris `#3f9d8f`, patina flecks `#6fd0bf`,
iron `#1c2026`, prompt `#f1f3f5`.

Everything is generated: change `generate.py`, then run

```bash
python3 packaging/logo/generate.py
```

and render the PNGs (Linux sizes, the macOS `icon.icns` and `icon.png`) with Node and
Playwright's Chromium:

```bash
packaging/logo/render.sh
```

The Android launcher icon (adaptive, with a monochrome layer for themed icons) and the
top-bar logo are vector drawables written by `generate.py`.
