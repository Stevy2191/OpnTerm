// SPDX-License-Identifier: GPL-3.0-or-later
// Real blood, the Cursed skin's sign-in animation, as the desktop app plays
// it (crates/opnterm-ui/src/unlock_anim/real_blood.rs; keep the two alike):
// the page darkens and a heartbeat runs, drips run down from a pool at the
// top, a sheet floods down over everything, then it drains off the bottom,
// uncovering the app and leaving streaks that fade. The app underneath is
// ready before it starts. A click or a key ends it at once.

const DURATION = 3400;
const FLOOD = 1250;
const DRAIN = 2150;
/** The mock-up's timings, sped up to fit the 3.5 s limit. */
const PACE = 0.8;
const SEED = 78.233;

// The Cursed skin's colours.
const BLOOD = 0xc41e2a;
const BLOOD_DARK = 0x6a060e;
const CLOT = 0x2a0004;
const GLOSS = 0xffe0e0;
const NIGHT = 0x070304;
const PANEL = 0x140a0c;
const BORDER = 0x3a1418;
const TEXT = 0xe8dccb;
const MUTED = 0xa8908a;

const clamp = (v) => Math.min(1, Math.max(0, v));
const lerp = (a, b, t) => a + (b - a) * t;
const hex = (c, a = 1) => `rgba(${c >> 16},${(c >> 8) & 255},${c & 255},${clamp(a)})`;
/** The mock-up's repeatable "random" numbers: 0..m for index `i`. */
const rnd = (i, m) => {
  const v = Math.sin(i * SEED) * 43758.547;
  return (v - Math.floor(v)) * m;
};

/** A CSS cubic-bezier(x1, y1, x2, y2) timing curve. */
function bezier(x1, y1, x2, y2) {
  const at = (a, b, s) => 3 * (1 - s) ** 2 * s * a + 3 * (1 - s) * s * s * b + s ** 3;
  return (t) => {
    if (t <= 0 || t >= 1) return clamp(t);
    let lo = 0;
    let hi = 1;
    for (let n = 0; n < 22; n += 1) {
      const mid = (lo + hi) / 2;
      if (at(x1, x2, mid) < t) lo = mid; else hi = mid;
    }
    return at(y1, y2, (lo + hi) / 2);
  };
}
const easeIn = bezier(0.42, 0, 1, 1);
const easeOut = bezier(0, 0, 0.58, 1);
const pour = bezier(0.7, 0, 0.9, 0.55);
const fall = bezier(0.45, 0, 1, 1);
const slide = bezier(0.55, 0, 0.75, 0.45);

// The pool's wavy lower edge, right to left: control, control, end.
const POOL = [
  [1380, 14, 1370, 40, 1350, 40], [1330, 40, 1330, 16, 1250, 16],
  [1180, 16, 1170, 58, 1150, 58], [1130, 58, 1125, 18, 1010, 18],
  [900, 18, 890, 34, 870, 34], [850, 34, 845, 14, 700, 14],
  [560, 14, 550, 70, 528, 70], [506, 70, 500, 16, 380, 16],
  [280, 16, 270, 44, 250, 44], [230, 44, 225, 14, 120, 14],
  [60, 14, 55, 30, 40, 30], [25, 30, 20, 14, 0, 14],
];
const BEAT = [
  [0, 60], [330, 60], [345, 20], [360, 100], [375, 60], [680, 60], [695, 10], [710, 110],
  [725, 60], [1030, 60], [1045, 25], [1060, 95], [1075, 60], [1440, 60],
];

/** The red closing in from the edges, small: it is stretched to the page. */
function vignette(w, h, k) {
  const c = document.createElement('canvas');
  c.width = 96;
  c.height = 64;
  const g = c.getContext('2d');
  const img = g.createImageData(c.width, c.height);
  const curve = (d) => 1 / (1 + Math.exp((-1.7 * d) / (130 * k)));
  const inside = (p, size) => curve(p - 120 * k) * curve(size - 120 * k - p);
  for (let y = 0; y < c.height; y += 1) {
    for (let x = 0; x < c.width; x += 1) {
      const a = 1 - inside(((x + 0.5) / c.width) * w, w) * inside(((y + 0.5) / c.height) * h, h);
      img.data.set([0x28, 0, 4, a * 255], (y * c.width + x) * 4);
    }
  }
  g.putImageData(img, 0, 0);
  return c;
}

