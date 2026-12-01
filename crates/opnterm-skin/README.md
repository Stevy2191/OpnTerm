# opnterm-skin

A skin is a directory with `skin.toml` and an optional `strings.toml`.

`skin.toml`:
- `ansi = [16 hex strings]` (must come before any table).
- `[manifest]`: `name`, `author`, `version`, `min_app_version` (semver), `license`.
  A skin whose `min_app_version` is newer than the app is rejected (`TooNew`).
- `[tokens]`: `ui_font`, `mono_font`, `ui_size`, `mono_size`, `radius`, and optional
  `display_font` (headings and the title in decorated skins).
- `[colors]`: flat quoted keys such as `"bg.sidebar"`; values are `#rrggbb` or
  `#rrggbbaa`. Required: bg, bg.sidebar, bg.titlebar, bg.panel, bg.input, border, text,
  text.muted, accent, accent.text, accent.soft, success, warning, danger, danger.bg.
  Optional colours used by decorations (read with `Skin::color_or`): brass, brass.light,
  brass.dark, leather, ember, ember.dark, glow, patina, parchment, parchment.text,
  blood, blood.dark.
- `[variants]`: `tab` (rect|arched|tag), `status_bar` (plain|instruments|heartbeat),
  `button` (flat|pill|seal), `section_header` (label|plaque|blackletter),
  `frame` (none|brass|drips), `title` (plain|nameplate|blackletter),
  `status_dot` (dot|bulb|candle), `terminal_frame` (none|porthole|mirror),
  `card` (card|index_card|slab). Every slot is optional; a skin written before a slot
  existed gets its default.
- `[highlight]`: colours for the highlighting slots (interface, up, down, ip, mac, vlan,
  log, prompt, error, warning). Missing slots use the defaults; unknown slot names are
  ignored. Each slot below 3:1 against `bg` produces a warning.

`strings.toml`: a `[strings]` table of key = wording. Unknown keys fall back to the
built-in English text; "plain wording" mode ignores skin strings.

Contrast: pairs (text,bg), (text.muted,bg), (text,bg.sidebar), (text.muted,bg.sidebar),
(accent.text,accent), (text,bg.panel) below 4.5:1 (WCAG 2.1) produce warnings. Alpha is
ignored in contrast calculations.

Built-ins: Default Dark and Default Light (the Torn logo's iron, copper and patina), Classic (the original cyan Default Dark), Copper, Steampunk, Cursed (`skins/`).

`.opnskin` packages (`package.rs`): a zip of the skin folder. `read_package` checks
every entry before decompressing it (at most 32 files, 20 MB in all, 10 MB each; only
`skin.toml`, `strings.toml`, `LICENSE*`, `fonts/*.ttf|otf` and font license texts; no
absolute paths, `..`, backslashes, links or duplicates) and caps decompression;
`install` writes to a temporary folder and renames it into place.
