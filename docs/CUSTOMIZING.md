# Customizing

Highlighting profiles and skins. Back to the [README](../README.md).

## Highlighting profiles

A profile is a TOML file. Export a built-in one from Settings to start from it.

```toml
version = 1
id = "my-switch"        # 1-40 lowercase letters, digits or dashes
name = "My switch"

[[detect]]              # any pattern matching one of the first 50 lines picks it
pattern = '^[\w.-]+#\s*$'

[[rule]]                # rules apply in order; a later rule wins where they overlap
name = "Interface"
pattern = '\b(Gi|Te)\S*\d'
fg = "slot:interface"   # or a fixed colour, "#79b8ff"
bold = false            # also italic, underline
scope = "match"         # or "line" for the whole line
```

A profile can also say how its device pages long output, for **Send and save
output**: the command that turns paging off, sent first, and a pattern for the
pager's prompt, answered with a space if it shows anyway.

```toml
[paging]
off = "terminal length 0"
more = '-+ ?More ?-+'
```

Colour slots: `interface`, `up`, `down`, `ip`, `mac`, `vlan`, `log`, `prompt`,
`error`, `warning`. Each skin gives every slot a colour, so slot rules fit any skin.
Patterns use Rust's `regex` syntax (no look-around or back-references), which runs in
linear time; very large patterns are refused, and only the first 4,096 bytes of a line
are matched. A file from a newer OpnTerm is reported and left untouched.

## Make a skin

A skin is a folder with `skin.toml`, an optional `strings.toml`, and optional fonts
in `fonts/`. Zip it as `name.opnskin` and import it in Settings > Appearance &
highlighting. Export a built-in skin to get a working example. The format is in
[crates/opnterm-skin/README.md](../crates/opnterm-skin/README.md); in short:

- `[colors]` sets the 15 required colours (`bg`, `text`, `accent`…) and may add
  optional ones the decorations use: `brass`, `brass.light`, `brass.dark`, `leather`,
  `ember`, `ember.dark`, `glow`, `patina`, `parchment`, `parchment.text`, `blood`,
  `blood.dark`, `gold`, `gold.dark`, `trace` (`gold` also colours folder names and
  icons in the sidebar)
- `[tokens]` sets fonts and sizes, and `display_font` for headings
- `[variants]` picks the decorations: `tab` (rect, arched, tag, connector), `status_bar`
  (plain, instruments, heartbeat, forge, waveform, lights, current: how the bar shows
  the tab's traffic), `button` (flat, pill, seal, connector), `section_header` (label,
  plaque, blackletter), `frame` (none, brass, drips, circuit), `title` (plain,
  nameplate, blackletter, silkscreen), `status_dot` (dot, bulb, candle, pad),
  `terminal_frame` (none, porthole, mirror, component), `card` (card, index_card, slab).
  Copper Circuit uses the circuit set: a board of gold traces (`circuit`), gold
  connector-finger tabs and buttons (`connector`), a silkscreen label in the title bar
  (`silkscreen`), square solder-pad status lights (`pad`) and a component outline
  around the terminal (`component`). They are new after OpnTerm 0.3.0: older
  versions refuse a skin that uses them, so set `min_app_version` to the first
  release that has them
- `[variants]` also takes `unlock` (molten_pour, torn_open, pressure_release,
  real_blood, live_wire): the animation played when the vault unlocks while Settings >
  Appearance > Unlock animation is "Match skin" (the default). Steampunk uses
  `pressure_release`, Cursed `real_blood` and Copper Circuit `live_wire`; a skin
  without it gets Molten pour. New after OpnTerm 0.3.0; older versions ignore it, so
  unlike the circuit set it needs no newer `min_app_version`
- `[highlight]` gives the highlighting slots their colours
- `strings.toml` changes wording (`new_host`, `search_hosts`, `vault_locked`,
  `snippets`, `send`…); Settings > General > Plain wording turns it off

Skins are data only. An `.opnskin` may hold at most 32 files and 20 MB (10 MB per file),
only `skin.toml`, `strings.toml`, `LICENSE*` and `fonts/*.ttf|otf` (plus font license
texts). Anything else, a path that leaves the folder, a link, or a skin that needs a
newer OpnTerm is refused and nothing is written. Bundle only fonts you may
redistribute, with their license.

## Unlock animation

Settings > Appearance > Unlock animation picks what plays when the vault unlocks, over
the change from the unlock dialog to the Dashboard (or whatever "On start, open"
shows): Match skin (the default: the skin's `unlock` variant, else Molten pour),
Molten pour, Torn open, Pressure release, Real blood, Live wire, or Off. Each lasts at
most 3.5 s, starts after the vault is already unlocked, and stops at once on any
click or key.

It is skipped when the system asks for less motion: on macOS, System Settings >
Accessibility > Display > Reduce motion; on Linux, the desktop's "reduced motion"
setting read through the settings portal (`org.freedesktop.appearance`
`reduced-motion`, GNOME's Animations switch, `enable-animations`, or KDE's
animation speed set to instant), or `gsettings` when there is no portal. Where none
of these is available, choose Off.