class Scene {
  constructor(g, w, h) {
    Object.assign(this, { g, w, h });
    // A narrow page keeps the drips apart: the rest falls beside it.
    this.sx = Math.max(w / 1440, 0.6);
    this.sy = h / 900;
    this.edges = vignette(w, h, Math.max(0.5, Math.min(w / 1440, this.sy)));
    const css = getComputedStyle(document.documentElement);
    this.ui = css.getPropertyValue('--ui') || 'serif';
    this.display = css.getPropertyValue('--display') || this.ui;
    this.drips = Array.from({ length: 24 }, (_, i) => ({
      x: (20 + i * 59 + rnd(i, 30)) * this.sx,
      w: Math.round(9 + rnd(i + 2, 18)),
      len: (90 + rnd(i + 5, 460)) * this.sy,
      dur: (900 + rnd(i + 7, 600)) * PACE,
      delay: rnd(i + 9, 350) * PACE,
    }));
  }

  /** How far through `len` ms from `start`, 0..1. */
  span(start, len) { return clamp((this.t - start) / len); }

  box(x, y, w, h, fill, r = 0) {
    if (w <= 0 || h <= 0) return;
    this.g.fillStyle = fill;
    this.g.beginPath();
    this.g.roundRect(x, y, w, h, Math.min(r, w / 2, h / 2));
    this.g.fill();
  }

  /** A gradient from (x0, y0) to (x1, y1). */
  grade(x0, y0, x1, y1, from, to, end = 1) {
    const s = this.g.createLinearGradient(x0, y0, x1, y1);
    s.addColorStop(0, from);
    s.addColorStop(end, to);
    return s;
  }

  /** A soft round blob. */
  blob(cx, cy, r, color, a, blur) {
    if (r <= 0 || a <= 0) return;
    const out = r + blur;
    const s = this.g.createRadialGradient(cx, cy, Math.max(0, r - blur), cx, cy, out);
    s.addColorStop(0, hex(color, a));
    s.addColorStop(0.5, hex(color, a / 2));
    s.addColorStop(1, hex(color, 0));
    this.g.fillStyle = s;
    this.g.fillRect(cx - out, cy - out, out * 2, out * 2);
  }

  /** The dark soft rim behind a column or a sheet: canvas blurs are slow. */
  rim(x, y, w, h, r, a, blur) {
    for (const d of [blur, blur / 2, 0]) this.box(x - d, y - d, w + 2 * d, h + 2 * d, hex(CLOT, a / 3), r + d);
  }

  draw(t) {
    this.t = t;
    this.g.clearRect(0, 0, this.w, this.h);
    if (t < DRAIN) this.fill(); else this.drain();
  }

  fill() {
    const { g, w, h, sy } = this;
    // The room darkens, red at the edges.
    const close = easeOut(this.span(0, 300));
    this.box(0, 0, w, h, hex(NIGHT, lerp(0.5, 0.9, close)));
    g.globalAlpha = 0.95 * easeIn(this.span(0, 1300 * PACE));
    g.drawImage(this.edges, 0, 0, w, h);
    g.globalAlpha = close;
    this.card();
    g.globalAlpha = 1;
    this.heartbeat(h * 0.62);
    this.pool();
    for (const d of this.drips) {
      const k = this.span(d.delay, d.dur);
      if (k <= 0) continue;
      const len = d.len * pour(k);
      this.column(d.x, d.w, len);
      this.bulb(d.x + d.w / 2, len, d.w * 0.72);
    }
    // Heavy drops fall from some of them.
    for (let k = 1; k < 24; k += 3) {
      const d = this.drips[k];
      const p = this.span((850 + rnd(k + 7, 600) + rnd(k + 9, 350)) * PACE, 750 * PACE);
      if (p <= 0 || p >= 1) continue;
      const r = d.w * 0.55;
      const tall = r * lerp(1, 1.4, p);
      const cx = d.x + d.w / 2;
      const cy = d.len + 1000 * sy * fall(p);
      this.box(cx - r, cy - tall, 2 * r, 2 * tall, hex(0x9a1420), r);
      this.blob(cx - r * 0.35, cy - tall * 0.4, r * 0.3, GLOSS, 0.5, r * 0.2);
    }
    // The flood: wide sheets pour down and cover everything.
    for (let i = 0; i < 19; i += 1) {
      const k = this.span(FLOOD + rnd(i + 27, 150) * PACE, (750 + rnd(i + 25, 200)) * PACE);
      if (k <= 0) continue;
      const sw = (120 + rnd(i + 21, 70)) * this.sx;
      this.sheet((-40 + i * 80) * this.sx, sw, (1000 + rnd(i + 23, 160)) * sy * pour(k));
    }
  }

