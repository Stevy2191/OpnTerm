// SPDX-License-Identifier: GPL-3.0-or-later
// The terminal widget (xterm.js), as the app (Rust) uses it: one call to
// open a terminal in an element, and a handle to write to it.
import './csp-shim.js';
import { Terminal } from './vendor/xterm.mjs?v=__V__';
import { FitAddon } from './vendor/addon-fit.mjs?v=__V__';

const encoder = new TextEncoder();

// The skin's colours (from the app) as xterm.js wants them.
function xtermTheme(t) {
  if (!t) {
    return { background: '#101318', foreground: '#e6e9ef', cursor: '#e6e9ef' };
  }
  const names = ['black', 'red', 'green', 'yellow', 'blue', 'magenta', 'cyan', 'white'];
  const theme = {
    background: t.background, foreground: t.foreground, cursor: t.cursor,
    cursorAccent: t.background, selectionBackground: t.selection,
  };
  names.forEach((n, i) => {
    theme[n] = t.ansi[i];
    theme['bright' + n[0].toUpperCase() + n.slice(1)] = t.ansi[i + 8];
  });
  return theme;
}

function utf8len(s) {
  let n = 0;
  for (const ch of s) {
    const c = ch.codePointAt(0);
    n += c < 0x80 ? 1 : c < 0x800 ? 2 : c < 0x10000 ? 3 : 4;
  }
  return n;
}

const hex = (c) => '#' + c.toString(16).padStart(6, '0');

// Output highlighting: the app styles each line's text (byte ranges and
// colours); they are drawn as decorations, so the text itself, copies and
// logs never change. Only the normal buffer is highlighted (full-screen
// programs like vim draw their own colours).
function highlighter(term) {
  let style = null; // (row, text) => Float64Array [start, end, fg, bg, ...]
  // row -> { marker, decos }. Rows move when the scrollback drops its
  // oldest lines; markers follow them, so the map is rebuilt from them.
  let painted = new Map();
  let newest = null; // the last entry made, to notice that rows moved
  let from = null; // a marker on the first row to look at next pass

  function rekey() {
    const m = new Map();
    for (const e of painted.values()) {
      if (!e.marker.isDisposed) {
        m.set(e.marker.line, e);
      }
    }
    painted = m;
  }

  function clear(row) {
    const e = painted.get(row);
    if (e) {
      e.marker.dispose();
      painted.delete(row);
    }
  }

  function paint(row) {
    const buf = term.buffer.active;
    clear(row);
    const line = buf.getLine(row);
    if (!line) {
      return;
    }
    let text = '';
    const colAt = [];
    let bytes = 0;
    for (let x = 0; x < line.length; x++) {
      const cell = line.getCell(x);
      if (!cell || cell.getWidth() === 0) {
        continue;
      }
      const ch = cell.getChars() || ' ';
      const n = utf8len(ch);
      for (let i = 0; i < n; i++) {
        colAt[bytes + i] = x;
      }
      bytes += n;
      text += ch;
    }
    colAt[bytes] = line.length;
    const spans = style(row, text.replace(/\s+$/, ''));
    if (!spans || spans.length === 0) {
      return;
    }
    const marker = term.registerMarker(row - (buf.baseY + buf.cursorY));
    if (!marker) {
      return;
    }
    const decos = [];
    for (let i = 0; i + 3 < spans.length; i += 4) {
      const x0 = colAt[spans[i]];
      const x1 = colAt[spans[i + 1]] ?? line.length;
      if (x0 === undefined || x1 <= x0) {
        continue;
      }
      const opts = { marker, x: x0, width: x1 - x0, layer: 'top' };
      if (spans[i + 2] >= 0) {
        opts.foregroundColor = hex(spans[i + 2]);
      }
      if (spans[i + 3] >= 0) {
        opts.backgroundColor = hex(spans[i + 3]);
      }
      const d = term.registerDecoration(opts);
      if (d) {
        decos.push(d);
      }
    }
    // Disposing the marker disposes its decorations.
    const entry = { marker, decos };
    painted.set(row, entry);
    newest = { row, entry };
  }

  function pass() {
    const buf = term.buffer.active;
    if (!style || buf.type !== 'normal') {
      return;
    }
    if (newest && !newest.entry.marker.isDisposed && newest.entry.marker.line !== newest.row) {
      rekey();
    }
    const last = buf.baseY + buf.cursorY;
    let start = from && !from.isDisposed ? from.line : 0;
    if (start < 0 || start > last) {
      start = last;
    }
    for (let row = start; row <= last; row++) {
      paint(row);
    }
    if (from) {
      from.dispose();
    }
    from = term.registerMarker(0);
  }

  return {
    set(fn) { style = fn; },
    written() { pass(); },
    // Every line again (a profile was detected, or the colours changed).
    all() {
      for (const e of painted.values()) {
        e.marker.dispose();
      }
      painted = new Map();
      newest = null;
      if (from) {
        from.dispose();
        from = null;
      }
      pass();
    },
  };
}

