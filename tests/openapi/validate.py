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

import base64
import hashlib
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
    # 2.0: ids GitLab documents as strings but returns as integers; floats documented as integers;
    # arrays documented as strings or objects; the pipeline coverage formatted '%.2f'
    # (app/presenters/ci/pipeline_presenter.rb).
    "APIEntitiesMilestone.group_id": "integer",
    "APIEntitiesMilestoneWithStats.group_id": "integer",
    "APIEntitiesGroup.parent_id": "integer",
    "APIEntitiesGroupDetail.parent_id": "integer",
    "APIEntitiesCiPipeline.coverage": "string",
    "APIEntitiesCiPipelineWithMetadata.coverage": "string",
    "TestCaseEntity.execution_time": "number",
    "TestSuiteEntity.total_time": "number",
    "TestReportEntity.total_time": "number",
    "TestSuiteSummaryEntity.total_time": "number",
    "TestReportSummaryEntity.test_suites": "array",
    "APIEntitiesPackage.tags": "array",
    "APIEntitiesPackageVersion.tags": "array",
}
# Status codes where the generated OpenAPI is wrong; the real code comes from GitLab 19.6's
# Grape source (no_content!/destroy_conditionally! give 204, `present` in a POST gives 201).
STATUS_DEVIATIONS = {
    "POST /todos/mark_as_done": [204],  # lib/api/todos.rb: no_content!
    "DELETE /projects/{id}/variables/{key}": [204],  # lib/api/ci/variables.rb: no_content!
    "DELETE /projects/{id}/labels/{label_id}": [204],  # lib/api/helpers/label_helpers.rb: destroy_conditionally!
    "DELETE /runners/{id}": [204],  # lib/api/ci/runners.rb: destroy_conditionally!
    "DELETE /projects/{id}/runners/{runner_id}": [204],  # lib/api/ci/runners.rb: destroy_conditionally!
    "DELETE /projects/{id}/environments/{environment_id}": [204],  # lib/api/environments.rb: destroy_conditionally!
    "POST /projects/{id}/environments/{environment_id}/stop": [200],  # lib/api/environments.rb: status 200
    "POST /projects/{id}/pipeline_schedules/{pipeline_schedule_id}/take_ownership": [200, 201],  # 200 when already owned
    "DELETE /groups/{id}/variables/{key}": [204],  # lib/api/group_variables.rb: destroy_conditionally!
    "DELETE /snippets/{id}": [204],  # lib/api/snippets.rb: destroy_conditionally!
    "DELETE /projects/{id}/boards/{board_id}": [204],  # lib/api/boards_responses.rb: destroy_conditionally!
    "DELETE /projects/{id}/boards/{board_id}/lists/{list_id}": [204],  # same file
    "DELETE /user/keys/{key_id}": [204],  # lib/api/users.rb: destroy_conditionally!
    "DELETE /projects/{id}/merge_requests/{merge_request_iid}/draft_notes/{draft_note_id}": [204],  # lib/api/draft_notes.rb: status 204
    "POST /projects/{id}/repository/commits/{sha}/cherry_pick": [201],  # lib/api/commits.rb: present in a POST
    "POST /projects/{id}/repository/commits/{sha}/revert": [201],  # same
    "DELETE /projects/{id}/registry/repositories/{repository_id}": [202],  # project_container_repositories.rb: status :accepted
    "DELETE /projects/{id}/registry/repositories/{repository_id}/tags/{tag_name}": [200],  # same file: status :ok
    "DELETE /projects/{id}/issues/{issue_iid}/notes/{note_id}": [204],  # helpers/notes_helpers.rb: destroy_conditionally!
    "DELETE /projects/{id}/merge_requests/{merge_request_iid}/notes/{note_id}": [204],
    "POST /projects/{id}/repository/commits/{sha}/comments": [201],  # lib/api/commits.rb: present in a POST
    "POST /projects/{id}/statuses/{sha}": [201],  # lib/api/commit_statuses.rb: present in a POST
    "POST /projects/{id}/repository/commits": [201],  # lib/api/commits.rb: present in a POST
}
# Endpoints documented as a single object that GitLab (and gitrs) answer with an array.
ARRAY_RESPONSES = {"GET /projects/{id}/repository/tree", "GET /projects/{id}/repository/files/{file_path}/blame",
                   "GET /projects/{id}/repository/contributors", "PUT /suggestions/batch_apply"}