  /** The whole sheet slides off the bottom. */
  drain() {
    const { w, h, sx, sy } = this;
    const top = 30 + 1180 * sy * slide(this.span(DRAIN, DURATION - DRAIN));
    this.rim(-40, top, w + 80, h + 300, 0, 0.8, 8);
    this.box(-40, top, w + 80, h + 300,
      this.grade(0, top, 0, top + h + 300, hex(0x9a1420), hex(BLOOD_DARK), 0.35));
    const step = 58 * Math.max(sx, 0.7);
    for (let i = 0; i * step < w + step; i += 1) {
      const r = 30 + rnd(i + 33, 22);
      const cy = top + rnd(i + 31, 16);
      this.box(i * step - r, cy - r, 2 * r, 2 * r, hex(0x9a1420), r);
      this.blob(i * step - r * 0.3, cy - r * 0.45, r * 0.35, GLOSS, 0.18, r * 0.25);
    }
    // Streaks left behind, fading.
    const fade = 1 - this.span(DRAIN + 350 * PACE, 1300 * PACE);
    for (let i = 0; i < 14; i += 1) {
      const sw = 12 + rnd(i + 41, 8);
      const len = (60 + rnd(i + 43, 240)) * sy;
      const x = (40 + i * 102 + rnd(i + 45, 40)) * sx;
      const red = hex(BLOOD, 0.75 * fade);
      this.box(x, -20, sw, len + 20, red, sw / 2);
      this.box(x + sw / 2 - sw * 0.7, len - 20 - sw * 0.7, sw * 1.4, sw * 1.4, red, sw);
      this.box(x + sw * 0.2, -20, sw * 0.22, len * 0.8, hex(GLOSS, 0.25 * fade), sw);
    }
  }

  /** A running column: a dark rim, a side-lit body and a glossy streak. */
  column(x, w, len) {
    this.rim(x - 1, -6, w + 2, len + 8, w / 2, 0.7, 3);
    this.box(x, -6, w, len + 6, this.grade(x, 0, x + w, 0, hex(0xb3141f), hex(0x5c040b)), w / 2);
    this.box(x + w * 0.2, -6, w * 0.22, (len + 6) * 0.92, hex(GLOSS, 0.3), w);
  }

  /** The round end of a drip, heavier than its column. */
  bulb(cx, cy, r) {
    this.blob(cx, cy + 1, r + 1, CLOT, 0.7, 3);
    this.box(cx - r, cy - r, 2 * r, 2 * r,
      this.grade(cx - r, cy - r, cx + r, cy + r, hex(0xb3141f), hex(0x9b131d)), r);
    this.blob(cx - r * 0.35, cy - r * 0.35, r * 0.28, GLOSS, 0.55, r * 0.2);
  }

  /** One sheet of the flood: a flat colour, so neighbours merge. */
  sheet(x, w, len) {
    const r = w * 0.55;
    this.rim(x - 2, len - 2 * r, w + 4, 2 * r + 6, r, 0.8, 6);
    this.box(x, -20, w, len + 20 - r, hex(0x8e0c16));
    this.box(x + w / 2 - r, len - 2 * r, 2 * r, 2 * r, hex(0x8e0c16), r);
    this.blob(x + w * 0.3, len - r * 1.2, r * 0.22, GLOSS, 0.35, r * 0.15);
    this.box(x + w * 0.25, -20, w * 0.06, len - r, hex(GLOSS, 0.06));
  }

  /** The pool along the top edge, sliding in first. */
  pool() {
    const { g, w, sx } = this;
    const y = -70 * (1 - easeOut(this.span(0, 300)));
    g.beginPath();
    g.moveTo(0, -80);
    g.lineTo(1440 * sx, -80);
    g.lineTo(1440 * sx, 14 + y);
    for (const [a, b, c, d, e, f] of POOL) g.bezierCurveTo(a * sx, b + y, c * sx, d + y, e * sx, f + y);
    g.closePath();
    g.fillStyle = this.grade(0, -80, 0, 70 + y, hex(BLOOD_DARK), hex(0x9a1420));
    g.fill();
    this.box(0, 4 + y, w, 3, hex(GLOSS, 0.12));
  }

