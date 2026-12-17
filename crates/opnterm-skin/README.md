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
  blood, blood.dark, gold, gold.dark, trace. `meter` is the colour of the usage rings,
  bars and gauges (the Dashboard CPU/MEM/DISK rings, the metrics bars); a skin that
  leaves it out gets `accent` (`Tokens::meter()`). Danger and warning colours still
  override it over a threshold. Cursed sets it to bone so red means only trouble. `gold` (gold plating, solder points, and
  folder names and icons in the sidebar and on the Dashboard; else `accent`),
  `gold.dark` (the lower end of the plating's gradient; else `gold`) and `trace`
  (circuit traces, the gold lines and the silkscreen label; else `gold`).
- `[variants]`: `tab` (rect|arched|connector), `status_bar`
  (plain|heartbeat|forge|waveform|lights|current, below), `button`
  (flat|seal|connector), `section_header` (label|blackletter),
  `frame` (none|drips|circuit), `title` (plain|blackletter|silkscreen),
  `status_dot` (dot|candle|pad), `terminal_frame` (none|mirror|component),
  `card` (card|slab). Every slot is optional; a skin written before a slot
  existed gets its default. A value the app does not know (a typo, a style from a
  newer OpnTerm, or one that was removed: Steampunk's `tag`, `instruments`, `pill`,
  `plaque`, `brass`, `nameplate`, `bulb`, `porthole`, `index_card`) is not an error:
  that part is drawn plain (the slot's default) and the skin still loads. The same
  goes for `unlock`. Apps older than this change still reject an unknown value, so a
  skin shared with older apps should raise `min_app_version` to the first release
  that has the styles it uses.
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
- `unlock` (real_blood): the animation Settings > Appearance > Unlock animation plays on
  "Match skin" when the vault unlocks (Cursed `real_blood`; not set: none, the skin
  unlocks straight to the Dashboard). Real Blood is the only animation; a removed
  value (`molten_pour`, `torn_open`, `pressure_release`, `live_wire`) reads as not set.
  Older apps ignore the key, so it needs no newer `min_app_version`. The id, name and
  timing (at most 3.5 s) are in `src/unlock.rs`, shared with the web client (which draws nothing for now); the app
  draws it in `crates/opnterm-ui/src/unlock_anim/`.
- `status_bar` styles: each shows the active tab's connection, device profile,
  forwards and tunnels, size and encoding, plus the tab's traffic ("flow rates") in
  its own way:
  - `plain`: a small bar sparkline of the last 30 s in the accent, "↓ 304 B/s ↑ 2 B/s".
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

Built-ins: Default Dark and Default Light (the Torn logo's iron, copper and patina), Classic (the original cyan Default Dark), Copper Circuit (id `copper`), Cursed (`skins/`).

`.opnskin` packages (`package.rs`): a zip of the skin folder. `read_package` checks
every entry before decompressing it (at most 32 files, 20 MB in all, 10 MB each; only
`skin.toml`, `strings.toml`, `LICENSE*`, `fonts/*.ttf|otf` and font license texts; no
absolute paths, `..`, backslashes, links or duplicates) and caps decompression;
`install` writes to a temporary folder and renames it into place.
