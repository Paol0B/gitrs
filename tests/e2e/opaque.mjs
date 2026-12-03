// End-to-end OPAQUE test between @serenity-kit/opaque 1.1.0 and a running gitrs (spec §16, criteria 3 and 4).
//
//   GITRS_URL=https://localhost:8443 NODE_EXTRA_CA_CERTS=ca.crt node opaque.mjs <enroll-token> [username]
//
// Registers a password through the one-time enrollment link, then checks: login, wrong password,
// unknown user (indistinguishable from a wrong password), forged confirmation, matching session
// keys, and that no request body ever contains the password. Prints a personal access token
// (scopes api, write_repository) on success, for the following e2e steps.

import * as opaque from "@serenity-kit/opaque";
import { createHmac, randomBytes } from "node:crypto";

const base = process.env.GITRS_URL || "https://localhost:8443";
const token = process.argv[2];
const username = process.argv[3] || "root";
if (!token) {
  console.error("usage: node opaque.mjs <enroll-token> [username]");
  process.exit(2);
}
const password = "correct horse battery " + randomBytes(6).toString("hex");

await opaque.ready;

const sent = [];
let cookie = "";
let csrf = "";
async function call(method, path, body, expect = 200) {
  const headers = { "content-type": "application/json" };
  if (cookie) headers.cookie = cookie;
  if (csrf) headers["x-csrf-token"] = csrf;
  const text = body === undefined ? undefined : JSON.stringify(body);
  if (text) sent.push(text);
  const r = await fetch(base + path, { method, headers, body: text });
  const set = r.headers.get("set-cookie");
  if (set) cookie = set.split(";")[0];
  const data = r.status === 204 ? null : await r.json().catch(() => null);
  if (r.status !== expect) throw new Error(`${method} ${path}: expected ${expect}, got ${r.status} ${JSON.stringify(data)}`);
  return data;
}
function check(cond, msg) {
  if (!cond) throw new Error("FAILED: " + msg);
  console.log("ok -", msg);
}

// Registration through the enrollment link.
const info = await call("GET", `/-/auth/enroll/${token}`);
check(info.username === username, `enrollment link belongs to ${username}`);
const reg = opaque.client.startRegistration({ password });
const { registrationResponse } = await call("POST", "/-/auth/opaque/register/start", { token, registrationRequest: reg.registrationRequest });
const fin = opaque.client.finishRegistration({ clientRegistrationState: reg.clientRegistrationState, registrationResponse, password });
await call("POST", "/-/auth/opaque/register/finish", { token, registrationRecord: fin.registrationRecord });
await call("GET", `/-/auth/enroll/${token}`, undefined, 404);
check(true, "registration completed and the link is single-use");

async function login(user, pw) {
  const start = opaque.client.startLogin({ password: pw });
  const s = await call("POST", "/-/auth/opaque/login/start", { username: user, startLoginRequest: start.startLoginRequest });
  const f = opaque.client.finishLogin({ clientLoginState: start.clientLoginState, loginResponse: s.loginResponse, password: pw });
  return { s, f };
}

// Correct password: both sides derive the same session key.
const good = await login(username, password);
check(good.f !== undefined, "client accepts the server with the right password");
const done = await call("POST", "/-/auth/opaque/login/finish", { login_id: good.s.login_id, finishLoginRequest: good.f.finishLoginRequest });
const expected = createHmac("sha256", Buffer.from(good.f.sessionKey, "base64url")).update("gitrs-login-confirmation").digest("base64url");
check(done.status === "ok", "server accepts the login");
check(done.server_confirmation === expected, "client and server session keys match");

// Wrong password and unknown user look the same to the client.
const wrong = await login(username, password + "x");
check(wrong.f === undefined, "wrong password is rejected");
const unknown = await login("no-such-user-" + randomBytes(4).toString("hex"), password);
check(unknown.f === undefined, "unknown user is rejected");
check(
  wrong.s.loginResponse.length === unknown.s.loginResponse.length && Object.keys(wrong.s).join() === Object.keys(unknown.s).join(),
  "unknown user is indistinguishable from a wrong password",
);

// A forged confirmation is refused by the server.
const forged = await login(username, password);
await call("POST", "/-/auth/opaque/login/finish", { login_id: forged.s.login_id, finishLoginRequest: Buffer.from(randomBytes(64)).toString("base64url") }, 401);
check(true, "forged confirmation is rejected");
// Replaying a used login id fails too.
await call("POST", "/-/auth/opaque/login/finish", { login_id: good.s.login_id, finishLoginRequest: good.f.finishLoginRequest }, 401);
check(true, "login state is single-use");

// The password never left the client in any form.
const forms = [password, Buffer.from(password).toString("base64"), Buffer.from(password).toString("base64url"), Buffer.from(password).toString("hex"), encodeURIComponent(password)];
check(sent.every((b) => forms.every((f) => !b.includes(f))), `none of ${sent.length} request bodies contains the password`);

// Log in for real and create a token for the next steps.
const real = await login(username, password);
await call("POST", "/-/auth/opaque/login/finish", { login_id: real.s.login_id, finishLoginRequest: real.f.finishLoginRequest });
const session = await call("GET", "/-/session");
csrf = session.csrf_token;
check(session.user && session.user.username === username, "session cookie identifies the user");
const pat = await call("POST", "/-/profile/tokens", { name: "e2e", scopes: ["api", "write_repository"] }, 201);
check(pat.token.startsWith("glpat-"), "personal access token created");
console.log("TOKEN=" + pat.token);
console.log("PASSWORD=" + password);
