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
  blood, blood.dark, gold, gold.dark, trace. `gold` (gold plating, solder points, and
  folder names and icons in the sidebar and on the Dashboard; else `accent`),
  `gold.dark` (the lower end of the plating's gradient; else `gold`) and `trace`
  (circuit traces, the gold lines and the silkscreen label; else `gold`).
- `[variants]`: `tab` (rect|arched|tag|connector), `status_bar`
  (plain|instruments|heartbeat|forge|waveform|lights|current, below), `button`
  (flat|pill|seal|connector), `section_header` (label|plaque|blackletter),
  `frame` (none|brass|drips|circuit), `title` (plain|nameplate|blackletter|silkscreen),
  `status_dot` (dot|bulb|candle|pad), `terminal_frame` (none|porthole|mirror|component),
  `card` (card|index_card|slab). Every slot is optional; a skin written before a slot
  existed gets its default. A value the app does not know (a typo, or a style from a
  newer OpnTerm) is an error and the skin is not loaded, so a shared skin that uses a
  newer style should raise `min_app_version` to the first release that has it.
- The circuit set (Copper Circuit, new after 0.3.0, so a shared skin that uses them sets
  `min_app_version` to the first release that has them; any skin may use each one alone):
  - `frame = "circuit"`: faint gold traces with solder points (vias) behind the
    content, in the empty margins of the sidebar, the Dashboard and the Component
    terminal frame (never under rows, cards, text fields or the terminal grid), and a
    gold line under the title bar and above the slim status bar. Nothing animates.
  - `tab = "connector"`: the active tab is a gold-plated connector finger (`gold` to
    `gold.dark`, `accent.text` ink); its status light sits on a dark chip.
  - `button = "connector"`: primary buttons plated the same way.
  - `title = "silkscreen"`: "OPNTERM · <SKIN NAME>" in small mono capitals in `trace`.
  - `status_dot = "pad"`: a square solder pad inside a square ring.
  - `terminal_frame = "component"`: a `trace` outline with an inner `border` ring and a
    `gold` solder point at each corner.
- `unlock` (molten_pour|torn_open|pressure_release|real_blood|live_wire): the animation
  Settings > Appearance > Unlock animation plays on "Match skin" when the vault unlocks
  (Steampunk `pressure_release`, Cursed `real_blood`, Copper Circuit `live_wire`; not
  set: `molten_pour`). New after 0.3.0; older apps ignore the key (only an unknown
  value is an error), so it needs no newer `min_app_version`. The
  ids, names and timings (each at most 3.5 s) are in `src/unlock.rs`, shared with the
  web client; the app draws them in `crates/opnterm-ui/src/unlock_anim/`.
- `status_bar` styles: each shows the active tab's connection, device profile,
  forwards and tunnels, size and encoding, plus the tab's traffic ("flow rates") in
  its own way:
  - `plain`: a small bar sparkline of the last 30 s in the accent, "↓ 304 B/s ↑ 2 B/s".
  - `instruments` (Steampunk, 66 px tall): round brass gauges, "Flow in · 304 B/s".
  - `heartbeat` (Cursed, 36 px): an ECG line of the last minute, "pulse 306 B/s".
  - `forge` (Default Dark): one heat bar per direction that glows from iron
    (`text.muted`) through copper (`accent`) to `ember`, "in 304 B/s · out 2 B/s".
  - `waveform` (Default Light): a soft filled waveform of the last 60 s in the accent,
    in above the axis and out mirrored below, "↓ 304 B/s ↑ 2 B/s".
  - `lights` (Classic): RX and TX lights (`success`, `warning`) that light up with the
    current second's traffic, "RX 304 B/s TX 2 B/s" in the mono font.
  - `current` (Copper Circuit): a small analog ammeter for the total, with an `ember` red
    zone, "current 306 B/s".
- `[highlight]`: colours for the highlighting slots (interface, up, down, ip, mac, vlan,
  log, prompt, error, warning). Missing slots use the defaults; unknown slot names are
  ignored. Each slot below 3:1 against `bg` produces a warning.

`strings.toml`: a `[strings]` table of key = wording. Unknown keys fall back to the
built-in English text; "plain wording" mode ignores skin strings.

Contrast: pairs (text,bg), (text.muted,bg), (text,bg.sidebar), (text.muted,bg.sidebar),
(accent.text,accent), (text,bg.panel) below 4.5:1 (WCAG 2.1) produce warnings. Alpha is
ignored in contrast calculations.

Built-ins: Default Dark and Default Light (the Torn logo's iron, copper and patina), Classic (the original cyan Default Dark), Copper Circuit (id `copper`), Steampunk, Cursed (`skins/`).

`.opnskin` packages (`package.rs`): a zip of the skin folder. `read_package` checks
every entry before decompressing it (at most 32 files, 20 MB in all, 10 MB each; only
`skin.toml`, `strings.toml`, `LICENSE*`, `fonts/*.ttf|otf` and font license texts; no
absolute paths, `..`, backslashes, links or duplicates) and caps decompression;
`install` writes to a temporary folder and renames it into place.
