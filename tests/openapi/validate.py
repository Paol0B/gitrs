#!/usr/bin/env python3
"""Spec §16 criterion 8: call every Appendix A endpoint on a running gitrs and check each
response against GitLab 19.6's published OpenAPI (status code, top-level shape, and the type
of every field gitrs returns, recursively). Absent fields and `null` values are accepted
("unsupported fields: absent or null", spec §10.1).

Usage:
  GITRS_URL=https://localhost:8443 GITRS_CA=ca.crt GITRS_TOKEN=<admin PAT> GITRS_TOKEN2=<second user's PAT> \
  GITRS_THROWAWAY_TOKEN_ID=<id of a PAT that may be revoked> python3 validate.py [openapi_v3.yaml]

The OpenAPI file is downloaded from gitlab.com (tag v19.6.0-ee) when not given. A runner must be
online (any executor) so that the pipeline used for job/artifact endpoints completes.
"""

import json
import os
import ssl
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

import yaml

BASE = os.environ.get("GITRS_URL", "https://localhost:8443").rstrip("/")
API = BASE + "/api/v4"
TOKEN = os.environ["GITRS_TOKEN"]
TOKEN2 = os.environ["GITRS_TOKEN2"]
CTX = ssl.create_default_context(cafile=os.environ.get("GITRS_CA"))
CTX.verify_flags &= ~ssl.VERIFY_X509_STRICT  # accept simple self-made test CAs (still verified)
OPENAPI_URL = "https://gitlab.com/gitlab-org/gitlab/-/raw/v19.6.0-ee/doc/api/openapi/openapi_v3.yaml"

# Places where GitLab's generated OpenAPI disagrees with what GitLab actually returns (and what
# go-gitlab/glab decode). gitrs follows the real API; each entry is "Schema.field": accepted type.
KNOWN_DEVIATIONS = {
    "APIEntitiesMember.access_level": "integer",
    "APIEntitiesProjectWithAccess.approvals_before_merge": "integer",
    "APIEntitiesProjectsWithAccessAndCatalogSetting.approvals_before_merge": "integer",
    "APIEntitiesProjectsWithCatalogSetting.approvals_before_merge": "integer",
    "APIEntitiesProject.approvals_before_merge": "integer",
    "APIEntitiesCiRunnerDetails.tag_list": "array",
    "APIEntitiesCiRunnerDetails.run_untagged": "boolean",
    "APIEntitiesCiRunnerDetails.locked": "boolean",
    "APIEntitiesCiRunnerDetails.maximum_timeout": "integer",
    "APIEntitiesMergeRequest.changes_count": "string",
    "APIEntitiesCiJob.duration": "number",
    "APIEntitiesCiJob.queued_duration": "number",
    "APIEntitiesCiJobBasic.duration": "number",
    "APIEntitiesCiJobBasic.queued_duration": "number",
}
# Status codes where the generated OpenAPI is wrong; the real code comes from GitLab 19.6's
# Grape source (no_content!/destroy_conditionally! give 204, `present` in a POST gives 201).
STATUS_DEVIATIONS = {
    "POST /todos/mark_as_done": [204],  # lib/api/todos.rb: no_content!
    "DELETE /projects/{id}/variables/{key}": [204],  # lib/api/ci/variables.rb: no_content!
    "DELETE /projects/{id}/labels/{label_id}": [204],  # lib/api/helpers/label_helpers.rb: destroy_conditionally!
    "DELETE /runners/{id}": [204],  # lib/api/ci/runners.rb: destroy_conditionally!
    "DELETE /projects/{id}/issues/{issue_iid}/notes/{note_id}": [204],  # helpers/notes_helpers.rb: destroy_conditionally!
    "DELETE /projects/{id}/merge_requests/{merge_request_iid}/notes/{note_id}": [204],
    "POST /projects/{id}/repository/commits/{sha}/comments": [201],  # lib/api/commits.rb: present in a POST
    "POST /projects/{id}/statuses/{sha}": [201],  # lib/api/commit_statuses.rb: present in a POST
    "POST /projects/{id}/repository/commits": [201],  # lib/api/commits.rb: present in a POST
}
# Endpoints documented as a single object that GitLab (and gitrs) answer with an array.
ARRAY_RESPONSES = {"GET /projects/{id}/repository/tree", "GET /projects/{id}/repository/files/{file_path}/blame"}
# Endpoints whose 2xx body is not JSON (files, archives, logs).
RAW = {
    "GET /projects/{id}/repository/files/{file_path}/raw", "GET /projects/{id}/repository/blobs/{sha}/raw",
    "GET /projects/{id}/repository/archive", "GET /projects/{id}/jobs/{job_id}/trace", "GET /projects/{id}/jobs/{job_id}/artifacts",
    "GET /projects/{id}/avatar",
}


