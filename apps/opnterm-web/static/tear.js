// SPDX-License-Identifier: GPL-3.0-or-later
// <op-tear>: the logo's torn edge beside the signed-out screens, drawn in
// moving text characters. The tear opens a little while a name is typed,
// shuts while a password field is in use or after a refusal
// (`data-refused`), and covers the page for a moment once someone gets in,
// over the app, which is already usable. It only looks at which field is
// used and how long a name is, never at what a password says. Decoration:
// it stands still for people who ask for less motion, and Settings' "Off"
// for the sign-in animation (`data-signin-anim` on the root) skips the end.
// A skin with its own animation (`data-unlock`, Cursed) ends with that one.
import { playBlood } from './blood.js?v=__V__';

const SHADES = ' .:-=+*#%@';
const TICK = 140;
const still = matchMedia('(prefers-reduced-motion: reduce)');
const off = () => document.documentElement.dataset.signinAnim === 'off';

class Tear extends HTMLElement {
  static observedAttributes = ['data-refused'];
  #edge = null;
  #frame = 0;
  #name = 0;
  #password = false;
  #refusedUntil = 0;
  #used = false;
  #timer = 0;
  #stop = null;
  #size = { cols: 0, rows: 0, side: 0, wide: true };

  connectedCallback() {
    this.setAttribute('aria-hidden', 'true');
    this.#stop = new AbortController();
    const on = { signal: this.#stop.signal, passive: true };
    const look = (e) => this.#look(e.target);
    document.addEventListener('focusin', look, on);
    document.addEventListener('input', look, on);
    document.addEventListener('focusout', (e) => { if (!e.relatedTarget) this.#look(null); }, on);
    for (const sign of ['pointerdown', 'keydown', 'click']) {
      document.addEventListener(sign, () => { this.#used = true; }, on);
    }
    still.addEventListener('change', () => this.#run(), on);
    const seen = new ResizeObserver(() => { this.#measure(); this.#draw(); });
    seen.observe(this);
    this.#stop.signal.addEventListener('abort', () => seen.disconnect());
    document.fonts?.ready.then(() => { if (this.isConnected) { this.#measure(); this.#draw(); } });
    this.#look(document.activeElement);
    this.#run();
  }

  disconnectedCallback() {
    clearInterval(this.#timer);
    this.#stop?.abort();
    // The page says whether someone got in only after this screen is gone.
    if (this.#used) setTimeout(() => this.#sweep());
  }

  attributeChangedCallback(_name, _old, now) {
    if (now !== null) this.#refusedUntil = Date.now() + 1200;
  }

  #run() {
    clearInterval(this.#timer);
    if (!still.matches) this.#timer = setInterval(() => { this.#frame += 1; this.#draw(); }, TICK);
    this.#draw();
  }

  #look(target) {
    const field = target instanceof HTMLInputElement ? target : null;
    // By autocomplete too: a shown password is a text field.
    this.#password = !!field && (field.type === 'password' || field.autocomplete.endsWith('-password'));
    if (field && !this.#password && field.type !== 'checkbox') this.#name = field.value.length;
    if (still.matches) this.#draw();
  }

  #measure() {
    const probe = document.createElement('span');
    probe.textContent = 'M'.repeat(50);
    this.replaceChildren(probe);
    const w = probe.getBoundingClientRect().width / 50 || 10;
    const h = parseFloat(getComputedStyle(this).lineHeight) || 20;
    const side = this.parentElement?.querySelector('.screen-side')?.clientWidth ?? 0;
    this.#size = {
      cols: Math.ceil(this.clientWidth / w),
      rows: Math.ceil(this.clientHeight / h),
      side: Math.ceil(side / w),
      wide: side < this.clientWidth * 0.8,
    };
  }

  /** The column the tear should be at. */
  #goal() {
    const { cols, side, wide } = this.#size;
    if (Date.now() < this.#refusedUntil && !still.matches) return cols + 1;
    if (this.#password) return cols - (wide ? 6 : 1);
    if (!wide) return cols - 4;
    return Math.max(side + 1, Math.round(cols * 0.6) - Math.min(this.#name, 24) * 0.4);
  }

  #draw(goal = this.#goal(), pace = 0.4) {
    if (!this.#size.cols) return;
    this.#edge ??= goal;
    this.#edge += (goal - this.#edge) * (still.matches ? 1 : pace);
    const { cols, rows, wide } = this.#size;
    const f = this.#frame;
    let out = '';
    for (let y = 0; y < rows; y += 1) {
      const p = y % 9;
      const tooth = (p < 5 ? p : 9 - p) * (wide ? 1.7 : 0.7) + ((y * 7) % 3) * (wide ? 1 : 0);
      const from = Math.max(0, Math.ceil(this.#edge + tooth));
      let line = ' '.repeat(Math.min(from, cols));
      const row = Math.sin(y * 0.33 - f * 0.05);
      for (let x = from; x < cols; x += 1) {
        if (x === from && from > 0) { line += '/'; continue; }
        const v = Math.sin(x * 0.21 + f * 0.07) + row + Math.sin((x + y) * 0.13 + f * 0.04);
        line += SHADES[Math.max(1, Math.min(9, Math.round((v + 3) * 1.5)))];
      }
      out += `${line}\n`;
    }
    this.textContent = out;
  }

  /** Someone got in: the tear runs over the whole page and fades. */
  #sweep() {
    if (still.matches || off()) return;
    if (!document.querySelector('.window.signed-in')) return;
    if (document.documentElement.dataset.unlock === 'real_blood') { playBlood(off); return; }
    const over = document.createElement('div');
    over.className = 'signin-anim';
    over.setAttribute('aria-hidden', 'true');
    const art = document.createElement('div');
    art.className = 'tear-art';
    over.append(art);
    document.body.append(over);
    const cover = this.#size.cols;
    let n = 0;
    const t = setInterval(() => {
      n += 1;
      this.#frame += 1;
      this.#draw(-12, 0.45);
      art.textContent = this.textContent;
      if (n === 8 || !cover) over.classList.add('gone');
      // "Off" may arrive with the account's settings, just after signing in.
      if (n >= 20 || off()) {
        clearInterval(t);
        over.remove();
      }
    }, 40);
    this.#draw(-12, 0.45);
    art.textContent = this.textContent;
  }
}

customElements.define('op-tear', Tear);
