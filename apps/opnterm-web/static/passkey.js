// SPDX-License-Identifier: GPL-3.0-or-later
// Passkeys, two kinds:
// - Unlock passkeys (W7): WebAuthn with the PRF extension. Used only for the
//   PRF output, which seals the keys this browser keeps (see
//   opnterm-web-core's passkey module); nothing is sent to the server, so
//   the challenges are random and the signatures are not checked.
// - Sign-in passkeys (#70): any passkey manager, no PRF. The server makes
//   the challenge and checks the signature (apps/opnterm-server's webauthn
//   module); the vault still needs the master password, unless this
//   browser has passkey unlock (#91): the vault keys, sealed under a part
//   the server hands out only with that passkey's answer, then sealed
//   again here under a key this browser keeps and can't export (below).

const random = (n) => crypto.getRandomValues(new Uint8Array(n));

// Errors the page explains: 'noprf' (the passkey cannot give a PRF
// output), 'noprf-saved' (the same found while setting one up: the passkey
// manager has saved it all the same), or the WebAuthn error's name
// ('NotAllowedError' when cancelled).
function fail(e) {
  throw (e && e.name) ? e.name : String(e);
}

async function ask(id, salt) {
  let cred;
  try {
    cred = await navigator.credentials.get({
      publicKey: {
        challenge: random(32),
        allowCredentials: [{ type: 'public-key', id }],
        userVerification: 'required',
        timeout: 120000,
        extensions: { prf: { eval: { first: salt } } },
      },
    });
  } catch (e) {
    fail(e);
  }
  const first = cred && cred.getClientExtensionResults().prf?.results?.first;
  if (!first) {
    fail('noprf');
  }
  return new Uint8Array(first);
}

// This browser's own key for passkey unlock (#91): AES-GCM, made here and
// kept in IndexedDB as a key that can't be exported, so a copy of the
// page's storage doesn't hold its bytes.
const DEVICE_DB = 'opnterm-device';
const DEVICE_STORE = 'keys';
const DEVICE_KEY = 'unlock';
const DEVICE_AAD = new TextEncoder().encode('OpnTerm device unlock v1');

function deviceStore(mode, f) {
  return new Promise((ok, no) => {
    const open = indexedDB.open(DEVICE_DB, 1);
    open.onupgradeneeded = () => open.result.createObjectStore(DEVICE_STORE);
    open.onerror = () => no(open.error);
    open.onsuccess = () => {
      const db = open.result;
      const tx = db.transaction(DEVICE_STORE, mode);
      const req = f(tx.objectStore(DEVICE_STORE));
      tx.oncomplete = () => { db.close(); ok(req.result); };
      tx.onerror = tx.onabort = () => { db.close(); no(tx.error); };
    };
  });
}

async function deviceKey(make) {
  let key = await deviceStore('readonly', (s) => s.get(DEVICE_KEY));
  if (!key && make) {
    key = await crypto.subtle.generateKey({ name: 'AES-GCM', length: 256 }, false, ['encrypt', 'decrypt']);
    await deviceStore('readwrite', (s) => s.put(key, DEVICE_KEY));
  }
  return key || null;
}

