// WebAuthn JSON <-> binary conversion (base64url, no padding), as used by /-/ endpoints.
export function b64urlToBuf(s) {
  const b64 = s.replace(/-/g, '+').replace(/_/g, '/').padEnd(Math.ceil(s.length / 4) * 4, '=');
  return Uint8Array.from(atob(b64), (c) => c.charCodeAt(0)).buffer;
}

export function bufToB64url(buf) {
  let s = '';
  new Uint8Array(buf).forEach((b) => {
    s += String.fromCharCode(b);
  });
  return btoa(s).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

const withIds = (list) => (list || []).map((c) => ({ ...c, id: b64urlToBuf(c.id) }));

export function requestOptions(publicKey) {
  return { ...publicKey, challenge: b64urlToBuf(publicKey.challenge), allowCredentials: withIds(publicKey.allowCredentials) };
}

export function creationOptions(publicKey) {
  return {
    ...publicKey,
    challenge: b64urlToBuf(publicKey.challenge),
    user: { ...publicKey.user, id: b64urlToBuf(publicKey.user.id) },
    excludeCredentials: withIds(publicKey.excludeCredentials),
  };
}

// Same shape as PublicKeyCredential.toJSON().
export function credentialToJSON(cred) {
  const r = cred.response;
  const response = { clientDataJSON: bufToB64url(r.clientDataJSON) };
  if (r.attestationObject) {
    response.attestationObject = bufToB64url(r.attestationObject);
    if (r.getTransports) response.transports = r.getTransports();
  } else {
    response.authenticatorData = bufToB64url(r.authenticatorData);
    response.signature = bufToB64url(r.signature);
    response.userHandle = r.userHandle ? bufToB64url(r.userHandle) : null;
  }
  return {
    id: cred.id,
    rawId: bufToB64url(cred.rawId),
    type: cred.type,
    authenticatorAttachment: cred.authenticatorAttachment ?? null,
    response,
    clientExtensionResults: cred.getClientExtensionResults(),
  };
}

export const webauthnSupported = () => typeof window.PublicKeyCredential === 'function';