// Ctrl+Shift+C copies the selection, Ctrl+Shift+V pastes (Ctrl+C and
// Ctrl+V go to the host, as in a terminal).
const PAGE_KEYS = ['KeyK', 'KeyD', 'KeyE', 'BracketLeft', 'BracketRight', 'Digit0', 'Comma', 'KeyB', 'KeyL'];

function keys(term) {
  term.attachCustomKeyEventHandler((e) => {
    // The page's shortcuts (app.rs) are not typed into the terminal.
    if ((e.ctrlKey || e.metaKey) && e.altKey && !e.shiftKey && e.code === 'KeyS') {
      return false;
    }
    if ((e.ctrlKey || e.metaKey) && e.shiftKey && !e.altKey && PAGE_KEYS.includes(e.code)) {
      return false;
    }
    if (e.type !== 'keydown' || !e.ctrlKey || !e.shiftKey) {
      return true;
    }
    const k = e.key.toLowerCase();
    if (k === 'c') {
      const s = term.getSelection();
      if (s) {
        navigator.clipboard.writeText(s).catch(() => {});
      }
      return false;
    }
    if (k === 'v') {
      navigator.clipboard.readText().then((t) => term.paste(t)).catch(() => {});
      return false;
    }
    return true;
  });
}

const FALLBACK_FONTS = 'ui-monospace, "SFMono-Regular", Menlo, Consolas, "Liberation Mono", monospace';

globalThis.opntermTerm = {
  // onData(Uint8Array): keystrokes and pastes; onResize(cols, rows).
  // theme: the skin's colours (or null).
  open(el, onData, onResize, theme) {
    const term = new Terminal({
      cursorBlink: !theme || theme.cursorBlink !== false,
      cursorStyle: (theme && theme.cursorStyle) || 'block',
      fontFamily: FALLBACK_FONTS,
      fontSize: (theme && theme.fontSize) || 13,
      lineHeight: 1.65,
      scrollback: (theme && theme.scrollback) || 5000,
      theme: xtermTheme(theme),
      // Decorations (highlighting) are proposed API.
      allowProposedApi: true,
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(el);
    keys(term);
    const hl = highlighter(term);
    term.onData((s) => onData(encoder.encode(s)));
    // Some mouse reports are raw bytes.
    term.onBinary((s) => onData(Uint8Array.from(s, (c) => c.charCodeAt(0) & 0xff)));
    term.onResize(({ cols, rows }) => onResize(cols, rows));
    const observer = new ResizeObserver(() => {
      if (el.offsetParent !== null) {
        fit.fit();
      }
    });
    observer.observe(el);
    fit.fit();
    // The skin's mono font (the apps' JetBrains Mono, or Courier Prime),
    // once the browser has it: xterm.js measures its cells when the font
    // changes, so it starts with the fallback.
    let font = null;
    const useFont = (name) => {
      name = name || 'JetBrains Mono';
      if (name === font) { return; }
      font = name;
      // "system": the browser's own monospace, nothing to load.
      if (name === 'system') {
        term.options.fontFamily = FALLBACK_FONTS;
        if (el.offsetParent !== null) { fit.fit(); }
        return;
      }
      document.fonts.load('13px "' + name + '"').then(() => {
        if (font !== name) { return; }
        term.options.fontFamily = '"' + name + '", ' + FALLBACK_FONTS;
        if (el.offsetParent !== null) {
          fit.fit();
        }
      }).catch(() => {});
    };
    useFont(theme && theme.font);
    return {
      write(bytes) { term.write(bytes, () => hl.written()); },
      setTheme(t) {
        term.options.theme = xtermTheme(t);
        useFont(t && t.font);
        if (t && t.fontSize && t.fontSize !== term.options.fontSize) {
          term.options.fontSize = t.fontSize;
          if (el.offsetParent !== null) { fit.fit(); }
        }
        if (t && t.scrollback && t.scrollback !== term.options.scrollback) {
          term.options.scrollback = t.scrollback;
        }
        if (t && t.cursorStyle && t.cursorStyle !== term.options.cursorStyle) {
          term.options.cursorStyle = t.cursorStyle;
        }
        if (t && typeof t.cursorBlink === 'boolean' && t.cursorBlink !== term.options.cursorBlink) {
          term.options.cursorBlink = t.cursorBlink;
        }
      },
      // fn(row, text) -> Float64Array of [start, end, fg, bg] (bytes, colours or -1).
      setHighlighter(fn) { hl.set(fn); hl.all(); },
      rehighlight() { hl.all(); },
      appCursor() { return term.modes.applicationCursorKeysMode; },
      fit() { if (el.offsetParent !== null) { fit.fit(); } },
      focus() { term.focus(); },
      cols() { return term.cols; },
      rows() { return term.rows; },
      dispose() { observer.disconnect(); term.dispose(); },
    };
  },
};
