// SPDX-License-Identifier: GPL-3.0-or-later
// Passkeys for unlocking (W7): WebAuthn with the PRF extension. A passkey is
// used here only for its PRF output, which seals the keys this browser keeps
// (see opnterm-web-core's passkey module); nothing is sent to the server, so
// the challenges are random and the signatures are not checked.

const random = (n) => crypto.getRandomValues(new Uint8Array(n));

// Errors the page explains: 'noprf' (the passkey cannot give a PRF
// output), or the WebAuthn error's name ('NotAllowedError' when cancelled).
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

globalThis.opntermPasskey = {
  available() {
    return !!(globalThis.PublicKeyCredential && navigator.credentials && globalThis.isSecureContext);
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
    if (!prf || prf.enabled === false) {
      fail('noprf');
    }
    // Some passkeys give the output only when used: use it once now.
    const first = prf.results?.first;
    return { id, prf: first ? new Uint8Array(first) : await ask(id, salt) };
  },

  // The PRF output of the passkey with this id.
  get(id, salt) {
    return ask(id, salt);
  },
};
