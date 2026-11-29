# opnterm-skin

A skin is a directory with `skin.toml` and an optional `strings.toml`.

`skin.toml`:
- `ansi = [16 hex strings]` (must come before any table).
- `[manifest]`: `name`, `author`, `version`, `min_app_version` (semver), `license`.
  A skin whose `min_app_version` is newer than the app is rejected (`TooNew`).
- `[tokens]`: `ui_font`, `mono_font`, `ui_size`, `mono_size`, `radius`.
- `[colors]`: flat quoted keys such as `"bg.sidebar"`; values are `#rrggbb` or
  `#rrggbbaa`. Required: bg, bg.sidebar, bg.titlebar, bg.panel, bg.input, border, text,
  text.muted, accent, accent.text, accent.soft, success, warning, danger, danger.bg.
- `[variants]`: `tab` (rect|arched|tag), `status_bar` (plain|instruments|heartbeat),
  `button` (flat|pill|seal), `section_header` (label|plaque|blackletter).

`strings.toml`: a `[strings]` table of key = wording. Unknown keys fall back to the
built-in English text; "plain wording" mode ignores skin strings.

Contrast: pairs (text,bg), (text.muted,bg), (text,bg.sidebar), (text.muted,bg.sidebar),
(accent.text,accent), (text,bg.panel) below 4.5:1 (WCAG 2.1) produce warnings. Alpha is
ignored in contrast calculations.
