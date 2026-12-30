// SPDX-License-Identifier: GPL-3.0-or-later
// Loads the app (no inline script, so the page's CSP can forbid them).
// `__V__` becomes the build's own version (build.sh): a proxy or browser
// that caches scripts never mixes files from two builds.
import './term.js?v=__V__';
import './passkey.js?v=__V__';
import './tear.js?v=__V__';
import init from './pkg/opnterm-web.js?v=__V__';
await init({ module_or_path: new URL('./pkg/opnterm-web_bg.wasm?v=__V__', import.meta.url) });