def load_openapi(path):
    if not path:
        cache = os.path.join(os.path.dirname(os.path.abspath(__file__)), ".openapi_v3.yaml")
        if not os.path.exists(cache):
            urllib.request.urlretrieve(OPENAPI_URL, cache)
        path = cache
    with open(path) as f:
        return yaml.safe_load(f)


SPEC = load_openapi(sys.argv[1] if len(sys.argv) > 1 else None)
SCHEMAS = SPEC["components"]["schemas"]


def norm(p):
    import re
    return re.sub(r"\{[^}]+\}", "{}", p)


OPS = {}
for p, ops in SPEC["paths"].items():
    for m, op in ops.items():
        OPS[(m.upper(), norm(p))] = op

failures = []
checked = []


def type_ok(value, t):
    if value is None:
        return True
    return {
        "integer": isinstance(value, int) and not isinstance(value, bool),
        "number": isinstance(value, (int, float)) and not isinstance(value, bool),
        "string": isinstance(value, str),
        "boolean": isinstance(value, bool),
        "array": isinstance(value, list),
        "object": isinstance(value, dict),
    }.get(t, True)


def check_value(value, schema, where, owner=None, field=None):
    if value is None:
        return
    if "$ref" in schema:
        name = schema["$ref"].split("/")[-1]
        check_object(value, name, where)
        return
    t = schema.get("type")
    if owner and field and f"{owner}.{field}" in KNOWN_DEVIATIONS:
        t = KNOWN_DEVIATIONS[f"{owner}.{field}"]
    if t and not type_ok(value, t):
        failures.append(f"{where}: expected {t}, got {type(value).__name__} ({json.dumps(value)[:60]})")
        return
    if t == "array" and isinstance(value, list) and "items" in schema:
        for i, item in enumerate(value[:20]):
            check_value(item, schema["items"], f"{where}[{i}]")


def check_object(value, name, where):
    schema = SCHEMAS[name]
    if not isinstance(value, dict):
        failures.append(f"{where}: expected object {name}, got {type(value).__name__}")
        return
    for k, v in value.items():
        prop = (schema.get("properties") or {}).get(k)
        if prop is None:
            continue
        check_value(v, prop, f"{where}.{k}", name, k)


def request(method, path, data=None, token=TOKEN, form=False, raw=False, files=None):
    url = (BASE if path.startswith("/-/") else API) + path  # /-/... are gitrs' internal endpoints
    headers = {"PRIVATE-TOKEN": token}
    body = None
    if files:
        boundary = "gitrs-validate-boundary"
        name, content, field = (*files, "file")[:3]
        body = (f"--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{name}\"\r\n"
                f"Content-Type: application/octet-stream\r\n\r\n").encode() + content + f"\r\n--{boundary}--\r\n".encode()
        headers["Content-Type"] = f"multipart/form-data; boundary={boundary}"
    elif data is not None:
        body = json.dumps(data).encode()
        headers["Content-Type"] = "application/json"
    req = urllib.request.Request(url, data=body, method=method, headers=headers)
    try:
        with urllib.request.urlopen(req, context=CTX) as r:
            content = r.read()
            status = r.status
    except urllib.error.HTTPError as e:
        content = e.read()
        status = e.code
    if raw:
        return status, content
    try:
        return status, json.loads(content) if content else None
    except json.JSONDecodeError:
        return status, content


