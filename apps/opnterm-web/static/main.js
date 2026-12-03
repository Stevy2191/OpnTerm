// SPDX-License-Identifier: GPL-3.0-or-later
// Loads the app (no inline script, so the page's CSP can forbid them).
import './term.js';
import './passkey.js';
import init from './pkg/opnterm-web.js';
await init();
