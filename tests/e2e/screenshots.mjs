// Captures the README screenshots (docs/screenshots/*.webp) from a running gitrs, through a
// headless Chromium that listens for DevTools on port 9222:
//   chromium --headless=new --remote-debugging-port=9222 --user-data-dir=/tmp/gitrs-shots &
//   GITRS_URL=http://localhost:8080 node screenshots.mjs <user> <password> <out-dir>
// Each entry is a path plus the color scheme to emulate; `prefs` sets the user's appearance first,
// `scroll` brings the section with that heading to the top.
import * as opaque from "@serenity-kit/opaque";
import { mkdirSync, writeFileSync } from "node:fs";

const [user, password, out] = process.argv.slice(2);
const base = process.env.GITRS_URL || "http://localhost:8080";
const project = process.env.GITRS_SHOT_PROJECT || "root/gitrs";
const demo = process.env.GITRS_SHOT_DEMO || "root/demo";
const pipeline = process.env.GITRS_SHOT_PIPELINE || "1";
const SHOTS = [
  { name: "project-dark", path: `/${project}`, scheme: "dark" },
  { name: "merge-request-dark", path: `/${project}/-/merge_requests/1/diffs`, scheme: "dark" },
  { name: "pipeline-dark", path: `/${demo}/-/pipelines/${pipeline}`, scheme: "dark" },
  { name: "editor-dark", path: `/${project}/-/edit/main/.gitlab-ci.yml`, scheme: "dark" },
  { name: "themes-dark", path: "/-/user_settings/preferences", scheme: "dark" },
  { name: "mcp-dark", path: "/-/user_settings/mcp", scheme: "dark", scroll: "Tokens" },
  { name: "file-light", path: `/${project}/-/blob/main/src/git/languages.rs`, scheme: "light", prefs: { theme_id: 1, color_scheme_id: 102 } },
  { name: "issues-light", path: `/${demo}/-/issues`, scheme: "light", prefs: { theme_id: 105, color_scheme_id: 1 } },
  { name: "sign-in", path: "/users/sign_in", scheme: "dark", signedOut: true },
];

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
const csrf = (await (await fetch(base + "/-/session", { headers: { cookie } })).json()).csrf_token;
const profile = async (body) => {
  const r = await fetch(base + "/-/profile", { method: "PUT", headers: { "content-type": "application/json", cookie, "x-csrf-token": csrf }, body: JSON.stringify(body) });
  if (!r.ok) throw new Error(`profile: ${r.status}`);
  return r.json();
};
const original = await profile({});

const target = await (await fetch("http://127.0.0.1:9222/json/new?about:blank", { method: "PUT" })).json();
const ws = new WebSocket(target.webSocketDebuggerUrl);
let seq = 0;
const pending = new Map();
ws.onmessage = (m) => {
  const d = JSON.parse(m.data);
  if (d.id && pending.has(d.id)) {
    pending.get(d.id)(d);
    pending.delete(d.id);
  }
};
await new Promise((r) => (ws.onopen = r));
const send = (method, params = {}) =>
  new Promise((res, rej) => {
    const id = ++seq;
    pending.set(id, (d) => (d.error ? rej(new Error(`${method}: ${d.error.message}`)) : res(d.result)));
    ws.send(JSON.stringify({ id, method, params }));
  });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

const [name, value] = [cookie.slice(0, cookie.indexOf("=")), cookie.slice(cookie.indexOf("=") + 1)];
await send("Network.enable");
await send("Page.enable");
await send("Emulation.setDeviceMetricsOverride", { width: 1440, height: 900, deviceScaleFactor: 2, mobile: false });
mkdirSync(out, { recursive: true });
try {
  for (const shot of SHOTS) {
    if (shot.signedOut) await send("Network.clearBrowserCookies");
    else await send("Network.setCookie", { name, value, url: base, secure: true, httpOnly: true, sameSite: "Lax" });
    await profile({ theme_id: original.theme_id, color_scheme_id: original.color_scheme_id, ...shot.prefs });
    await send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: shot.scheme }] });
    await send("Page.navigate", { url: base + shot.path });
    await sleep(3500);
    if (shot.scroll) {
      // The scroll margin keeps the heading clear of the fixed top bar.
      const find = `[...document.querySelectorAll("h2")].find((e) => e.textContent.trim() === ${JSON.stringify(shot.scroll)})`;
      await send("Runtime.evaluate", { expression: `{ const e = ${find}; if (e) { e.style.scrollMarginTop = "88px"; e.scrollIntoView(); } }` });
      await sleep(500);
    }
    const { data } = await send("Page.captureScreenshot", { format: "webp", quality: 88 });
    writeFileSync(`${out}/${shot.name}.webp`, Buffer.from(data, "base64"));
    console.log(`ok - ${shot.name}`);
  }
} finally {
  await profile({ theme_id: original.theme_id, color_scheme_id: original.color_scheme_id });
  await send("Target.closeTarget", { targetId: target.id }).catch(() => {});
  ws.close();
}
