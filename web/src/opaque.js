// OPAQUE client (RFC 9807). The WASM module is base64-embedded in @serenity-kit/opaque's ESM build
// and compiled with WebAssembly.compile, so it needs CSP 'wasm-unsafe-eval' and nothing else.
// Imported dynamically: it lands in its own chunk, fetched only by the pages that use it.
import { api } from './api';
import { bufToB64url, b64urlToBuf } from './webauthn';

const KSF = 'memory-constrained'; // spec §8.1, must match the server

let loading = null;
function lib() {
  if (!loading) {
    loading = import('@serenity-kit/opaque').then(async (mod) => {
      await mod.ready;
      return mod.client;
    });
    loading.catch(() => {
      loading = null;
    });
  }
  return loading;
}

// Called by the pages that need OPAQUE so the module is compiled before the user submits.
export const preloadOpaque = () => lib().catch(() => {});

// server_confirmation = b64url(HMAC-SHA256(key = sessionKey, "gitrs-login-confirmation"))
async function confirmationOk(sessionKey, confirmation) {
  if (!confirmation) return false;
  const key = await crypto.subtle.importKey('raw', b64urlToBuf(sessionKey), { name: 'HMAC', hash: 'SHA-256' }, false, ['sign']);
  const mac = await crypto.subtle.sign('HMAC', key, new TextEncoder().encode('gitrs-login-confirmation'));
  return bufToB64url(mac) === confirmation;
}

export class LoginError extends Error {}

// The first round trip: what the finish request needs, and the session key.
async function prove(username, password) {
  const client = await lib();
  const { clientLoginState, startLoginRequest } = client.startLogin({ password });
  const start = await api.post('/-/auth/opaque/login/start', { username, startLoginRequest });
  const finish = client.finishLogin({ clientLoginState, loginResponse: start.loginResponse, password, keyStretching: KSF });
  if (!finish) throw new LoginError('Invalid login or password.');
  return { body: { login_id: start.login_id, finishLoginRequest: finish.finishLoginRequest }, sessionKey: finish.sessionKey };
}

// Proves the signed-in user's password again (see reauth.js).
export async function opaqueReauth(username, password) {
  await api.post('/-/profile/reauth', (await prove(username, password)).body);
}

// Returns the finish response ({status: "ok"|"mfa_required", mfa_methods}).
export async function opaqueLogin(username, password) {
  const finish = await prove(username, password);
  const res = await api.post('/-/auth/opaque/login/finish', finish.body);
  if (!(await confirmationOk(finish.sessionKey, res.server_confirmation))) {
    await api.post('/-/auth/logout').catch(() => {});
    throw new LoginError('The server could not prove it knows your credentials. Login aborted.');
  }
  return res;
}

// Runs the two registration round trips; `start`/`finish` post to the right endpoints.
export async function opaqueRegister(password, start, finish) {
  const client = await lib();
  const { clientRegistrationState, registrationRequest } = client.startRegistration({ password });
  const { registrationResponse } = await start(registrationRequest);
  const { registrationRecord } = client.finishRegistration({
    clientRegistrationState,
    registrationResponse,
    password,
    keyStretching: KSF,
  });
  return finish(registrationRecord);
}

export const MIN_PASSWORD = 8;
