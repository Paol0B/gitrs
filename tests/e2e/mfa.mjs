// Second factors and passkeys end to end (spec §8.2), with a software WebAuthn authenticator
// (ES256, "none" attestation, discoverable credential) and RFC 6238 TOTP codes.
//   GITRS_URL=https://localhost:8443 NODE_EXTRA_CA_CERTS=ca.crt node mfa.mjs <user> <password>
import * as opaque from "@serenity-kit/opaque";
import { createHash, createHmac, generateKeyPairSync, randomBytes, sign } from "node:crypto";

const base = process.env.GITRS_URL || "https://localhost:8443";
const origin = new URL(base).origin;
const rpId = new URL(base).hostname;
const [username, password] = process.argv.slice(2);
await opaque.ready;

const b64u = (b) => Buffer.from(b).toString("base64url");
const unb64u = (s) => Buffer.from(s, "base64url");
const sha256 = (b) => createHash("sha256").update(b).digest();
function check(cond, msg) {
  if (!cond) {
    console.error("FAILED:", msg);
    process.exit(1);
  }
  console.log("ok -", msg);
}

class Client {
  constructor() {
    this.cookie = "";
    this.csrf = "";
  }
  async call(method, path, body) {
    const headers = { "content-type": "application/json" };
    if (this.cookie) headers.cookie = this.cookie;
    if (this.csrf) headers["x-csrf-token"] = this.csrf;
    const r = await fetch(base + path, { method, headers, body: body === undefined ? undefined : JSON.stringify(body) });
    const set = r.headers.get("set-cookie");
    if (set) this.cookie = set.split(";")[0];
    const text = await r.text();
    let data = null;
    try {
      data = text ? JSON.parse(text) : null;
    } catch {
      data = text;
    }
    return { status: r.status, data };
  }
  async refresh() {
    const s = await this.call("GET", "/-/session");
    this.csrf = s.data.csrf_token;
    return s.data;
  }
  async password(user, pw) {
    const start = opaque.client.startLogin({ password: pw });
    const s = await this.call("POST", "/-/auth/opaque/login/start", { username: user, startLoginRequest: start.startLoginRequest });
    const f = opaque.client.finishLogin({ clientLoginState: start.clientLoginState, loginResponse: s.data.loginResponse, password: pw });
    if (!f) throw new Error("password rejected");
    const r = await this.call("POST", "/-/auth/opaque/login/finish", { login_id: s.data.login_id, finishLoginRequest: f.finishLoginRequest });
    await this.refresh();
    return r.data;
  }
}

// --- RFC 6238 TOTP (SHA-1, 6 digits, 30 s) ---
function base32(s) {
  const alpha = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
  let bits = "";
  for (const c of s.replace(/=+$/, "")) bits += alpha.indexOf(c).toString(2).padStart(5, "0");
  const out = [];
  for (let i = 0; i + 8 <= bits.length; i += 8) out.push(parseInt(bits.slice(i, i + 8), 2));
  return Buffer.from(out);
}
function totp(secret, t = Date.now() / 1000) {
  const counter = Buffer.alloc(8);
  counter.writeBigUInt64BE(BigInt(Math.floor(t / 30)));
  const h = createHmac("sha1", base32(secret)).update(counter).digest();
  const o = h[h.length - 1] & 0xf;
  return String(((h.readUInt32BE(o) & 0x7fffffff) % 1_000_000)).padStart(6, "0");
}

// --- Minimal CBOR encoder (maps, ints, byte/text strings) ---
function cbor(v) {
  const head = (major, n) => {
    if (n < 24) return Buffer.from([(major << 5) | n]);
    if (n < 256) return Buffer.from([(major << 5) | 24, n]);
    const b = Buffer.alloc(3);
    b[0] = (major << 5) | 25;
    b.writeUInt16BE(n, 1);
    return b;
  };
  if (typeof v === "number") return v >= 0 ? head(0, v) : head(1, -1 - v);
  if (Buffer.isBuffer(v)) return Buffer.concat([head(2, v.length), v]);
  if (typeof v === "string") return Buffer.concat([head(3, Buffer.byteLength(v)), Buffer.from(v)]);
  if (v instanceof Map) return Buffer.concat([head(5, v.size), ...[...v].flatMap(([k, x]) => [cbor(k), cbor(x)])]);
  throw new Error("cbor: unsupported");
}

