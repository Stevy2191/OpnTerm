// SPDX-License-Identifier: GPL-3.0-or-later
// Lets the terminal (xterm.js) style itself under this page's CSP, which
// allows no inline styles (style-src 'self'): xterm.js writes its colours
// into <style> elements and style="" attributes, which that blocks. Styles
// set through the CSSOM are not inline styles, so both are routed there:
// a <style> element's text becomes a constructed stylesheet adopted by the
// document, and a style attribute is set as the element's style.cssText.
// The page never holds a real <style> element (the browser reports even an
// empty one as a violation): xterm.js gets a hidden stand-in that keeps
// its place in the tree and removes its sheet with it.
// The CSP stays as strict for scripts as before.

const createElement = Document.prototype.createElement;
Document.prototype.createElement = function (tag, options) {
  if (String(tag).toLowerCase() !== 'style') {
    return createElement.call(this, tag, options);
  }
  const el = createElement.call(this, 'opnterm-style');
  el.hidden = true;
  const doc = this;
  const sheet = new CSSStyleSheet();
  let text = '';
  const adopt = () => {
    if (!doc.adoptedStyleSheets.includes(sheet)) {
      doc.adoptedStyleSheets = [...doc.adoptedStyleSheets, sheet];
    }
  };
  Object.defineProperty(el, 'textContent', {
    get() { return text; },
    set(css) {
      text = String(css ?? '');
      sheet.replaceSync(text);
      adopt();
    },
  });
  const remove = el.remove;
  el.remove = function () {
    doc.adoptedStyleSheets = doc.adoptedStyleSheets.filter((s) => s !== sheet);
    remove.call(this);
  };
  return el;
};

const setAttribute = Element.prototype.setAttribute;
Element.prototype.setAttribute = function (name, value) {
  if (String(name).toLowerCase() === 'style' && this instanceof HTMLElement) {
    this.style.cssText = String(value);
    return;
  }
  setAttribute.call(this, name, value);
};
