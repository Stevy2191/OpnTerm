// SPDX-License-Identifier: GPL-3.0-or-later
// Passkeys, two kinds:
// - Unlock passkeys (W7): WebAuthn with the PRF extension. Used only for the
//   PRF output, which seals the keys this browser keeps (see
//   opnterm-web-core's passkey module); nothing is sent to the server, so
//   the challenges are random and the signatures are not checked.
// - Sign-in passkeys (#70): any passkey manager, no PRF. The server makes
//   the challenge and checks the signature (apps/opnterm-server's webauthn
//   module); the vault still needs the master password.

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