class Authenticator {
  constructor() {
    const { privateKey, publicKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });
    this.key = privateKey;
    this.jwk = publicKey.export({ format: "jwk" });
    this.credId = randomBytes(32);
    this.count = 0;
    this.userHandle = null;
  }
  authData(flags, attested) {
    const c = Buffer.alloc(4);
    c.writeUInt32BE(++this.count);
    return Buffer.concat([sha256(Buffer.from(rpId)), Buffer.from([flags]), c, attested || Buffer.alloc(0)]);
  }
  create(options) {
    const pk = options.publicKey;
    this.userHandle = unb64u(pk.user.id);
    const clientData = Buffer.from(JSON.stringify({ type: "webauthn.create", challenge: pk.challenge, origin, crossOrigin: false }));
    const cose = cbor(new Map([[1, 2], [3, -7], [-1, 1], [-2, unb64u(this.jwk.x)], [-3, unb64u(this.jwk.y)]]));
    const len = Buffer.alloc(2);
    len.writeUInt16BE(this.credId.length);
    const attested = Buffer.concat([Buffer.alloc(16), len, this.credId, cose]);
    const att = cbor(new Map([["fmt", "none"], ["attStmt", new Map()], ["authData", this.authData(0x45, attested)]]));
    return {
      id: b64u(this.credId), rawId: b64u(this.credId), type: "public-key", extensions: {},
      response: { attestationObject: b64u(att), clientDataJSON: b64u(clientData), transports: ["internal"] },
    };
  }
  get(options) {
    const pk = options.publicKey;
    const clientData = Buffer.from(JSON.stringify({ type: "webauthn.get", challenge: pk.challenge, origin, crossOrigin: false }));
    const authData = this.authData(0x05);
    const signature = sign("sha256", Buffer.concat([authData, sha256(clientData)]), this.key);
    return {
      id: b64u(this.credId), rawId: b64u(this.credId), type: "public-key", extensions: {},
      response: { authenticatorData: b64u(authData), clientDataJSON: b64u(clientData), signature: b64u(signature), userHandle: b64u(this.userHandle) },
    };
  }
}

// 1. TOTP setup and second-factor login.
const c = new Client();
check((await c.password(username, password)).status === "ok", "password login without second factor");
const setup = (await c.call("POST", "/-/profile/totp/setup")).data;
check(setup.otpauth_url.startsWith("otpauth://totp/"), "TOTP setup returns an otpauth URL");
check((await c.call("POST", "/-/profile/totp/enable", { code: "000000" })).status === 400, "wrong confirmation code is refused");
const enabled = await c.call("POST", "/-/profile/totp/enable", { code: totp(setup.secret) });
check(enabled.status === 200 && enabled.data.recovery_codes.length === 10, "TOTP enabled, 10 recovery codes");
const recovery = enabled.data.recovery_codes;

const c2 = new Client();
const first = await c2.password(username, password);
check(first.status === "mfa_required" && first.mfa_methods.includes("totp"), "password login now requires a second factor");
check((await c2.call("GET", "/api/v4/user")).status === 401, "a half-authenticated session has no API access");
check((await c2.call("POST", "/-/auth/mfa/totp", { code: "123456" })).status === 401, "wrong TOTP code is rejected");
check((await c2.call("POST", "/-/auth/mfa/totp", { code: totp(setup.secret, Date.now() / 1000 + 30) })).status === 200, "TOTP code completes the login");
check((await c2.refresh()).user?.username === username, "session is fully authenticated");

const c3 = new Client();
await c3.password(username, password);
check((await c3.call("POST", "/-/auth/mfa/totp", { code: totp(setup.secret, Date.now() / 1000 + 30) })).status === 401, "a TOTP code cannot be replayed");
check((await c3.call("POST", "/-/auth/mfa/totp", { code: recovery[0] })).status === 200, "a recovery code completes the login");
const c4 = new Client();
await c4.password(username, password);
check((await c4.call("POST", "/-/auth/mfa/totp", { code: recovery[0] })).status === 401, "a recovery code works only once");

// 2. Passkey registration, passwordless login and passkey as second factor.
const auth = new Authenticator();
const regOpts = await c.call("POST", "/-/profile/passkeys/start", { name: "software key" });
check(regOpts.status === 200 && regOpts.data.publicKey.authenticatorSelection.residentKey === "required", "passkey registration asks for a discoverable credential");
const reg = await c.call("POST", "/-/profile/passkeys/finish", { credential: auth.create(regOpts.data) });
check(reg.status === 200 && reg.data.name === "software key", `passkey registered (${JSON.stringify(reg.data).slice(0, 80)})`);

const p = new Client();
const lo = await p.call("POST", "/-/auth/webauthn/login/start");
check(lo.data.mediation === "conditional" && lo.data.login_id, "discoverable login options");
const pl = await p.call("POST", "/-/auth/webauthn/login/finish", { login_id: lo.data.login_id, credential: auth.get(lo.data) });
check(pl.status === 200, "passwordless passkey login");
check((await p.refresh()).user?.username === username, "passkey session identifies the user");
const bad = new Authenticator();
bad.userHandle = auth.userHandle;
bad.credId = auth.credId;
const lo2 = await new Client().call("POST", "/-/auth/webauthn/login/start");
const forged = await new Client().call("POST", "/-/auth/webauthn/login/finish", { login_id: lo2.data.login_id, credential: bad.get(lo2.data) });
check(forged.status === 401, "an assertion signed with another key is rejected");

const m = new Client();
const mf = await m.password(username, password);
check(mf.mfa_methods.includes("webauthn"), "passkey is offered as second factor");
const mo = await m.call("POST", "/-/auth/mfa/webauthn/start");
check(mo.data.publicKey.allowCredentials.length === 1, "second-factor options list the user's passkey");
check((await m.call("POST", "/-/auth/mfa/webauthn/finish", { credential: auth.get(mo.data) })).status === 200, "passkey completes the second factor");

// Clean up so the account can keep being used with the password only.
const sec = (await c.call("GET", "/-/profile/security")).data;
for (const k of sec.passkeys) await c.call("DELETE", `/-/profile/passkeys/${k.id}`);
check((await c.call("POST", "/-/profile/totp/disable")).status === 204, "TOTP disabled again");
