// External OIDC login end to end (spec §8.2) against a minimal test identity provider
// (authorization code + PKCE S256 + nonce, RS256 ID tokens).
//
// 1. Start the provider:  node oidc.mjs serve <port>      (prints the client secret file path)
// 2. Configure gitrs:     [oidc.test] issuer = "http://127.0.0.1:<port>", client_id = "gitrs",
//                         client_secret_file = <printed path>, auto_create = true
// 3. Run the flow:        GITRS_URL=... NODE_EXTRA_CA_CERTS=ca.crt node oidc.mjs login <port>
import http from "node:http";
import { createHash, generateKeyPairSync, randomBytes, sign } from "node:crypto";
import { writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const [mode, port] = process.argv.slice(2);
const issuer = `http://127.0.0.1:${port}`;
const b64u = (b) => Buffer.from(b).toString("base64url");

if (mode === "serve") {
  const { privateKey, publicKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
  const jwk = { ...publicKey.export({ format: "jwk" }), kid: "k1", use: "sig", alg: "RS256" };
  const secret = b64u(randomBytes(24));
  const secretFile = join(tmpdir(), `gitrs-oidc-secret-${port}`);
  writeFileSync(secretFile, secret + "\n", { mode: 0o600 });
  const codes = new Map();
  const json = (res, code, v) => res.writeHead(code, { "content-type": "application/json" }).end(JSON.stringify(v));
  const jwt = (claims) => {
    const h = b64u(JSON.stringify({ alg: "RS256", typ: "JWT", kid: "k1" }));
    const p = b64u(JSON.stringify(claims));
    return `${h}.${p}.${b64u(sign("sha256", Buffer.from(`${h}.${p}`), privateKey))}`;
  };
  http
    .createServer((req, res) => {
      const u = new URL(req.url, issuer);
      if (u.pathname === "/.well-known/openid-configuration") {
        return json(res, 200, {
          issuer, authorization_endpoint: `${issuer}/authorize`, token_endpoint: `${issuer}/token`, jwks_uri: `${issuer}/jwks`,
          response_types_supported: ["code"], subject_types_supported: ["public"], id_token_signing_alg_values_supported: ["RS256"],
          token_endpoint_auth_methods_supported: ["client_secret_basic", "client_secret_post"], code_challenge_methods_supported: ["S256"],
          scopes_supported: ["openid", "profile", "email"],
        });
      }
      if (u.pathname === "/jwks") return json(res, 200, { keys: [jwk] });
      if (u.pathname === "/authorize") {
        // Auto-approves as user "oidc-alice" (or ?login_hint=<sub>).
        const q = u.searchParams;
        if (q.get("client_id") !== "gitrs" || q.get("code_challenge_method") !== "S256") return json(res, 400, { error: "invalid_request" });
        const code = b64u(randomBytes(16));
        codes.set(code, { challenge: q.get("code_challenge"), nonce: q.get("nonce"), redirect: q.get("redirect_uri"), sub: q.get("login_hint") || "alice-sub" });
        const to = new URL(q.get("redirect_uri"));
        to.searchParams.set("code", code);
        to.searchParams.set("state", q.get("state"));
        return res.writeHead(302, { location: to.toString() }).end();
      }
      if (u.pathname === "/token" && req.method === "POST") {
        let body = "";
        req.on("data", (c) => (body += c));
        req.on("end", () => {
          const f = new URLSearchParams(body);
          const basic = Buffer.from((req.headers.authorization || "").replace(/^Basic /, ""), "base64").toString();
          const [cid, csec] = basic.split(":").map(decodeURIComponent);
          const okClient = (cid === "gitrs" && csec === secret) || (f.get("client_id") === "gitrs" && f.get("client_secret") === secret);
          const c = codes.get(f.get("code"));
          codes.delete(f.get("code"));
          const verifier = f.get("code_verifier") || "";
          if (!okClient || !c || c.redirect !== f.get("redirect_uri") || b64u(createHash("sha256").update(verifier).digest()) !== c.challenge) {
            return json(res, 400, { error: "invalid_grant" });
          }
          const now = Math.floor(Date.now() / 1000);
          const id_token = jwt({ iss: issuer, sub: c.sub, aud: "gitrs", exp: now + 300, iat: now, nonce: c.nonce,
            preferred_username: "oidc-alice", name: "Alice Oidc", email: "alice@example.invalid" });
          json(res, 200, { access_token: b64u(randomBytes(16)), token_type: "Bearer", expires_in: 300, id_token });
        });
        return;
      }
      json(res, 404, { error: "not_found" });
    })
    .listen(Number(port), "127.0.0.1", () => console.log(`SECRET_FILE=${secretFile}`));
} else {
  const base = process.env.GITRS_URL || "https://localhost:8443";
  const check = (cond, msg) => {
    if (!cond) {
      console.error("FAILED:", msg);
      process.exit(1);
    }
    console.log("ok -", msg);
  };
  // The flow finishes only in the browser that started it: its cookie goes with the callback.
  const cookieOf = (r) => (r.headers.get("set-cookie") || "").split(";")[0];
  async function flow(hint) {
    const s = await fetch(`${base}/-/auth/oidc/test/start?redirect=/dashboard/projects`, { redirect: "manual" });
    check(s.status === 303 || s.status === 302, "start redirects to the provider");
    let loc = new URL(s.headers.get("location"));
    check(loc.searchParams.get("code_challenge_method") === "S256" && loc.searchParams.get("nonce"), "PKCE S256 and nonce are used");
    if (hint) loc.searchParams.set("login_hint", hint);
    const a = await fetch(loc, { redirect: "manual" });
    const cb = await fetch(a.headers.get("location"), { redirect: "manual", headers: { cookie: cookieOf(s) } });
    check([302, 303].includes(cb.status) && cb.headers.get("location") === "/dashboard/projects", `callback lands on the requested page (${cb.headers.get("location")})`);
    const cookie = cookieOf(cb);
    const sess = await (await fetch(`${base}/-/session`, { headers: { cookie } })).json();
    return sess.user;
  }
  const u1 = await flow();
  check(u1 && u1.username === "oidc-alice" && u1.name === "Alice Oidc", "user auto-created from the ID token claims");
  const u2 = await flow();
  check(u2 && u2.id === u1.id, "second login maps to the same account (iss + sub)");
  const u3 = await flow("other-sub");
  check(u3 && u3.id !== u1.id && u3.username.startsWith("oidc-alice"), `a different subject is a different account (${u3 && u3.username})`);
  // A callback opened in another browser, or replayed (state already used), is refused.
  const s = await fetch(`${base}/-/auth/oidc/test/start`, { redirect: "manual" });
  const a = await fetch(s.headers.get("location"), { redirect: "manual" });
  const cbUrl = a.headers.get("location");
  const headers = { cookie: cookieOf(s) };
  const refused = (r) => (r.headers.get("location") || "").startsWith("/users/sign_in?error=");
  check(refused(await fetch(cbUrl, { redirect: "manual" })), "a callback without the browser's cookie is refused");
  const s2 = await fetch(`${base}/-/auth/oidc/test/start`, { redirect: "manual", headers });
  const a2 = await fetch(s2.headers.get("location"), { redirect: "manual" });
  const cb2 = a2.headers.get("location");
  check(!refused(await fetch(cb2, { redirect: "manual", headers })), "the same browser finishes the flow");
  check(refused(await fetch(cb2, { redirect: "manual", headers })), "a replayed callback is refused");
}
