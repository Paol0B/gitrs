// Webhook delivery test (spec §11.5): starts a receiver on a private-network address, registers a
// project hook, triggers push, tag push and issue events, and checks GitLab headers and payloads.
//   GITRS_URL=... NODE_EXTRA_CA_CERTS=ca.crt GITRS_TOKEN=<PAT> node webhook.mjs <listen-ip> <project-id>
// The server must run with `webhooks.allow_local_network = true` (private IP receiver).
import http from "node:http";

const base = process.env.GITRS_URL || "https://localhost:8443";
const token = process.env.GITRS_TOKEN;
const [ip, projectId] = process.argv.slice(2);
const got = [];
const server = http.createServer((req, res) => {
  let body = "";
  req.on("data", (c) => (body += c));
  req.on("end", () => {
    got.push({ headers: req.headers, body: JSON.parse(body) });
    res.writeHead(200).end("ok");
  });
});
await new Promise((r) => server.listen(0, ip, r));
const url = `http://${ip}:${server.address().port}/hook`;

async function api(method, path, body) {
  const r = await fetch(`${base}/api/v4${path}`, {
    method,
    headers: { "PRIVATE-TOKEN": token, "content-type": "application/json" },
    body: body && JSON.stringify(body),
  });
  const t = await r.text();
  if (!r.ok) throw new Error(`${method} ${path}: ${r.status} ${t}`);
  return t ? JSON.parse(t) : null;
}
function check(cond, msg) {
  if (!cond) {
    console.error("FAILED:", msg);
    process.exit(1);
  }
  console.log("ok -", msg);
}

const hook = await api("POST", `/projects/${projectId}/hooks`, {
  url, token: "s3cret", push_events: true, tag_push_events: true, issues_events: true, note_events: true,
});
const stamp = Date.now();
await api("POST", `/projects/${projectId}/repository/branches`, { branch: `hook-${stamp}`, ref: "main" });
await api("POST", `/projects/${projectId}/repository/tags`, { tag_name: `hook-tag-${stamp}`, ref: "main" });
const issue = await api("POST", `/projects/${projectId}/issues`, { title: "Webhook issue" });
await api("POST", `/projects/${projectId}/issues/${issue.iid}/notes`, { body: "webhook note" });

for (let i = 0; i < 40 && got.length < 4; i++) await new Promise((r) => setTimeout(r, 500));
const by = (e) => got.find((g) => g.headers["x-gitlab-event"] === e);
const push = by("Push Hook");
check(push, "push event delivered");
check(push.headers["x-gitlab-token"] === "s3cret", "X-Gitlab-Token header is sent");
check(push.headers["x-gitlab-instance"] === base, "X-Gitlab-Instance header is the external URL");
check(push.body.object_kind === "push" && push.body.ref === `refs/heads/hook-${stamp}`, "push payload has object_kind and ref");
check(push.body.project.path_with_namespace && push.body.repository.git_http_url.endsWith(".git"), "push payload has project and repository");
const tag = by("Tag Push Hook");
check(tag && tag.body.object_kind === "tag_push" && tag.body.ref === `refs/tags/hook-tag-${stamp}`, "tag push event delivered");
const iss = by("Issue Hook");
check(iss && iss.body.object_kind === "issue" && iss.body.object_attributes.iid === issue.iid && iss.body.object_attributes.action === "open", "issue open event delivered");
const note = by("Note Hook");
check(note && note.body.object_attributes.noteable_type === "Issue" && note.body.issue.iid === issue.iid, "note event delivered with the issue");

// Loopback destinations are always refused.
const r = await fetch(`${base}/api/v4/projects/${projectId}/hooks/${hook.id}`, {
  method: "PUT", headers: { "PRIVATE-TOKEN": token, "content-type": "application/json" }, body: JSON.stringify({ url: "http://127.0.0.1:1/x" }),
});
check(r.ok, "hook can be pointed at loopback (blocked at delivery time)");
const before = got.length;
await api("POST", `/projects/${projectId}/issues`, { title: "Should not arrive" });
await new Promise((r) => setTimeout(r, 3000));
check(got.length === before, "nothing is delivered to a loopback destination");
await api("DELETE", `/projects/${projectId}/hooks/${hook.id}`);
server.close();
