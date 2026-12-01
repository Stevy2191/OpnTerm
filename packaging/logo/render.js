// SPDX-License-Identifier: GPL-3.0-or-later
// Renders an SVG to PNGs with Chromium (Playwright): node render.js <svg> <out-prefix> <size>...
const { chromium } = require('playwright');
const fs = require('fs');
(async () => {
  const [svgPath, prefix, ...sizes] = process.argv.slice(2);
  const svg = fs.readFileSync(svgPath, 'utf8');
  const b = await chromium.launch();
  for (const n of sizes.map(Number)) {
    const p = await b.newPage({ viewport: { width: n, height: n }, deviceScaleFactor: 1 });
    const html = `<html><body style="margin:0;background:transparent">${svg.replace('<svg ', `<svg style="display:block;width:${n}px;height:${n}px" `)}</body></html>`;
    await p.setContent(html);
    await p.screenshot({ path: `${prefix}${n}.png`, omitBackground: true, clip: { x: 0, y: 0, width: n, height: n } });
    await p.close();
  }
  await b.close();
})();