# Endpoints whose 2xx body is not JSON (files, archives, logs).
RAW = {
    "GET /projects/{id}/repository/files/{file_path}/raw", "GET /projects/{id}/repository/blobs/{sha}/raw",
    "GET /projects/{id}/repository/archive", "GET /projects/{id}/jobs/{job_id}/trace", "GET /projects/{id}/jobs/{job_id}/artifacts",
    "GET /projects/{id}/avatar", "GET /projects/{id}/jobs/{job_id}/artifacts/{artifact_path}",
    "GET /projects/{id}/jobs/artifacts/{ref_name}/download", "GET /projects/{id}/jobs/artifacts/{ref_name}/raw/{artifact_path}",
    "GET /snippets/{id}/raw", "GET /projects/{id}/snippets/{snippet_id}/raw",
    "GET /projects/{id}/packages/generic/{package_name}/{package_version}/{file_name}",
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
        # A field documented as one object that GitLab returns as a list of them.
        if owner and field and KNOWN_DEVIATIONS.get(f"{owner}.{field}") == "array" and isinstance(value, list):
            for i, item in enumerate(value[:20]):
                check_object(item, name, f"{where}[{i}]")
            return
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


def registry_push(username, image):
    """Pushes a one-layer image to gitrs' OCI registry (`/v2/`) as `image:v1`."""
    auth = "Basic " + base64.b64encode(f"{username}:{TOKEN}".encode()).decode()
    def put(path, body, ctype, method="PUT"):
        req = urllib.request.Request(BASE + path, data=body, method=method, headers={"Authorization": auth, "Content-Type": ctype})
        with urllib.request.urlopen(req, context=CTX) as r:
            return r.status
    descs = []
    for blob in (b"{}", b"validate-layer"):
        d = "sha256:" + hashlib.sha256(blob).hexdigest()
        put(f"/v2/{image}/blobs/uploads/?digest={d}", blob, "application/octet-stream", "POST")
        descs.append({"mediaType": "application/octet-stream", "digest": d, "size": len(blob)})
    manifest = {"schemaVersion": 2, "mediaType": "application/vnd.oci.image.manifest.v1+json",
                "config": {**descs[0], "mediaType": "application/vnd.oci.image.config.v1+json"},
                "layers": [{**descs[1], "mediaType": "application/vnd.oci.image.layer.v1.tar"}]}
    return put(f"/v2/{image}/manifests/v1", json.dumps(manifest).encode(), "application/vnd.oci.image.manifest.v1+json")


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
    elif isinstance(data, bytes):  # a raw body (generic packages)
        body = data
        headers["Content-Type"] = "application/octet-stream"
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
        # The author may not approve (1.3, GitLab's default): the second user, a Developer, does.
        call("POST", "/projects/{id}/merge_requests/{merge_request_iid}/approve", f"{M}/approve", token=TOKEN2)
        call("GET", "/projects/{id}/merge_requests/{merge_request_iid}/approvals", f"{M}/approvals")
        call("POST", "/projects/{id}/merge_requests/{merge_request_iid}/unapprove", f"{M}/unapprove", token=TOKEN2)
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
        # SPEC-EVOLUTIVA phase 5 (1.5): test reports, bridges, the artifact browser.
        call("GET", "/projects/{id}/pipelines/{pipeline_id}/test_report", f"{C}/pipelines/{pl['id']}/test_report")
        call("GET", "/projects/{id}/pipelines/{pipeline_id}/test_report_summary", f"{C}/pipelines/{pl['id']}/test_report_summary")
        call("GET", "/projects/{id}/pipelines/{pipeline_id}/bridges", f"{C}/pipelines/{pl['id']}/bridges")
        if jobs and with_art.get("artifacts_file"):
            tree = call("GET", "/projects/{id}/jobs/{job_id}/artifacts/tree", f"{C}/jobs/{with_art['id']}/artifacts/tree?recursive=true")
            blob = next((e for e in tree or [] if e.get("type") == "blob"), None)
            if blob:
                call("GET", "/projects/{id}/jobs/{job_id}/artifacts/{artifact_path}", f"{C}/jobs/{with_art['id']}/artifacts/{blob['path']}")
                call("GET", "/projects/{id}/jobs/artifacts/{ref_name}/raw/{artifact_path}", f"{C}/jobs/artifacts/{q(ref)}/raw/{blob['path']}?job={q(with_art['name'])}")
            else:
                failures.append("artifacts/tree: no file in the artifacts of the job")
            call("GET", "/projects/{id}/jobs/artifacts/{ref_name}/download", f"{C}/jobs/artifacts/{q(ref)}/download?job={q(with_art['name'])}")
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

    # SPEC-EVOLUTIVA phase 1 (1.1): reactions, threads, links, statistics, templates, boards, todos.
    I = f"{P}/issues/{iid}"
    aw = call("POST", "/projects/{id}/issues/{issue_iid}/award_emoji", f"{I}/award_emoji", {"name": "thumbsup"})
    call("GET", "/projects/{id}/issues/{issue_iid}/award_emoji", f"{I}/award_emoji")
    call("GET", "/projects/{id}/issues/{issue_iid}/award_emoji/{award_id}", f"{I}/award_emoji/{aw['id']}")
    call("DELETE", "/projects/{id}/issues/{issue_iid}/award_emoji/{award_id}", f"{I}/award_emoji/{aw['id']}")
    n2 = request("POST", f"{I}/notes", {"body": "react to me"})[1]
    naw = call("POST", "/projects/{id}/issues/{issue_iid}/notes/{note_id}/award_emoji", f"{I}/notes/{n2['id']}/award_emoji", {"name": "tada"})
    call("GET", "/projects/{id}/issues/{issue_iid}/notes/{note_id}/award_emoji", f"{I}/notes/{n2['id']}/award_emoji")
    call("GET", "/projects/{id}/issues/{issue_iid}/notes/{note_id}/award_emoji/{award_id}", f"{I}/notes/{n2['id']}/award_emoji/{naw['id']}")
    call("DELETE", "/projects/{id}/issues/{issue_iid}/notes/{note_id}/award_emoji/{award_id}", f"{I}/notes/{n2['id']}/award_emoji/{naw['id']}")
    mrs = request("GET", f"{P}/merge_requests?state=all")[1]
    if mrs:
        MR = f"{P}/merge_requests/{mrs[0]['iid']}"
        maw = call("POST", "/projects/{id}/merge_requests/{merge_request_iid}/award_emoji", f"{MR}/award_emoji", {"name": "rocket"})
        call("GET", "/projects/{id}/merge_requests/{merge_request_iid}/award_emoji", f"{MR}/award_emoji")
        call("GET", "/projects/{id}/merge_requests/{merge_request_iid}/award_emoji/{award_id}", f"{MR}/award_emoji/{maw['id']}")
        call("DELETE", "/projects/{id}/merge_requests/{merge_request_iid}/award_emoji/{award_id}", f"{MR}/award_emoji/{maw['id']}")
        mn = request("POST", f"{MR}/notes", {"body": "react"})[1]
        mnaw = call("POST", "/projects/{id}/merge_requests/{merge_request_iid}/notes/{note_id}/award_emoji", f"{MR}/notes/{mn['id']}/award_emoji", {"name": "eyes"})
        call("GET", "/projects/{id}/merge_requests/{merge_request_iid}/notes/{note_id}/award_emoji", f"{MR}/notes/{mn['id']}/award_emoji")
        call("GET", "/projects/{id}/merge_requests/{merge_request_iid}/notes/{note_id}/award_emoji/{award_id}", f"{MR}/notes/{mn['id']}/award_emoji/{mnaw['id']}")
        call("DELETE", "/projects/{id}/merge_requests/{merge_request_iid}/notes/{note_id}/award_emoji/{award_id}", f"{MR}/notes/{mn['id']}/award_emoji/{mnaw['id']}")
        call("POST", "/projects/{id}/merge_requests/{merge_request_iid}/todo", f"{MR}/todo")
    d = call("POST", "/projects/{id}/issues/{noteable_id}/discussions", f"{I}/discussions", {"body": "A thread"})
    call("GET", "/projects/{id}/issues/{noteable_id}/discussions", f"{I}/discussions")
    call("POST", "/projects/{id}/issues/{noteable_id}/discussions/{discussion_id}/notes", f"{I}/discussions/{d['id']}/notes", {"body": "A reply"})
    other_issue = request("POST", f"{P}/issues", {"title": "Blocked one"})[1]
    lk = call("POST", "/projects/{id}/issues/{issue_iid}/links", f"{I}/links", {"target_project_id": str(pid), "target_issue_iid": other_issue["iid"], "link_type": "blocks"})
    links = call("GET", "/projects/{id}/issues/{issue_iid}/links", f"{I}/links")
    call("GET", "/projects/{id}/issues/{issue_iid}/links/{issue_link_id}", f"{I}/links/{links[0]['issue_link_id']}")
    call("DELETE", "/projects/{id}/issues/{issue_iid}/links/{issue_link_id}", f"{I}/links/{links[0]['issue_link_id']}")
    _ = lk
    call("GET", "/projects/{id}/issues/{issue_iid}/related_merge_requests", f"{I}/related_merge_requests")
    call("GET", "/projects/{id}/issues/{issue_iid}/closed_by", f"{I}/closed_by")
    call("PUT", "/projects/{id}/issues/{issue_iid}/reorder", f"{P}/issues/{other_issue['iid']}/reorder", {"move_after_id": issue["id"]})
    call("POST", "/projects/{id}/issues/{issue_iid}/todo", f"{P}/issues/{other_issue['iid']}/todo")
    call("GET", "/projects/{id}/issues_statistics", f"{P}/issues_statistics?labels=bug")
    call("GET", "/issues_statistics", "/issues_statistics?scope=all")
    call("GET", "/projects/{id}/templates/{type}", f"{P}/templates/issues")
    request("POST", f"{P}/repository/files/{q('.gitlab/issue_templates/Bug.md')}", {"branch": "main", "content": "## Bug\n", "commit_message": "template"})
    call("GET", "/projects/{id}/templates/{type}/{name}", f"{P}/templates/issues/Bug")
    call("GET", "/projects/{id}/milestones/{milestone_id}/issues", f"{P}/milestones/{ms['id']}/issues")
    call("GET", "/projects/{id}/milestones/{milestone_id}/merge_requests", f"{P}/milestones/{ms['id']}/merge_requests")
    bd = call("POST", "/projects/{id}/boards", f"{P}/boards", {"name": "Development"})
    call("GET", "/projects/{id}/boards", f"{P}/boards")
    call("GET", "/projects/{id}/boards/{board_id}", f"{P}/boards/{bd['id']}")
    call("PUT", "/projects/{id}/boards/{board_id}", f"{P}/boards/{bd['id']}", {"hide_closed_list": True})
    bl = call("POST", "/projects/{id}/boards/{board_id}/lists", f"{P}/boards/{bd['id']}/lists", {"label_id": lab["id"]})
    call("GET", "/projects/{id}/boards/{board_id}/lists", f"{P}/boards/{bd['id']}/lists")
    call("GET", "/projects/{id}/boards/{board_id}/lists/{list_id}", f"{P}/boards/{bd['id']}/lists/{bl['id']}")
    call("PUT", "/projects/{id}/boards/{board_id}/lists/{list_id}", f"{P}/boards/{bd['id']}/lists/{bl['id']}", {"position": 0})
    call("DELETE", "/projects/{id}/boards/{board_id}/lists/{list_id}", f"{P}/boards/{bd['id']}/lists/{bl['id']}")
    call("DELETE", "/projects/{id}/boards/{board_id}", f"{P}/boards/{bd['id']}")
    # Internal (/-/) endpoints of phase 1: status only.
    for path in ["/-/emojis", f"/-/projects/{pid}/issues/{iid}/reactions", f"/-/projects/{pid}/issues/{iid}/description_versions",
                 f"/-/projects/{pid}/blocked_issues", "/-/todos/snoozed"]:
        st, _ = request("GET", path)
        if st != 200:
            failures.append(f"GET {path}: status {st}")

    # SPEC-EVOLUTIVA phase 2 (1.2): emails, keys, status, signatures.
    em = call("POST", "/user/emails", "/user/emails", {"email": f"validate-{stamp}@example.invalid"})
    call("GET", "/user/emails", "/user/emails")
    call("GET", "/user/emails/{email_id}", f"/user/emails/{em['id']}")
    call("DELETE", "/user/emails/{email_id}", f"/user/emails/{em['id']}")
    sshk = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOGk3c4/xYrbNlJQDGnfgP0GBZNiVnFeymLNrz9oTusT validate"
    key = call("POST", "/user/keys", "/user/keys", {"title": "validate", "key": sshk, "usage_type": "signing"})
    call("GET", "/user/keys", "/user/keys")
    call("GET", "/user/keys/{key_id}", f"/user/keys/{key['id']}")
    call("GET", "/users/{user_id}/keys", f"/users/{me['id']}/keys")
    call("DELETE", "/user/keys/{key_id}", f"/user/keys/{key['id']}")
    call("GET", "/user/gpg_keys", "/user/gpg_keys")
    call("GET", "/users/{id}/gpg_keys", f"/users/{me['id']}/gpg_keys")
    call("PUT", "/user/status", "/user/status", {"emoji": "coffee", "message": "validating"})
    call("GET", "/user/status", "/user/status")
    call("GET", "/users/{user_id}/status", f"/users/{me['id']}/status")
    st, _ = request("GET", f"{P}/repository/commits/{sha}/signature")
    checked.append("GET /projects/{id}/repository/commits/{sha}/signature")
    if st != 404:  # gitrs' own commits are unsigned
        failures.append(f"GET /projects/{{id}}/repository/commits/{{sha}}/signature: status {st} for an unsigned commit")

    # SPEC-EVOLUTIVA phase 3 (1.3): reviews, suggestions, rules, rebase, cherry-pick, revert.
    request("POST", f"{P}/repository/branches", {"branch": "review-x", "ref": "main"})
    request("POST", f"{P}/repository/files/review.txt", {"branch": "review-x", "content": "one\ntwo\nthree\n", "commit_message": "review file"})
    rmr = request("POST", f"{P}/merge_requests", {"source_branch": "review-x", "target_branch": "main", "title": "Review me", "reviewer_ids": [other["id"]]})[1]
    R = f"{P}/merge_requests/{rmr['iid']}"
    dn = call("POST", "/projects/{id}/merge_requests/{merge_request_iid}/draft_notes", f"{R}/draft_notes", {"note": "draft"})
    call("GET", "/projects/{id}/merge_requests/{merge_request_iid}/draft_notes", f"{R}/draft_notes")
    call("GET", "/projects/{id}/merge_requests/{merge_request_iid}/draft_notes/{draft_note_id}", f"{R}/draft_notes/{dn['id']}")
    call("PUT", "/projects/{id}/merge_requests/{merge_request_iid}/draft_notes/{draft_note_id}", f"{R}/draft_notes/{dn['id']}", {"note": "draft (edited)"})
    call("PUT", "/projects/{id}/merge_requests/{merge_request_iid}/draft_notes/{draft_note_id}/publish", f"{R}/draft_notes/{dn['id']}/publish")
    request("POST", f"{R}/draft_notes", {"note": "second draft"})
    call("POST", "/projects/{id}/merge_requests/{merge_request_iid}/draft_notes/bulk_publish", f"{R}/draft_notes/bulk_publish")
    gone = request("POST", f"{R}/draft_notes", {"note": "to delete"})[1]
    call("DELETE", "/projects/{id}/merge_requests/{merge_request_iid}/draft_notes/{draft_note_id}", f"{R}/draft_notes/{gone['id']}")
    call("GET", "/projects/{id}/merge_requests/{merge_request_iid}/reviewers", f"{R}/reviewers")
    call("GET", "/projects/{id}/merge_requests/{merge_request_iid}/approval_state", f"{R}/approval_state")
    rule = call("POST", "/projects/{id}/approval_rules", f"{P}/approval_rules", {"name": f"QA {stamp}", "approvals_required": 1, "user_ids": [other["id"]]})
    call("GET", "/projects/{id}/approval_rules", f"{P}/approval_rules")
    call("GET", "/projects/{id}/approval_rules/{approval_rule_id}", f"{P}/approval_rules/{rule['id']}")
    call("PUT", "/projects/{id}/approval_rules/{approval_rule_id}", f"{P}/approval_rules/{rule['id']}", {"approvals_required": 0})
    call("DELETE", "/projects/{id}/approval_rules/{approval_rule_id}", f"{P}/approval_rules/{rule['id']}")
    refs = request("GET", R)[1]["diff_refs"]
    for line, sugg in ((2, "TWO"), (3, "THREE")):
        pos = {"position_type": "text", "base_sha": refs["base_sha"], "start_sha": refs["start_sha"], "head_sha": refs["head_sha"],
               "new_path": "review.txt", "old_path": "review.txt", "new_line": line}
        request("POST", f"{R}/discussions", {"body": f"```suggestion\n{sugg}\n```", "position": pos})
    sids = [n["suggestions"][0]["id"] for d in request("GET", f"{R}/discussions")[1] for n in d["notes"] if n.get("suggestions")]
    call("PUT", "/suggestions/{id}/apply", f"/suggestions/{sids[0]}/apply", {})
    call("PUT", "/suggestions/batch_apply", "/suggestions/batch_apply", {"ids": sids[1:]})
    call("PUT", "/projects/{id}/merge_requests/{merge_request_iid}/rebase", f"{R}/rebase")
    # The MR's first commit (it adds review.txt) applies cleanly to main; later ones edit that file.
    rsha = request("GET", f"{R}/commits")[1][-1]["id"]
    request("POST", f"{P}/repository/branches", {"branch": "pick-x", "ref": "main"})
    pc = call("POST", "/projects/{id}/repository/commits/{sha}/cherry_pick", f"{P}/repository/commits/{rsha}/cherry_pick", {"branch": "pick-x"})
    if isinstance(pc, dict) and "id" in pc:
        call("POST", "/projects/{id}/repository/commits/{sha}/revert", f"{P}/repository/commits/{pc['id']}/revert", {"branch": "pick-x"})
    call("PATCH", "/projects/{id}/protected_branches/{name}", f"{P}/protected_branches/main", {"code_owner_approval_required": False})

    # SPEC-EVOLUTIVA phase 4 (1.4): contributors, forks, mirrors, code search.
    call("GET", "/projects/{id}/repository/contributors", f"{P}/repository/contributors")
    fk = call("POST", "/projects/{id}/fork", f"{P}/fork", {"path": f"fork-{stamp}", "name": f"Fork {stamp}"}, token=TOKEN2)
    call("GET", "/projects/{id}/forks", f"{P}/forks")
    if fk and "id" in fk:
        call("DELETE", "/projects/{id}/fork", f"/projects/{fk['id']}/fork", token=TOKEN2)
        request("DELETE", f"/projects/{fk['id']}", token=TOKEN2)
    rm = call("POST", "/projects/{id}/remote_mirrors", f"{P}/remote_mirrors", {"url": "https://mirror:secret@example.com/mirror.git", "enabled": False})
    call("GET", "/projects/{id}/remote_mirrors", f"{P}/remote_mirrors")
    if rm and "id" in rm:
        call("GET", "/projects/{id}/remote_mirrors/{mirror_id}", f"{P}/remote_mirrors/{rm['id']}")
        call("PUT", "/projects/{id}/remote_mirrors/{mirror_id}", f"{P}/remote_mirrors/{rm['id']}", {"only_protected_branches": True})
        call("POST", "/projects/{id}/remote_mirrors/{mirror_id}/sync", f"{P}/remote_mirrors/{rm['id']}/sync")
        call("DELETE", "/projects/{id}/remote_mirrors/{mirror_id}", f"{P}/remote_mirrors/{rm['id']}")
        if "secret" in json.dumps(rm):
            failures.append("remote mirror JSON shows the password")
    call("GET", "/projects/{id}/mirror/pull", f"{P}/mirror/pull")
    for path in [f"{P}/search?scope=blobs&search=README", f"{P}/search?scope=commits&search=Add", f"/-/projects/{pid}/logs_tree", f"/-/projects/{pid}/network"]:
        st, _ = request("GET", path if path.startswith("/-/") else path)
        if st != 200:
            failures.append(f"GET {path}: status {st}")

    call("GET", "/search", "/search?scope=issues&search=Broken")

    # SPEC-EVOLUTIVA phase 6 (2.0): package registry.
    G = f"{P}/packages/generic/validate/1.0.0/hello.txt"
    call("PUT", "/projects/{id}/packages/generic/{package_name}/{package_version}/{file_name}", G, b"hello package")
    got = call("GET", "/projects/{id}/packages/generic/{package_name}/{package_version}/{file_name}", G)
    if got != b"hello package":
        failures.append(f"generic package download: {got!r}")
    call("GET", "/projects/{id}/packages/cargo/config.json", f"{P}/packages/cargo/config.json")
    pkgs = call("GET", "/projects/{id}/packages", f"{P}/packages?package_type=generic")
    if pkgs:
        K = f"{P}/packages/{pkgs[0]['id']}"
        call("GET", "/projects/{id}/packages/{package_id}", K)
        pf = call("GET", "/projects/{id}/packages/{package_id}/package_files", f"{K}/package_files")
        if pf:
            call("DELETE", "/projects/{id}/packages/{package_id}/package_files/{package_file_id}", f"{K}/package_files/{pf[0]['id']}")
        call("DELETE", "/projects/{id}/packages/{package_id}", K)
    else:
        failures.append("packages: the generic package is not listed")

    # SPEC-EVOLUTIVA phase 6 (2.0): container registry.
    try:
        registry_push(me["username"], request("GET", P)[1]["path_with_namespace"].lower())
    except urllib.error.HTTPError as e:
        failures.append(f"registry push: {e.code} {e.read()[:200]}")
    repos = call("GET", "/projects/{id}/registry/repositories", f"{P}/registry/repositories?tags=true")
    if repos:
        R = f"{P}/registry/repositories/{repos[0]['id']}"
        call("GET", "/projects/{id}/registry/repositories/{repository_id}/tags", f"{R}/tags")
        call("GET", "/projects/{id}/registry/repositories/{repository_id}/tags/{tag_name}", f"{R}/tags/v1")
        call("DELETE", "/projects/{id}/registry/repositories/{repository_id}/tags/{tag_name}", f"{R}/tags/v1")
        call("DELETE", "/projects/{id}/registry/repositories/{repository_id}", R)
    else:
        failures.append("registry: no repository after the push")

    # SPEC-EVOLUTIVA phase 6 (2.0): groups, wiki, snippets.
    grp = call("POST", "/groups", "/groups", {"name": f"Group {stamp}", "path": f"grp-{stamp}", "visibility": "private"})
    if grp and "id" in grp:
        G = f"/groups/{grp['id']}"
        sub = call("POST", "/groups", "/groups", {"name": "Sub", "path": "sub", "parent_id": grp["id"], "visibility": "private"})
        call("GET", "/groups", "/groups")
        call("GET", "/groups/{id}", G)
        call("PUT", "/groups/{id}", G, {"description": "validated"})
        call("GET", "/groups/{id}/subgroups", f"{G}/subgroups")
        call("GET", "/groups/{id}/descendant_groups", f"{G}/descendant_groups")
        gp = request("POST", "/projects", {"name": "in-group", "namespace_id": sub["id"]})[1] if sub else None
        call("GET", "/groups/{id}/projects", f"{G}/projects?include_subgroups=true")
        call("GET", "/groups/{id}/issues", f"{G}/issues")
        call("GET", "/groups/{id}/merge_requests", f"{G}/merge_requests")
        call("GET", "/groups/{id}/runners", f"{G}/runners")
        call("POST", "/groups/{id}/members", f"{G}/members", {"user_id": other["id"], "access_level": 30})
        call("GET", "/groups/{id}/members", f"{G}/members")
        call("GET", "/groups/{id}/members/all", f"{G}/members/all")
        call("GET", "/groups/{id}/members/{user_id}", f"{G}/members/{other['id']}")
        call("PUT", "/groups/{id}/members/{user_id}", f"{G}/members/{other['id']}", {"access_level": 20})
        call("DELETE", "/groups/{id}/members/{user_id}", f"{G}/members/{other['id']}")
        call("POST", "/groups/{id}/variables", f"{G}/variables", {"key": "GV", "value": "x"})
        call("GET", "/groups/{id}/variables", f"{G}/variables")
        call("GET", "/groups/{id}/variables/{key}", f"{G}/variables/GV")
        call("PUT", "/groups/{id}/variables/{key}", f"{G}/variables/GV", {"value": "y"})
        call("DELETE", "/groups/{id}/variables/{key}", f"{G}/variables/GV")
        call("POST", "/groups/{id}/labels", f"{G}/labels", {"name": "grp-label", "color": "#123456"})
        call("GET", "/groups/{id}/labels", f"{G}/labels")
        call("POST", "/groups/{id}/milestones", f"{G}/milestones", {"title": "G1"})
        call("GET", "/groups/{id}/milestones", f"{G}/milestones")
        tp = request("POST", "/projects", {"name": f"transfer-{stamp}"})[1]
        if isinstance(tp, dict) and "id" in tp:
            call("PUT", "/projects/{id}/transfer", f"/projects/{tp['id']}/transfer", {"namespace": grp["id"]})
            request("DELETE", f"/projects/{tp['id']}")
        if isinstance(gp, dict) and "id" in gp:
            request("DELETE", f"/projects/{gp['id']}")
        if sub and "id" in sub:
            request("DELETE", f"/groups/{sub['id']}")
        call("DELETE", "/groups/{id}", G)
    call("POST", "/projects/{id}/wikis", f"{P}/wikis", {"title": "home", "content": "# Home"})
    call("GET", "/projects/{id}/wikis", f"{P}/wikis?with_content=1")
    call("GET", "/projects/{id}/wikis/{slug}", f"{P}/wikis/home")
    call("PUT", "/projects/{id}/wikis/{slug}", f"{P}/wikis/home", {"content": "# Home 2"})
    call("POST", "/projects/{id}/wikis/attachments", f"{P}/wikis/attachments", files=("note.txt", b"attached"))
    call("DELETE", "/projects/{id}/wikis/{slug}", f"{P}/wikis/home")
    sn = call("POST", "/snippets", "/snippets", {"title": "s", "visibility": "private", "files": [{"file_path": "a.txt", "content": "a"}]})
    call("GET", "/snippets", "/snippets")
    call("GET", "/snippets/public", "/snippets/public")
    if sn and "id" in sn:
        call("GET", "/snippets/{id}", f"/snippets/{sn['id']}")
        call("PUT", "/snippets/{id}", f"/snippets/{sn['id']}", {"title": "s2"})
        call("GET", "/snippets/{id}/raw", f"/snippets/{sn['id']}/raw")
        call("DELETE", "/snippets/{id}", f"/snippets/{sn['id']}")
    ps = call("POST", "/projects/{id}/snippets", f"{P}/snippets", {"title": "p", "visibility": "private", "file_name": "p.txt", "content": "p"})
    call("GET", "/projects/{id}/snippets", f"{P}/snippets")
    if ps and "id" in ps:
        call("GET", "/projects/{id}/snippets/{snippet_id}", f"{P}/snippets/{ps['id']}")
        call("PUT", "/projects/{id}/snippets/{snippet_id}", f"{P}/snippets/{ps['id']}", {"title": "p2"})
        call("GET", "/projects/{id}/snippets/{snippet_id}/raw", f"{P}/snippets/{ps['id']}/raw")
        call("DELETE", "/projects/{id}/snippets/{snippet_id}", f"{P}/snippets/{ps['id']}")

    # SPEC-EVOLUTIVA phase 5 (1.5): schedules, environments, deployments, project runners.
    sc = call("POST", "/projects/{id}/pipeline_schedules", f"{P}/pipeline_schedules", {"description": "nightly", "ref": "main", "cron": "0 3 * * *", "cron_timezone": "Europe/Rome", "active": False})
    call("GET", "/projects/{id}/pipeline_schedules", f"{P}/pipeline_schedules")
    if sc and "id" in sc:
        S = f"{P}/pipeline_schedules/{sc['id']}"
        call("GET", "/projects/{id}/pipeline_schedules/{pipeline_schedule_id}", S)
        call("PUT", "/projects/{id}/pipeline_schedules/{pipeline_schedule_id}", S, {"cron": "30 4 * * 1-5"})
        call("POST", "/projects/{id}/pipeline_schedules/{pipeline_schedule_id}/variables", f"{S}/variables", {"key": "MODE", "value": "full"})
        call("GET", "/projects/{id}/pipeline_schedules/{pipeline_schedule_id}/variables/{key}", f"{S}/variables/MODE")
        call("PUT", "/projects/{id}/pipeline_schedules/{pipeline_schedule_id}/variables/{key}", f"{S}/variables/MODE", {"value": "quick"})
        call("DELETE", "/projects/{id}/pipeline_schedules/{pipeline_schedule_id}/variables/{key}", f"{S}/variables/MODE")
        call("POST", "/projects/{id}/pipeline_schedules/{pipeline_schedule_id}/take_ownership", f"{S}/take_ownership")
        call("POST", "/projects/{id}/pipeline_schedules/{pipeline_schedule_id}/play", f"{S}/play")
        call("GET", "/projects/{id}/pipeline_schedules/{pipeline_schedule_id}/pipelines", f"{S}/pipelines")
        call("DELETE", "/projects/{id}/pipeline_schedules/{pipeline_schedule_id}", S)
    en = call("POST", "/projects/{id}/environments", f"{P}/environments", {"name": f"staging-{stamp}", "external_url": "https://staging.example.com", "tier": "staging"})
    call("GET", "/projects/{id}/environments", f"{P}/environments")
    if en and "id" in en:
        E = f"{P}/environments/{en['id']}"
        call("GET", "/projects/{id}/environments/{environment_id}", E)
        call("PUT", "/projects/{id}/environments/{environment_id}", E, {"external_url": "https://staging2.example.com"})
        call("POST", "/projects/{id}/environments/{environment_id}/stop", f"{E}/stop")
        call("DELETE", "/projects/{id}/environments/{environment_id}", E)
    deps = call("GET", "/projects/{id}/deployments", f"/projects/{ci_pid}/deployments")
    if deps:
        call("GET", "/projects/{id}/deployments/{deployment_id}", f"/projects/{ci_pid}/deployments/{deps[0]['id']}")
    else:
        failures.append("deployments: the CI ref made none (give one of its jobs an environment)")
    prn = call("POST", "/user/runners", "/user/runners", {"runner_type": "project_type", "project_id": ci_pid, "description": "validate-project"})
    if prn and "id" in prn:
        if ci_pid != pid:
            call("POST", "/projects/{id}/runners", f"{P}/runners", {"runner_id": prn["id"]})
            call("GET", "/projects/{id}/runners", f"{P}/runners")
            call("DELETE", "/projects/{id}/runners/{runner_id}", f"{P}/runners/{prn['id']}")
        else:
            failures.append("project runners: set GITRS_CI_PROJECT to a project other than the one under test")
        request("DELETE", f"/runners/{prn['id']}")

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