def call(method, template, path, data=None, token=TOKEN, files=None):
    """Calls an Appendix A endpoint and validates the answer. Returns the decoded body."""
    key = (method, norm("/api/v4" + template))
    op = OPS.get(key)
    label = f"{method} {template}"
    checked.append(label)
    if op is None:
        failures.append(f"{label}: not in the OpenAPI document")
        return None
    raw = label in RAW
    status, body = request(method, path, data, token=token, raw=raw, files=files)
    ok_codes = STATUS_DEVIATIONS.get(label) or [int(c) for c in op["responses"] if c.startswith("2")]
    if status not in ok_codes:
        failures.append(f"{label}: status {status} (documented {ok_codes}) body={str(body)[:200]}")
        return body
    if raw:
        return body
    resp = op["responses"].get(str(status), {})
    schema = (resp.get("content", {}).get("application/json", {}) or {}).get("schema")
    if schema is None:
        return body
    if label in ARRAY_RESPONSES:
        if not isinstance(body, list):
            failures.append(f"{label}: expected array")
        else:
            for i, item in enumerate(body[:20]):
                check_value(item, schema, f"{label}[{i}]")
        return body
    if schema.get("type") == "array":
        if not isinstance(body, list):
            failures.append(f"{label}: expected array, got {type(body).__name__}")
            return body
        for i, item in enumerate(body[:20]):
            check_value(item, schema["items"], f"{label}[{i}]")
    else:
        check_value(body, schema, label)
    return body


def q(s):
    return urllib.parse.quote(str(s), safe="")