globalThis.opntermPasskey = {
  available() {
    return !!(globalThis.PublicKeyCredential && navigator.credentials && globalThis.isSecureContext);
  },

  // Whether the browser says it can give passkeys' PRF output: true, false,
  // or null when it does not say. A passkey manager in an extension (such
  // as Bitwarden) answers for itself later, so true is no promise.
  async prfSupport() {
    try {
      const caps = await globalThis.PublicKeyCredential?.getClientCapabilities?.();
      const v = caps?.['extension:prf'];
      return typeof v === 'boolean' ? v : null;
    } catch (e) {
      return null;
    }
  },

  // A new passkey for this site: { id: Uint8Array, prf: Uint8Array }.
  async create(userId, name, salt) {
    let cred;
    try {
      cred = await navigator.credentials.create({
        publicKey: {
          rp: { name: 'OpnTerm' },
          user: { id: userId, name, displayName: name },
          challenge: random(32),
          pubKeyCredParams: [
            { type: 'public-key', alg: -8 },
            { type: 'public-key', alg: -7 },
            { type: 'public-key', alg: -257 },
          ],
          authenticatorSelection: { residentKey: 'preferred', userVerification: 'required' },
          timeout: 120000,
          extensions: { prf: { eval: { first: salt } } },
        },
      });
    } catch (e) {
      fail(e);
    }
    const id = new Uint8Array(cred.rawId);
    const prf = cred.getClientExtensionResults().prf;
    // The passkey exists now, in the passkey manager, whatever happens next.
    if (!prf || prf.enabled === false) {
      fail('noprf-saved');
    }
    // Some passkeys give the output only when used: use it once now.
    const first = prf.results?.first;
    if (first) {
      return { id, prf: new Uint8Array(first) };
    }
    try {
      return { id, prf: await ask(id, salt) };
    } catch (e) {
      fail(e === 'noprf' ? 'noprf-saved' : e);
    }
  },

  // The PRF output of the passkey with this id.
  get(id, salt) {
    return ask(id, salt);
  },

  // Seals bytes under this browser's own key (made the first time).
  async deviceSeal(bytes) {
    const key = await deviceKey(true);
    const iv = random(12);
    const ct = await crypto.subtle.encrypt({ name: 'AES-GCM', iv, additionalData: DEVICE_AAD }, key, bytes);
    const out = new Uint8Array(12 + ct.byteLength);
    out.set(iv);
    out.set(new Uint8Array(ct), 12);
    return out;
  },

  // Opens what deviceSeal made: 'nodevicekey' when this browser's key is
  // gone (site data cleared), 'tampered' when it does not open.
  async deviceOpen(bytes) {
    const key = await deviceKey(false);
    if (!key) {
      throw 'nodevicekey';
    }
    try {
      const pt = await crypto.subtle.decrypt(
        { name: 'AES-GCM', iv: bytes.slice(0, 12), additionalData: DEVICE_AAD }, key, bytes.slice(12));
      return new Uint8Array(pt);
    } catch (e) {
      throw 'tampered';
    }
  },

  // Forgets this browser's own key.
  async deviceForget() {
    try {
      await deviceStore('readwrite', (s) => s.delete(DEVICE_KEY));
    } catch (e) {
      // Nothing kept, or no IndexedDB: nothing to forget.
    }
  },

  // Sign-in passkeys (#70). A new one, with the server's options:
  // { clientDataJSON, attestationObject } (Uint8Arrays).
  async signInCreate(challenge, rpId, rpName, userId, userName, displayName, exclude, timeout) {
    let cred;
    try {
      cred = await navigator.credentials.create({
        publicKey: {
          rp: { id: rpId, name: rpName },
          user: { id: userId, name: userName, displayName },
          challenge,
          pubKeyCredParams: [
            { type: 'public-key', alg: -7 },
            { type: 'public-key', alg: -8 },
            { type: 'public-key', alg: -257 },
          ],
          excludeCredentials: exclude.map((id) => ({ type: 'public-key', id })),
          authenticatorSelection: { residentKey: 'required', requireResidentKey: true, userVerification: 'required' },
          attestation: 'none',
          timeout,
        },
      });
    } catch (e) {
      fail(e);
    }
    return {
      clientDataJSON: new Uint8Array(cred.response.clientDataJSON),
      attestationObject: new Uint8Array(cred.response.attestationObject),
    };
  },

  // Signs in: the passkey manager offers the passkeys it has for this site
  // (no account is named). { id, clientDataJSON, authenticatorData,
  // signature } (Uint8Arrays).
  async signInGet(challenge, rpId, timeout) {
    let cred;
    try {
      cred = await navigator.credentials.get({
        publicKey: { challenge, rpId, userVerification: 'required', timeout },
      });
    } catch (e) {
      fail(e);
    }
    const r = cred.response;
    return {
      id: new Uint8Array(cred.rawId),
      clientDataJSON: new Uint8Array(r.clientDataJSON),
      authenticatorData: new Uint8Array(r.authenticatorData),
      signature: new Uint8Array(r.signature),
    };
  },
};
