# Edit remote files inside OpnTerm (#157)

Approved by the owner on 2026-12-24: the mockups as drawn, with sudo saving.

**Why.** Edit in the desktop's Files downloads the file and opens a Mac app. The owner wants
it to open in OpnTerm, as Termix does, beside the host's terminal.

**What.** Edit (or a double-click) opens the file in a tab of its own, which moves and splits
like any tab. Line numbers, syntax colours, find, undo and redo, and ⌘S (Ctrl+S) to save.
The bar shows the path, whether it is saved, Find, Save and a menu; the foot shows the
line and column, the language, the encoding, the line ends and the permissions.

**Rules.**
- Saving writes the file in place, so its owner, permissions, links and encoding stay. Line
  ends stay byte for byte, mixed ones included. A failed save never deletes the file.
- The host's version is compared before saving; changed there: Cancel, Load theirs, Save mine.
- Permission denied, on opening or saving: again as root, with the host's sudo password
  (`sudo -n` when none is saved). The bytes go through a new 0700 folder in /tmp, removed
  after. The bar says when sudo was used.
- Closing a tab with unsaved changes: Don't save, Cancel, Save. Quitting asks as well.
- Over 5 MB, not text, or a line over 20,000 characters: a question with Open in another app
  and Download.
- The old way stays, as **Open in another app**.

**Approaches.** (1) A text area of our own over a line buffer in `opnterm-core`, painting only
the lines in view: chosen; fast on long files and the buffer can serve Android later.
(2) Extending `TextField`: it shapes its whole text on every key press and has no undo.
(3) Zed's own editor crate: it brings its workspace, language and settings crates with it.

**Not now.** The same editor on the web page (it has a plain box) and on Android; find and
replace; word wrap.