def main():
    stamp = str(int(time.time()))
    # Instance, user, users, namespaces.
    call("GET", "/version", "/version")
    call("POST", "/markdown", "/markdown", {"text": "Hello **world** #1", "gfm": True})
    me = call("GET", "/user", "/user")
    call("GET", "/users", "/users")
    other = request("GET", "/user", token=TOKEN2)[1]  # the second user, who later assigns an issue
    call("GET", "/users/{id}", f"/users/{other['id']}")
    call("GET", "/namespaces", "/namespaces")
    call("GET", "/namespaces/{id}", f"/namespaces/{me['id']}")
    call("GET", "/personal_access_tokens", "/personal_access_tokens")
    call("GET", "/personal_access_tokens/self", "/personal_access_tokens/self")

    # Project with content.
    p = call("POST", "/projects", "/projects", {"name": f"OpenAPI check {stamp}", "initialize_with_readme": True, "description": "validation"})
    pid = p["id"]
    P = f"/projects/{pid}"
    call("GET", "/projects", "/projects?membership=true")
    call("GET", "/users/{user_id}/projects", f"/users/{me['id']}/projects")
    call("GET", "/projects/{id}", P)
    call("PUT", "/projects/{id}", P, {"description": "validated", "only_allow_merge_if_all_discussions_are_resolved": False})
    up = call("POST", "/projects/{id}/uploads", f"{P}/uploads", files=("notes.txt", b"attached file"))
    # Avatars: the user's through GitLab's API, the project's through gitrs' internal endpoint.
    png = (b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x02\x00\x00\x00\x90wS\xde"
           b"\x00\x00\x00\x0cIDATx\x9cc\xf8\xcf\xc0\x00\x00\x03\x01\x01\x00\xc9\xfe\x92\xef\x00\x00\x00\x00IEND\xaeB`\x82")
    call("PUT", "/user/avatar", "/user/avatar", files=("avatar.png", png, "avatar"))
    request("PUT", f"/-/projects/{pid}/avatar", files=("avatar.png", png, "avatar"))
    call("GET", "/projects/{id}/avatar", f"{P}/avatar")

    # Members.
    call("POST", "/projects/{id}/members", f"{P}/members", {"user_id": other["id"], "access_level": 30})
    call("GET", "/projects/{id}/members", f"{P}/members")
    call("GET", "/projects/{id}/members/all", f"{P}/members/all")
    call("GET", "/projects/{id}/members/{user_id}", f"{P}/members/{other['id']}")
    call("PUT", "/projects/{id}/members/{user_id}", f"{P}/members/{other['id']}", {"access_level": 30})

    # Protected branches, variables, hooks.
    call("POST", "/projects/{id}/protected_branches", f"{P}/protected_branches", {"name": "release/*", "push_access_level": 40})
    call("GET", "/projects/{id}/protected_branches", f"{P}/protected_branches")
    call("GET", "/projects/{id}/protected_branches/{name}", f"{P}/protected_branches/{q('release/*')}")
    call("DELETE", "/projects/{id}/protected_branches/{name}", f"{P}/protected_branches/{q('release/*')}")
    call("POST", "/projects/{id}/variables", f"{P}/variables", {"key": "SECRET_TOKEN", "value": "s3cr3t-value", "masked": True})
    call("GET", "/projects/{id}/variables", f"{P}/variables")
    call("GET", "/projects/{id}/variables/{key}", f"{P}/variables/SECRET_TOKEN")
    call("PUT", "/projects/{id}/variables/{key}", f"{P}/variables/SECRET_TOKEN", {"value": "an0ther-secret", "protected": True})
    call("DELETE", "/projects/{id}/variables/{key}", f"{P}/variables/SECRET_TOKEN")
    h = call("POST", "/projects/{id}/hooks", f"{P}/hooks", {"url": "https://example.invalid/hook", "issues_events": True, "token": "t"})
    call("GET", "/projects/{id}/hooks", f"{P}/hooks")
    call("GET", "/projects/{id}/hooks/{hook_id}", f"{P}/hooks/{h['id']}")
    call("PUT", "/projects/{id}/hooks/{hook_id}", f"{P}/hooks/{h['id']}", {"push_events": False})
    call("DELETE", "/projects/{id}/hooks/{hook_id}", f"{P}/hooks/{h['id']}")

    # Repository: branches, tags, a CI config, commits.
    call("POST", "/projects/{id}/repository/branches", f"{P}/repository/branches", {"branch": "feature-x", "ref": "main"})
    call("GET", "/projects/{id}/repository/branches", f"{P}/repository/branches")
    call("GET", "/projects/{id}/repository/branches/{branch}", f"{P}/repository/branches/feature-x")
    call("POST", "/projects/{id}/repository/tags", f"{P}/repository/tags", {"tag_name": "v1.0", "ref": "main", "message": "first"})
    call("GET", "/projects/{id}/repository/tags", f"{P}/repository/tags")
    call("GET", "/projects/{id}/repository/tags/{tag_name}", f"{P}/repository/tags/v1.0")
    call("GET", "/projects/{id}/repository/tree", f"{P}/repository/tree")
    call("GET", "/projects/{id}/repository/files/{file_path}", f"{P}/repository/files/README.md?ref=main")
    call("GET", "/projects/{id}/repository/files/{file_path}/raw", f"{P}/repository/files/README.md/raw?ref=main")
    call("GET", "/projects/{id}/repository/files/{file_path}/blame", f"{P}/repository/files/README.md/blame?ref=main")
    commits = call("GET", "/projects/{id}/repository/commits", f"{P}/repository/commits")
    sha = commits[0]["id"]
    tree = request("GET", f"{P}/repository/tree")[1]
    call("GET", "/projects/{id}/repository/blobs/{sha}/raw", f"{P}/repository/blobs/{tree[0]['id']}/raw")
    call("GET", "/projects/{id}/repository/commits/{sha}", f"{P}/repository/commits/{sha}")
    call("GET", "/projects/{id}/repository/commits/{sha}/diff", f"{P}/repository/commits/{sha}/diff")
    call("POST", "/projects/{id}/repository/commits/{sha}/comments", f"{P}/repository/commits/{sha}/comments", {"note": "nice", "path": "README.md", "line": 1, "line_type": "new"})
    call("GET", "/projects/{id}/repository/commits/{sha}/comments", f"{P}/repository/commits/{sha}/comments")
    call("POST", "/projects/{id}/statuses/{sha}", f"{P}/statuses/{sha}", {"state": "success", "name": "external", "target_url": "https://ci.example.invalid/1"})
    call("GET", "/projects/{id}/repository/compare", f"{P}/repository/compare?from=main&to=feature-x")
    call("GET", "/projects/{id}/repository/archive", f"{P}/repository/archive.zip?sha=main")
    call("GET", "/projects/{id}/languages", f"{P}/languages")
    # Writing files: single-file API, then several actions in one commit (on feature-x).
    F = f"{P}/repository/files"
    call("POST", "/projects/{id}/repository/files/{file_path}", f"{F}/docs%2Fnew.md", {"branch": "feature-x", "content": "# New\n", "commit_message": "Add docs/new.md"})
    call("PUT", "/projects/{id}/repository/files/{file_path}", f"{F}/docs%2Fnew.md", {"branch": "feature-x", "content": "# Changed\n", "commit_message": "Update docs/new.md"})
    call("POST", "/projects/{id}/repository/commits", f"{P}/repository/commits", {"branch": "feature-x", "commit_message": "Move and add", "actions": [
        {"action": "move", "previous_path": "docs/new.md", "file_path": "docs/moved.md"},
        {"action": "create", "file_path": "bin/run.sh", "content": "IyEvYmluL3NoCg==", "encoding": "base64", "execute_filemode": True}]})
    call("DELETE", "/projects/{id}/repository/files/{file_path}", f"{F}/docs%2Fmoved.md", {"branch": "feature-x", "commit_message": "Remove docs/moved.md"})

    # Labels, milestones, issues, notes, todos.
    lab = call("POST", "/projects/{id}/labels", f"{P}/labels", {"name": "bug", "color": "#d9534f"})
    call("GET", "/projects/{id}/labels", f"{P}/labels?with_counts=true")
    call("GET", "/projects/{id}/labels/{label_id}", f"{P}/labels/{lab['id']}")
    call("PUT", "/projects/{id}/labels/{label_id}", f"{P}/labels/{lab['id']}", {"description": "Something broken"})
    ms = call("POST", "/projects/{id}/milestones", f"{P}/milestones", {"title": "v1", "due_date": "2030-01-01"})
    call("GET", "/projects/{id}/milestones", f"{P}/milestones")
    call("GET", "/projects/{id}/milestones/{milestone_id}", f"{P}/milestones/{ms['id']}")
    call("PUT", "/projects/{id}/milestones/{milestone_id}", f"{P}/milestones/{ms['id']}", {"description": "first"})
    issue = call("POST", "/projects/{id}/issues", f"{P}/issues", {"title": "Broken", "description": "see " + up["markdown"], "labels": "bug", "milestone_id": ms["id"], "assignee_ids": [other["id"]]})
    iid = issue["iid"]
    call("GET", "/projects/{id}/issues", f"{P}/issues")
    call("GET", "/issues", "/issues?scope=all")
    call("GET", "/projects/{id}/issues/{issue_iid}", f"{P}/issues/{iid}")
    call("PUT", "/projects/{id}/issues/{issue_iid}", f"{P}/issues/{iid}", {"state_event": "close"})
    note = call("POST", "/projects/{id}/issues/{issue_iid}/notes", f"{P}/issues/{iid}/notes", {"body": "A comment"})
    call("GET", "/projects/{id}/issues/{issue_iid}/notes", f"{P}/issues/{iid}/notes")
    call("GET", "/projects/{id}/issues/{issue_iid}/notes/{note_id}", f"{P}/issues/{iid}/notes/{note['id']}")
    call("PUT", "/projects/{id}/issues/{issue_iid}/notes/{note_id}", f"{P}/issues/{iid}/notes/{note['id']}", {"body": "Edited"})
    call("DELETE", "/projects/{id}/issues/{issue_iid}/notes/{note_id}", f"{P}/issues/{iid}/notes/{note['id']}")
    # A todo for the admin: the second user assigns them an issue.
    request("POST", f"{P}/issues", {"title": "For you", "assignee_ids": [me["id"]]}, token=TOKEN2)
    todos = call("GET", "/todos", "/todos")
    if todos:
        call("POST", "/todos/{id}/mark_as_done", f"/todos/{todos[0]['id']}/mark_as_done")
    call("POST", "/todos/mark_as_done", "/todos/mark_as_done")

    # Merge request lifecycle.
    mr = call("POST", "/projects/{id}/merge_requests", f"{P}/merge_requests", {"source_branch": "feature-x", "target_branch": "main", "title": "Add feature", "description": "Closes #1"})
    if mr and "iid" in mr:
        M = f"{P}/merge_requests/{mr['iid']}"
        call("GET", "/projects/{id}/merge_requests", f"{P}/merge_requests")
        call("GET", "/merge_requests", "/merge_requests?scope=all")
        call("GET", "/projects/{id}/merge_requests/{merge_request_iid}", M)
        call("PUT", "/projects/{id}/merge_requests/{merge_request_iid}", M, {"description": "Closes #1 (edited)", "labels": "bug"})
        call("GET", "/projects/{id}/merge_requests/{merge_request_iid}/commits", f"{M}/commits")
        call("GET", "/projects/{id}/merge_requests/{merge_request_iid}/diffs", f"{M}/diffs")
        call("GET", "/projects/{id}/merge_requests/{merge_request_iid}/pipelines", f"{M}/pipelines")
        call("POST", "/projects/{id}/merge_requests/{merge_request_iid}/approve", f"{M}/approve")
        call("GET", "/projects/{id}/merge_requests/{merge_request_iid}/approvals", f"{M}/approvals")
        call("POST", "/projects/{id}/merge_requests/{merge_request_iid}/unapprove", f"{M}/unapprove")
        n = call("POST", "/projects/{id}/merge_requests/{merge_request_iid}/notes", f"{M}/notes", {"body": "LGTM"})
        call("GET", "/projects/{id}/merge_requests/{merge_request_iid}/notes", f"{M}/notes")
        call("GET", "/projects/{id}/merge_requests/{merge_request_iid}/notes/{note_id}", f"{M}/notes/{n['id']}")
        call("PUT", "/projects/{id}/merge_requests/{merge_request_iid}/notes/{note_id}", f"{M}/notes/{n['id']}", {"body": "LGTM!"})
        call("DELETE", "/projects/{id}/merge_requests/{merge_request_iid}/notes/{note_id}", f"{M}/notes/{n['id']}")
        d = call("POST", "/projects/{id}/merge_requests/{merge_request_iid}/discussions", f"{M}/discussions", {"body": "Question?"})
        call("POST", "/projects/{id}/merge_requests/{merge_request_iid}/discussions/{discussion_id}/notes", f"{M}/discussions/{d['id']}/notes", {"body": "Answer."})
        call("PUT", "/projects/{id}/merge_requests/{merge_request_iid}/discussions/{discussion_id}", f"{M}/discussions/{d['id']}?resolved=true")
        call("GET", "/projects/{id}/merge_requests/{merge_request_iid}/discussions", f"{M}/discussions")
        call("PUT", "/projects/{id}/merge_requests/{merge_request_iid}/merge", f"{M}/merge")
        # A second MR to delete.
        request("POST", f"{P}/repository/branches", {"branch": "to-delete", "ref": "main"})
        mr2 = request("POST", f"{P}/merge_requests", {"source_branch": "to-delete", "target_branch": "main", "title": "Throwaway"})[1]
        if isinstance(mr2, dict) and "iid" in mr2:
            call("DELETE", "/projects/{id}/merge_requests/{merge_request_iid}", f"{P}/merge_requests/{mr2['iid']}")
        else:
            failures.append(f"setup: could not create the MR to delete: {mr2}")

    # CI: GITRS_CI_PROJECT/GITRS_CI_REF name a ref whose .gitlab-ci.yml has artifacts and a manual job.
    ci_pid = int(os.environ.get("GITRS_CI_PROJECT", "0")) or pid
    C = f"/projects/{ci_pid}"
    ref = os.environ.get("GITRS_CI_REF", "main")
    pl = call("POST", "/projects/{id}/pipeline", f"{C}/pipeline", {"ref": ref})
    if isinstance(pl, dict) and "id" in pl:
        for _ in range(60):
            cur = request("GET", f"{C}/pipelines/{pl['id']}")[1]
            if cur.get("status") in ("success", "failed", "canceled", "skipped"):
                break
            time.sleep(2)
        call("GET", "/projects/{id}/pipelines", f"{C}/pipelines")
        call("GET", "/projects/{id}/pipelines/latest", f"{C}/pipelines/latest?ref={q(ref)}")
        call("GET", "/projects/{id}/pipelines/{pipeline_id}", f"{C}/pipelines/{pl['id']}")
        jobs = call("GET", "/projects/{id}/pipelines/{pipeline_id}/jobs", f"{C}/pipelines/{pl['id']}/jobs")
        call("GET", "/projects/{id}/jobs", f"{C}/jobs")
        call("GET", "/projects/{id}/repository/commits/{sha}/statuses", f"{C}/repository/commits/{cur['sha']}/statuses")
        if jobs:
            with_art = next((j for j in jobs if j.get("artifacts_file")), jobs[-1])
            call("GET", "/projects/{id}/jobs/{job_id}", f"{C}/jobs/{with_art['id']}")
            call("GET", "/projects/{id}/jobs/{job_id}/trace", f"{C}/jobs/{with_art['id']}/trace")
            call("GET", "/projects/{id}/jobs/{job_id}/artifacts", f"{C}/jobs/{with_art['id']}/artifacts")
            done = next(j for j in jobs if j["status"] in ("success", "failed", "canceled"))
            r = call("POST", "/projects/{id}/jobs/{job_id}/retry", f"{C}/jobs/{done['id']}/retry")
            if isinstance(r, dict) and "id" in r:
                call("POST", "/projects/{id}/jobs/{job_id}/cancel", f"{C}/jobs/{r['id']}/cancel")
        call("POST", "/projects/{id}/pipelines/{pipeline_id}/cancel", f"{C}/pipelines/{pl['id']}/cancel")
        call("POST", "/projects/{id}/pipelines/{pipeline_id}/retry", f"{C}/pipelines/{pl['id']}/retry")
        manual = next((j for j in jobs or [] if j["status"] == "manual"), None)
        if manual:
            call("POST", "/projects/{id}/jobs/{job_id}/play", f"{C}/jobs/{manual['id']}/play")
        call("POST", "/projects/{id}/pipelines/{pipeline_id}/cancel", f"{C}/pipelines/{pl['id']}/cancel")
        call("DELETE", "/projects/{id}/pipelines/{pipeline_id}", f"{C}/pipelines/{pl['id']}")

    # Runners (admin).
    rn = call("POST", "/user/runners", "/user/runners", {"runner_type": "instance_type", "description": "validate", "tag_list": "a,b"})
    call("GET", "/runners/all", "/runners/all")
    call("GET", "/runners/{id}", f"/runners/{rn['id']}")
    call("PUT", "/runners/{id}", f"/runners/{rn['id']}", {"paused": True, "tag_list": ["a", "c"]})
    call("DELETE", "/runners/{id}", f"/runners/{rn['id']}")

    # Releases.
    rel = call("POST", "/projects/{id}/releases", f"{P}/releases", {"tag_name": "v1.0", "name": "First", "description": "Notes"})
    call("GET", "/projects/{id}/releases", f"{P}/releases")
    call("GET", "/projects/{id}/releases/{tag_name}", f"{P}/releases/v1.0")
    call("PUT", "/projects/{id}/releases/{tag_name}", f"{P}/releases/v1.0", {"description": "Updated notes"})
    link = call("POST", "/projects/{id}/releases/{tag_name}/assets/links", f"{P}/releases/v1.0/assets/links", {"name": "binary", "url": "https://example.invalid/bin", "filepath": "/bin/app"})
    call("GET", "/projects/{id}/releases/{tag_name}/assets/links", f"{P}/releases/v1.0/assets/links")
    call("GET", "/projects/{id}/releases/{tag_name}/assets/links/{link_id}", f"{P}/releases/v1.0/assets/links/{link['id']}")
    call("PUT", "/projects/{id}/releases/{tag_name}/assets/links/{link_id}", f"{P}/releases/v1.0/assets/links/{link['id']}", {"link_type": "package"})
    call("DELETE", "/projects/{id}/releases/{tag_name}/assets/links/{link_id}", f"{P}/releases/v1.0/assets/links/{link['id']}")
    call("DELETE", "/projects/{id}/releases/{tag_name}", f"{P}/releases/v1.0")
    _ = rel

    call("GET", "/search", "/search?scope=issues&search=Broken")

    # Destructive calls last.
    call("DELETE", "/projects/{id}/repository/tags/{tag_name}", f"{P}/repository/tags/v1.0")
    request("POST", f"{P}/repository/branches", {"branch": "gone", "ref": "main"})
    call("DELETE", "/projects/{id}/repository/branches/{branch}", f"{P}/repository/branches/gone")
    call("DELETE", "/projects/{id}/milestones/{milestone_id}", f"{P}/milestones/{ms['id']}")
    call("DELETE", "/projects/{id}/labels/{label_id}", f"{P}/labels/{lab['id']}")
    call("DELETE", "/projects/{id}/issues/{issue_iid}", f"{P}/issues/{iid}")
    call("DELETE", "/projects/{id}/members/{user_id}", f"{P}/members/{other['id']}")
    tok = os.environ.get("GITRS_THROWAWAY_TOKEN_ID")
    if tok:
        call("DELETE", "/personal_access_tokens/{id}", f"/personal_access_tokens/{tok}")
    call("DELETE", "/projects/{id}", P)

    expected = [line.strip() for line in open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "endpoints.txt")) if line.strip()]
    missing = [e for e in expected if e not in set(checked)]
    print(f"endpoints exercised: {len(set(checked))} / {len(expected)}")
    for m in missing:
        print("NOT EXERCISED:", m)
    for f in failures:
        print("FAIL:", f)
    print("RESULT:", "ok" if not failures and not missing else f"{len(failures)} failures, {len(missing)} not exercised")
    sys.exit(1 if failures or missing else 0)


if __name__ == "__main__":
    main()
