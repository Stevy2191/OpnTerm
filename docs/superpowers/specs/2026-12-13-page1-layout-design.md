<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# Page 1 layout redesign: main window and terminal

Signed off by Sean, 2026-12-13. Mockups:
https://claude.ai/artifact/2QzUPUFykZRBMMLjmvvCWo

## Intent

OpnTerm feels busy and crowded. With a shell open, the terminal gets only about 40% of
the window width. The goal is for the terminal to get most of the window, with the
desktop app, the web UI and the Android app looking as alike as their platforms allow.

## Goals

- The terminal fills the window. Chrome is thin and quiet.
- Desktop and web are the same layout. Android follows the same ideas in a phone shape.
- Every existing feature still works. Some move, none disappear.

## Non-goals and anti-goals

- No theme or skin changes. The skins in `crates/opnterm-skin/skins` are used as they are.
  The mockups use Nord, which is Sean's theme.
- Don't copy NetAmp wholesale. It was a source of ideas, nothing more.
- Pages other than page 1 (Dashboard, Host editor, Credentials, Settings, tools) are
  out of scope here.

## Approaches considered

1. Restyle in place: keep the current structure and only tighten spacing. This is cheap,
   but the host list still takes a fixed column, so the terminal stays narrow.
2. **Collapsible chrome (chosen).** Use a thin icon rail, a host drawer that tucks away
   while you're in a terminal, and thin title, tab and status bars. This is what frees
   the space.
3. Fully modal: hide all chrome and reach everything from a command palette. This hides
   too much for a tool with many features.

## Desktop and web

- **Title bar, 40px:**
  - On the left, a workspace picker ("Personal Workspace ▾").
  - In the centre, a connect box: "Connect to a host or user@host ⌘K".
  - On the right, the version.
- **Left icon rail, 52px:** Hosts, Dashboard, Discovery, Credentials, with Settings at the
  bottom.
- **Host drawer, 280px.** It opens from the rail's Hosts icon and closes when a terminal
  takes focus.
  - "This Mac" (the local shell) is pinned at the top, above the filter. Its label is
    "local shell · always here". It belongs to no workspace.
  - Host cards show the name and address on their own lines. The button row sits
    underneath, so long names get the full width.
  - Buttons appear on every host, but only the ones that apply to that host.
- **Workspace switcher.** Only one workspace is open at a time, so there is one unlock and
  no more stacked locked sections. The local workspace stays as a standalone item, so the
  app still works without a server. The dropdown lists the workspaces, then
  "+ New workspace" and "Manage…".
- **Tab row, 36px:** the tabs, a layout picker, the Snippets button, and the
  Shared keyboard button.
- **Status bar, 24px:** one line.
- **Splits.** Up to 4 panes.
  - Each pane is a card with 8px rounded corners, with a 6px gap on `bg.sidebar` between
    panes.
  - Each pane has a 24px header showing the host name and ×.
  - The focused pane has a 1px `accent` border and a `bg.panel` header.
- **Layout picker.** The user chooses the layout: Side by side, Stacked, Grid, or One big
  with the rest stacked.
- **Snippets panel.** It opens on the right. Its "Send to" options are This pane, Shared (n)
  and All. Shared means the panes in the shared keyboard group.
- **Shared keyboard** (issue #122).
  - The button only shows when 2 or more terminals are on screen.
  - With more than 2, each pane header gets a keyboard badge that toggles that pane in or
    out of the group.
  - While it's on, a reminder strip shows with a "Turn off" link.

## Host icon set (locked)

All icons are monochrome and use the theme's text colour. Left to right:

1. `>_` terminal
2. Folder: files / SFTP
3. tmux logo layout: a left pane, the right side split in two, and a filled status bar
   along the bottom
4. Pulse line in a box: metrics
5. Docker whale with 5/3/1 container rows
6. Toothed cog beside three lines: Services
7. Two opposing arrows: tunnels
8. ⋯ More. It opens Edit, Duplicate, Move to workspace, New host, Rename, Delete and
   Export.

The exact SVGs are on the HostButtons and ServicesOptions artboards.

## Android, modelled on Termix

- Host list: the same cards and icons as the desktop, sized for fingers. The header names
  the open workspace.
- The terminal has no title bar and fills the screen.
- **Session bar** above the keys. From left to right:
  - Open sessions list, with Close all
  - Back
  - Session tabs with ×
  - Show/hide keyboard, which keeps the key row visible when the keyboard is hidden
  - `+`
- **Paged key row.** Tapping the label on the left cycles the page. Each page scrolls
  sideways.
  - Main: Fill sudo (only on hosts with a sudo password saved), Esc, Tab, Ctrl, Alt, arrows,
    `| ~ / - $`, Paste, Find, `{ }`
  - Nav: Home, End, PgUp, PgDn, Ins, Del, F1–F12
  - Symbols: brackets and punctuation
  - Ctrl: `^C ^D ^Z ^L ^R ^A ^E ^W ^U ^K`
  - tmux: Prefix, windows, splits, pane moves, Zoom, Kill pane, Copy mode, Paste buffer,
    Detach
- **The `+` panel** replaces the soft keyboard and has three tabs:
  - Keyboard: every key group as a grid. Users can change it in Settings › Keyboard.
  - Snippets: search, with "Send to" set to This session or All open.
  - History: a searchable list with Clear.

## Left to the builder

- Animation and timing for the drawer.
- The exact breakpoint where the web UI switches to the phone layout.
- Key-row storage format for customisation.

## Related but separate

The sudo password set on a folder in the web UI doesn't reach the hosts in that folder.
That bug is reported separately.
