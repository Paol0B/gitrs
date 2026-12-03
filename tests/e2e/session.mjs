// Logs in with OPAQUE and performs one internal (`/-/`) or API call with the session cookie + CSRF.
//   GITRS_URL=... NODE_EXTRA_CA_CERTS=ca.crt node session.mjs <user> <password> <METHOD> <path> [json-body]
import * as opaque from "@serenity-kit/opaque";

const [user, password, method, path, body] = process.argv.slice(2);
const base = process.env.GITRS_URL || "https://localhost:8443";
await opaque.ready;
let cookie = "";
async function post(p, b) {
  const r = await fetch(base + p, { method: "POST", headers: { "content-type": "application/json", cookie }, body: JSON.stringify(b) });
  const set = r.headers.get("set-cookie");
  if (set) cookie = set.split(";")[0];
  if (!r.ok) throw new Error(`${p}: ${r.status} ${await r.text()}`);
  return r.json();
}
const start = opaque.client.startLogin({ password });
const s = await post("/-/auth/opaque/login/start", { username: user, startLoginRequest: start.startLoginRequest });
const f = opaque.client.finishLogin({ clientLoginState: start.clientLoginState, loginResponse: s.loginResponse, password });
if (!f) throw new Error("login failed");
await post("/-/auth/opaque/login/finish", { login_id: s.login_id, finishLoginRequest: f.finishLoginRequest });
const sess = await (await fetch(base + "/-/session", { headers: { cookie } })).json();
const r = await fetch(base + path, {
  method,
  headers: { "content-type": "application/json", cookie, "x-csrf-token": sess.csrf_token },
  body: body,
});
console.log(r.status, await r.text());
