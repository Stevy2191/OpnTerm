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
    if (!style) {
      return;
    }
    const buf = term.buffer.active;
    if (buf.type !== 'normal') {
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
    // The terminal is gone: its page-side callback is dropped with it, and
    // writes still queued in xterm.js call `written` after dispose.
    stop() { style = null; },
    written() { pass(); },
    // Every line again (a profile was detected, or the colours changed).
    all() {
      if (!style) {
        return;
      }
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

const PAGE_KEYS = ['KeyK', 'KeyD', 'KeyE', 'BracketLeft', 'BracketRight', 'Digit0', 'Comma', 'KeyB', 'KeyL'];

const MAC = /Mac|iPhone|iPad/.test(navigator.userAgentData?.platform || navigator.platform || navigator.userAgent);

// The clipboard (#92). It is an HTTPS feature: browsers give the
// clipboard API only to secure pages (https://, or localhost).
//
// - Copy: Ctrl+Shift+C or Ctrl+Insert (Cmd+C on a Mac), and the menu.
// - Paste: Ctrl+V, Ctrl+Shift+V or Shift+Insert (Cmd+V on a Mac) are left to the
//   browser, whose paste event xterm.js takes in: no permission is asked.
//   Only when no paste event follows (a browser that has no such key) is
//   the clipboard read instead, once. The menu's Paste reads it too.
// - Ctrl+C goes to the host, as in any terminal. So does Ctrl+V on a Mac;
//   elsewhere Ctrl+V pastes, so a program no longer gets a literal ^V.
// - A failure says why, rather than doing nothing.
const COPY_KEYS = MAC ? 'Cmd+C' : 'Ctrl+Shift+C';
const PASTE_KEYS = MAC ? 'Cmd+V' : 'Ctrl+V';
const NEEDS_HTTPS = 'Copy and paste need the page on https:// (browsers only give the clipboard to secure pages).';

// One short message over the terminal, gone after a few seconds.
function notice(el, text) {
  let n = el.__notice;
  if (!n) {
    n = document.createElement('div');
    n.className = 'term-notice';
    n.setAttribute('role', 'status');
    el.__notice = n;
  }
  n.textContent = text;
  const r = el.getBoundingClientRect();
  n.style.left = (r.left + r.width / 2) + 'px';
  n.style.top = (r.bottom - 12) + 'px';
  if (!n.isConnected) {
    document.body.appendChild(n);
  }
  clearTimeout(n.__timer);
  n.__timer = setTimeout(() => n.remove(), 5000);
}

// Why the clipboard refused, in plain words.
function clipboardWhy(e, what) {
  if (!globalThis.isSecureContext) {
    return NEEDS_HTTPS;
  }
  if (e && e.name === 'NotAllowedError') {
    return what === 'paste'
      ? 'The browser did not allow reading the clipboard. Use ' + PASTE_KEYS + ' instead, or allow clipboard access for this site.'
      : 'The browser did not allow copying. Try ' + COPY_KEYS + ' again with the terminal focused.';
  }
  return what === 'paste'
    ? 'This browser can’t read the clipboard from a menu. Use ' + PASTE_KEYS + ' instead.'
    : 'This browser can’t copy to the clipboard here.';
}

// Images pasted or dropped on the terminal (#94): handed to the page,
// which copies them to the host and types their paths. Only when the
// clipboard holds no text: a text paste is unchanged.
const IMAGE_TYPES = ['image/png', 'image/jpeg', 'image/gif', 'image/webp'];

function imageFiles(list) {
  return Array.from(list || []).filter((f) => IMAGE_TYPES.includes(f.type)
    || /\.(png|jpe?g|gif|webp)$/i.test(f.name || ''));
}

// [{ type, name, bytes: Uint8Array }] from Files or Blobs.
function readImages(files) {
  return Promise.all(files.map((f) => f.arrayBuffer().then((b) => ({
    type: f.type || '',
    name: f.name || '',
    bytes: new Uint8Array(b),
  }))));
}

function images(el, clip) {
  // The paste event, before xterm.js takes it (capture, on its parent).
  el.addEventListener('paste', (ev) => {
    const data = ev.clipboardData;
    if (!clip.onImages || !data || data.getData('text/plain')) {
      return;
    }
    const files = imageFiles(Array.from(data.items || [])
      .filter((i) => i.kind === 'file')
      .map((i) => i.getAsFile())
      .filter(Boolean));
    if (files.length === 0) {
      return;
    }
    ev.preventDefault();
    ev.stopImmediatePropagation();
    readImages(files).then((list) => clip.onImages(list));
  }, true);
  const hasFiles = (ev) => clip.onImages && Array.from(ev.dataTransfer?.types || []).includes('Files');
  el.addEventListener('dragover', (ev) => {
    if (hasFiles(ev)) {
      ev.preventDefault();
      ev.dataTransfer.dropEffect = 'copy';
    }
  });
  el.addEventListener('drop', (ev) => {
    if (!hasFiles(ev)) {
      return;
    }
    ev.preventDefault();
    ev.stopPropagation();
    const files = imageFiles(ev.dataTransfer.files);
    if (files.length === 0) {
      notice(el, 'Only images can be dropped on a terminal (PNG, JPEG, GIF or WebP).');
      return;
    }
    readImages(files).then((list) => clip.onImages(list));
  });
}

// A program's copy (OSC 52: Claude Code, tmux, vim). Write-only: a query
// ("?") is ignored and the clipboard is never read back to the program.
const OSC52_MAX = 1024 * 1024; // decoded bytes

function execCopy(text) {
  const t = document.createElement('textarea');
  t.value = text;
  t.style.cssText = 'position:fixed;opacity:0;left:-1000px';
  document.body.appendChild(t);
  t.select();
  let ok = false;
  try { ok = document.execCommand('copy'); } catch (_) { /* refused */ }
  t.remove();
  return ok;
}

// The browser refused the write (no user gesture, or not https): keep the
// text and let a click on the note write it.
function offerCopy(el, term, text) {
  notice(el, 'A program copied text. ');
  const n = el.__notice;
  const b = document.createElement('button');
  b.type = 'button';
  b.className = 'term-notice-copy';
  b.textContent = 'Copy';
  b.addEventListener('click', () => {
    const done = () => { notice(el, 'Copied.'); term.focus(); };
    const fail = () => (execCopy(text) ? done() : notice(el, clipboardWhy(null, 'copy')));
    if (navigator.clipboard?.writeText) {
      navigator.clipboard.writeText(text).then(done, fail);
    } else {
      fail();
    }
  });
  n.appendChild(b);
  n.classList.add('term-notice-action');
  clearTimeout(n.__timer);
  n.__timer = setTimeout(() => n.remove(), 15000);
}

function osc52(term, el) {
  term.parser.registerOscHandler(52, (data) => {
    const i = data.indexOf(';');
    const b64 = i < 0 ? '' : data.slice(i + 1).trim();
    if (b64 === '' || b64 === '?') {
      return true; // a query or a clear: never answered, never acted on
    }
    if (b64.length > OSC52_MAX * 4 / 3 + 8) {
      notice(el, 'A program tried to copy more than 1 MiB; ignored.');
      return true;
    }
    let text;
    try {
      const bin = atob(b64);
      text = new TextDecoder().decode(Uint8Array.from(bin, (c) => c.charCodeAt(0)));
    } catch (_) {
      return true; // not base64
    }
    if (text.length === 0 || text.length > OSC52_MAX) {
      return true;
    }
    if (!navigator.clipboard?.writeText) {
      offerCopy(el, term, text);
      return true;
    }
    navigator.clipboard.writeText(text).then(
      () => notice(el, 'Copied.'),
      () => offerCopy(el, term, text),
    );
    return true;
  });
}

function clipboard(term, el) {
  let warned = false;
  const copy = () => {
    const s = term.getSelection();
    if (!s) {
      return;
    }
    if (!navigator.clipboard?.writeText) {
      notice(el, clipboardWhy(null, 'copy'));
      return;
    }
    navigator.clipboard.writeText(s).then(
      () => notice(el, 'Copied.'),
      (e) => notice(el, clipboardWhy(e, 'copy')),
    );
  };
  // The menu's Paste: the clipboard API (it may ask for permission). An
  // image with no text in the clipboard is pasted as an image.
  const read = () => {
    if (api.onImages && navigator.clipboard?.read) {
      navigator.clipboard.read().then((items) => {
        const text = items.some((i) => i.types.includes('text/plain'));
        const kinds = items.flatMap((i) => i.types.filter((t) => IMAGE_TYPES.includes(t)).map((t) => [i, t]));
        if (text || kinds.length === 0) {
          return readText();
        }
        return Promise.all(kinds.map(([i, t]) => i.getType(t)))
          .then((blobs) => readImages(blobs))
          .then((list) => api.onImages(list));
      }, () => readText());
      return;
    }
    readText();
  };
  const readText = () => {
    if (!navigator.clipboard?.readText) {
      notice(el, clipboardWhy(null, 'paste'));
      return;
    }
    navigator.clipboard.readText().then(
      (t) => { if (t) { term.paste(t); } term.focus(); },
      (e) => notice(el, clipboardWhy(e, 'paste')),
    );
  };
  // A paste key: the browser's paste event normally follows straight away.
  let waiting = null;
  el.addEventListener('paste', () => {
    clearTimeout(waiting);
    waiting = null;
  }, true);
  const pasteKey = () => {
    clearTimeout(waiting);
    waiting = setTimeout(() => {
      waiting = null;
      if (globalThis.isSecureContext && navigator.clipboard?.readText) {
        read();
      } else if (!warned) {
        warned = true;
        notice(el, NEEDS_HTTPS);
      }
    }, 250);
  };
  const api = { copy, read, pasteKey, onImages: null };
  return api;
}

function keys(term, clip) {
  term.attachCustomKeyEventHandler((e) => {
    // The page's shortcuts (app.rs) are not typed into the terminal.
    if ((e.ctrlKey || e.metaKey) && e.altKey && !e.shiftKey && e.code === 'KeyS') {
      return false;
    }
    if ((e.ctrlKey || e.metaKey) && e.shiftKey && !e.altKey && PAGE_KEYS.includes(e.code)) {
      return false;
    }
    if (e.altKey) {
      return true;
    }
    const mod = MAC ? e.metaKey && !e.ctrlKey && !e.shiftKey : e.ctrlKey && e.shiftKey && !e.metaKey;
    const isCopy = (mod && e.code === 'KeyC') || (e.ctrlKey && !e.shiftKey && !e.metaKey && e.code === 'Insert');
    const plainCtrlV = !MAC && e.ctrlKey && !e.shiftKey && !e.metaKey && e.code === 'KeyV';
    const isPaste = (mod && e.code === 'KeyV') || plainCtrlV || (e.shiftKey && !e.ctrlKey && !e.metaKey && e.code === 'Insert');
    if (isCopy) {
      // Cmd+C with nothing selected: nothing to do, as in Terminal.
      if (e.type === 'keydown') {
        // Not the browser's own use of the key (DevTools' picker in Chrome).
        e.preventDefault();
        clip.copy();
      }
      return false;
    }
    if (isPaste) {
      // The browser pastes (its paste event reaches xterm.js); not typed.
      if (e.type === 'keydown') {
        clip.pasteKey();
      }
      return false;
    }
    return true;
  });
}

// Right-click: Copy, Paste and Select all. A program that takes the mouse
// (htop, vim with the mouse on) gets the click unless Shift is held.
function contextMenu(term, el, clip) {
  let open = null;
  const close = () => {
    if (open) {
      open.forEach((n) => n.remove());
      open = null;
    }
  };
  el.addEventListener('contextmenu', (e) => {
    if (term.modes.mouseTrackingMode !== 'none' && !e.shiftKey) {
      return;
    }
    e.preventDefault();
    e.stopPropagation();
    close();
    const backdrop = document.createElement('div');
    backdrop.className = 'menu-backdrop';
    backdrop.addEventListener('click', close);
    backdrop.addEventListener('contextmenu', (ev) => { ev.preventDefault(); close(); });
    const menu = document.createElement('div');
    menu.className = 'menu term-menu';
    menu.setAttribute('role', 'menu');
    const item = (label, keyText, act, enabled) => {
      const b = document.createElement('button');
      b.type = 'button';
      b.className = 'menu-item';
      b.setAttribute('role', 'menuitem');
      b.disabled = !enabled;
      const l = document.createElement('span');
      l.textContent = label;
      b.appendChild(l);
      if (keyText) {
        const k = document.createElement('span');
        k.className = 'menu-key';
        k.textContent = keyText;
        b.appendChild(k);
      }
      // Before the backdrop goes: a click is the user activation the
      // clipboard API wants.
      b.addEventListener('click', () => { act(); close(); term.focus(); });
      menu.appendChild(b);
    };
    item('Copy', COPY_KEYS, clip.copy, term.hasSelection());
    item('Paste', PASTE_KEYS, clip.read, true);
    const line = document.createElement('div');
    line.className = 'menu-line';
    line.setAttribute('role', 'separator');
    menu.appendChild(line);
    item('Select all', null, () => term.selectAll(), true);
    const hint = document.createElement('div');
    hint.className = 'menu-hint';
    hint.textContent = 'Hold Shift (Option on a Mac) to select text while a program uses the mouse.';
    menu.appendChild(hint);
    document.body.append(backdrop, menu);
    const w = menu.offsetWidth;
    const h = menu.offsetHeight;
    menu.style.left = Math.max(4, Math.min(e.clientX, innerWidth - w - 4)) + 'px';
    menu.style.top = Math.max(4, Math.min(e.clientY, innerHeight - h - 4)) + 'px';
    open = [backdrop, menu];
    menu.querySelector('button:not([disabled])')?.focus();
    menu.addEventListener('keydown', (ev) => {
      if (ev.key === 'Escape') { close(); term.focus(); }
    });
  });
  return close;
}

// A line's height in font sizes, as in the apps (TERMINAL_LINE_HEIGHT).
const LINE_HEIGHT = 1.65;

// xterm.js multiplies `lineHeight` with the font's own height, which is
// more than its size: the factor that makes lines as high as the apps'.
function evenLines(term) {
  const own = term._core?._charSizeService?.height;
  if (!own) { return; }
  const dpr = window.devicePixelRatio || 1;
  const want = Math.round(term.options.fontSize * LINE_HEIGHT);
  // Its rounding: the character's height up, the line's down.
  const factor = Math.max(1, (Math.round(want * dpr) + 0.01) / Math.ceil(own * dpr));
  if (Math.abs(factor - term.options.lineHeight) > 0.0001) {
    term.options.lineHeight = factor;
  }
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
      lineHeight: 1.25,
      scrollback: (theme && theme.scrollback) || 5000,
      theme: xtermTheme(theme),
      // Decorations (highlighting) are proposed API.
      allowProposedApi: true,
      // Option-drag selects on a Mac while a program uses the mouse.
      macOptionClickForcesSelection: true,
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(el);
    // Measured again for another font, size or zoom.
    term._core?._charSizeService?.onCharSizeChange?.(() => evenLines(term));
    evenLines(term);
    const clip = clipboard(term, el);
    osc52(term, el);
    images(el, clip);
    keys(term, clip);
    const closeMenu = contextMenu(term, el, clip);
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
    // The skin's mono font (the apps' JetBrains Mono),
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
    let onWritten = null;
    return {
      write(bytes) { term.write(bytes, () => { hl.written(); onWritten?.(); }); },
      // `fn()` after each write is on the screen (a busy computer takes a
      // while); not after dispose, when queued writes still come through.
      setWrittenHandler(fn) { onWritten = fn; },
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
      // The text of the line the cursor is on (the prompt, #17).
      cursorLine() {
        const b = term.buffer.active;
        const line = b.getLine(b.baseY + b.cursorY);
        return line ? line.translateToString(true) : "";
      },
      // The cursor's logical line for the command history (#105): the text
      // before the cursor and the whole line (wrapped rows joined, trailing
      // spaces dropped).
      cmdLine() {
        const b = term.buffer.active;
        const y = b.baseY + b.cursorY;
        let start = y;
        while (start > 0 && b.getLine(start)?.isWrapped) { start--; }
        let end = y;
        while (b.getLine(end + 1)?.isWrapped) { end++; }
        let before = '';
        let whole = '';
        for (let r = start; r <= end; r++) {
          const l = b.getLine(r);
          if (!l) { continue; }
          whole += l.translateToString(false);
          if (r < y) { before += l.translateToString(false); }
          if (r === y) { before += l.translateToString(false, 0, b.cursorX); }
        }
        return [before, whole.replace(/\s+$/, '')];
      },
      // A full-screen program (vim, less) is on the alternate screen.
      isAlt() { return term.buffer.active.type === 'alternate'; },
      // fn([{ type, name, bytes }]) for pasted or dropped images; null: off.
      setImageHandler(fn) { clip.onImages = fn; },
      notice(text) { notice(el, text); },
      fit() { if (el.offsetParent !== null) { fit.fit(); } },
      focus() { term.focus(); },
      cols() { return term.cols; },
      rows() { return term.rows; },
      dispose() { onWritten = null; hl.stop(); closeMenu(); el.__notice?.remove(); observer.disconnect(); term.dispose(); },
    };
  },
};