  /** The heartbeat line, drawn across. */
  heartbeat(y) {
    const { g, sx } = this;
    const k = this.span(0, 1200 * PACE);
    const at = BEAT.map(([a, b]) => [a * sx, y + b - 60]);
    const long = at.map((p, i) => (i ? Math.hypot(p[0] - at[i - 1][0], p[1] - at[i - 1][1]) : 0));
    let left = long.reduce((a, b) => a + b) * k;
    let head = at[0];
    g.beginPath();
    g.moveTo(...head);
    for (let i = 1; i < at.length && left > 0; i += 1) {
      const part = Math.min(1, left / long[i]);
      head = [lerp(at[i - 1][0], at[i][0], part), lerp(at[i - 1][1], at[i][1], part)];
      g.lineTo(...head);
      left -= long[i];
    }
    g.strokeStyle = hex(BLOOD, 0.7);
    g.lineWidth = 2;
    g.stroke();
    if (k < 1) this.blob(head[0], head[1], 4, 0xff4a3d, 0.9, 6);
  }

  /** The desktop app's unlock card: dark stone, "It stirs…". */
  card() {
    const { g } = this;
    const w = Math.min(440, this.w - 32);
    const h = 236;
    const x = (this.w - w) / 2;
    const y = (this.h - h) / 2;
    const line = (left, top, wide, high, r) => {
      g.strokeStyle = hex(BORDER);
      g.lineWidth = 1;
      g.beginPath();
      g.roundRect(left + 0.5, top + 0.5, wide - 1, high - 1, r);
      g.stroke();
    };
    const say = (words, left, top, size, color, font, align = 'left') => {
      g.font = `${size}px ${font}`;
      g.textAlign = align;
      g.textBaseline = 'middle';
      g.fillStyle = hex(color);
      g.fillText(words, left, top + size * 0.7);
    };
    for (let d = 40; d > 0; d -= 5) this.box(x - d, y - d, w + 2 * d, h + 2 * d, hex(BLOOD, 0.022), d);
    this.box(x, y, w, h, this.grade(0, y, 0, y + h, hex(PANEL), hex(NIGHT)), 4);
    line(x, y, w, h, 4);
    say('Enter', x + 28, y + 26, 26, TEXT, this.display);
    say('Your heart quickens…', x + 28, y + 70, 14, MUTED, this.ui);
    this.box(x + 28, y + 110, w - 56, 34, hex(0x060203), 3);
    line(x + 28, y + 110, w - 56, 34, 3);
    this.box(x + 28, y + 166, w - 56, 38, hex(BLOOD, 0.9), 3);
    say('It stirs…', x + w / 2, y + 175, 15, 0xfff1e8, this.display, 'center');
  }
}

/** Plays it once over the page. `stopped()` ends it early. */
export function playBlood(stopped) {
  const over = document.createElement('canvas');
  over.className = 'signin-anim blood';
  over.setAttribute('aria-hidden', 'true');
  const g = over.getContext('2d');
  if (!g) return;
  document.body.append(over);
  let scene = null;
  const fit = () => {
    const dpr = Math.min(devicePixelRatio || 1, 2);
    over.width = Math.round(innerWidth * dpr);
    over.height = Math.round(innerHeight * dpr);
    g.scale(dpr, dpr);
    scene = new Scene(g, innerWidth, innerHeight);
  };
  const ended = new AbortController();
  const end = () => { ended.abort(); over.remove(); };
  const on = { capture: true, signal: ended.signal };
  addEventListener('resize', fit, on);
  // The click only ends it: nobody means to press what they cannot see.
  over.addEventListener('click', end, on);
  // The Enter that signed in may still be held down.
  addEventListener('keydown', (e) => { if (!e.repeat) end(); }, on);
  fit();
  const start = performance.now();
  const frame = (now) => {
    if (ended.signal.aborted) return;
    const t = Math.max(0, now - start);
    if (t >= DURATION || stopped()) { end(); return; }
    scene.draw(t);
    requestAnimationFrame(frame);
  };
  scene.draw(0);
  requestAnimationFrame(frame);
  // Frames stop in a hidden tab; the overlay must not wait there.
  setTimeout(end, DURATION + 200);
}
