#!/usr/bin/env python3
"""Seeds an instance for the spec §16 memory criteria: N projects (each with a git repository
and a README commit) and M issues spread across them, then touches a few pages so caches and the
DB pool are exercised.

  GITRS_URL=https://localhost:8443 GITRS_CA=ca.crt GITRS_TOKEN=<admin PAT> python3 seed.py 100 1000
"""

import json
import os
import ssl
import sys
import urllib.request

BASE = os.environ.get("GITRS_URL", "https://localhost:8443").rstrip("/") + "/api/v4"
CTX = ssl.create_default_context(cafile=os.environ.get("GITRS_CA"))
CTX.verify_flags &= ~ssl.VERIFY_X509_STRICT
TOKEN = os.environ["GITRS_TOKEN"]


def api(method, path, data=None):
    req = urllib.request.Request(BASE + path, method=method, headers={"PRIVATE-TOKEN": TOKEN, "Content-Type": "application/json"},
                                 data=json.dumps(data).encode() if data is not None else None)
    with urllib.request.urlopen(req, context=CTX) as r:
        return json.loads(r.read() or b"null")


def main():
    projects, issues = int(sys.argv[1]), int(sys.argv[2])
    ids = []
    for i in range(projects):
        p = api("POST", "/projects", {"name": f"seed-{i:03d}", "initialize_with_readme": True, "description": f"Seeded project {i}"})
        ids.append(p["id"])
    for n in range(issues):
        pid = ids[n % len(ids)]
        api("POST", f"/projects/{pid}/issues", {"title": f"Seeded issue {n}", "description": "Lorem ipsum " * 20, "labels": "seed"})
    for pid in ids[:10]:
        api("GET", f"/projects/{pid}")
        api("GET", f"/projects/{pid}/repository/tree")
        api("GET", f"/projects/{pid}/issues?per_page=100")
    api("GET", "/projects?per_page=100")
    print(f"seeded {projects} projects and {issues} issues")


if __name__ == "__main__":
    main()
