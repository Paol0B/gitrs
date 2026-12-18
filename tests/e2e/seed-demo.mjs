// Seeds an empty gitrs with the demo data of the README screenshots, which screenshots.mjs captures:
//
//   GITRS_URL=http://localhost:8080 node seed-demo.mjs <admin> <password>
//
// It creates five invented users; <admin>/ci-demo with two pipelines run by a simulated runner (a
// JUnit report, coverage, deployments to two environments); <admin>/demo with issues, a board,
// merge requests (!2 has a suggestion, !3 conflicts), a wiki and packages; the group acme with
// acme/tools/cli and its container image; <admin>/dotfiles, whose back-dated commits fill the
// contribution calendar; <admin>/gitrs, a push of this repository's main; an MCP token and its calls.
//
// It takes the administrator's password, not a token: users and MCP tokens are only created from a
// session. The instance must have no projects, so that the ids the screenshots use are the first
// ones. Needs git 2.38 or newer; behind a private CA set NODE_EXTRA_CA_CERTS and GIT_SSL_CAINFO.
// The invented users get random passwords that are thrown away (Admin → Users resets them).
import * as opaque from "@serenity-kit/opaque";
import { execFileSync } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { devNull, tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { gzipSync } from "node:zlib";

const [admin, password] = process.argv.slice(2);
if (!password) {
  console.error("usage: GITRS_URL=http://localhost:8080 node seed-demo.mjs <admin> <password>");
  process.exit(2);
}
const base = (process.env.GITRS_URL || "http://localhost:8080").replace(/\/+$/, "");
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const hash = (algo, data, enc = "hex") => createHash(algo).update(data).digest(enc);
const check = (cond, msg) => {
  if (!cond) throw new Error("FAILED: " + msg);
  console.log("ok -", msg);
};
// This time of day, `days` ago: git and the API both read it.
const ago = (days) => new Date(Date.now() - days * 864e5).toISOString().slice(0, 19) + "Z";

async function http(method, path, headers, body) {
  const json = body !== undefined && !(body instanceof Uint8Array) && !(body instanceof FormData);
  const r = await fetch(base + path, { method, headers: { ...(json && { "content-type": "application/json" }), ...headers }, body: json ? JSON.stringify(body) : body });
  const text = await r.text();
  if (!r.ok) throw new Error(`${method} ${path}: ${r.status} ${text.slice(0, 500)}`);
  return { status: r.status, cookie: r.headers.get("set-cookie")?.split(";")[0], data: /json/.test(r.headers.get("content-type")) && text ? JSON.parse(text) : text };
}

// Signs in with OPAQUE. The result calls the API as that user (paths are under /api/v4 unless they
// start with /-/) and carries the account as `.user`.
await opaque.ready;
async function signIn(username, pw) {
  const start = opaque.client.startLogin({ password: pw });
  const s = await http("POST", "/-/auth/opaque/login/start", {}, { username, startLoginRequest: start.startLoginRequest });
  const f = opaque.client.finishLogin({ clientLoginState: start.clientLoginState, loginResponse: s.data.loginResponse, password: pw });
  if (!f) throw new Error(`cannot sign in as ${username}`);
  const done = await http("POST", "/-/auth/opaque/login/finish", { cookie: s.cookie }, { login_id: s.data.login_id, finishLoginRequest: f.finishLoginRequest });
  const cookie = done.cookie || s.cookie;
  const headers = { cookie, "x-csrf-token": (await http("GET", "/-/session", { cookie })).data.csrf_token };
  const call = async (method, path, body) => (await http(method, (path.startsWith("/-/") ? "" : "/api/v4") + path, headers, body)).data;
  call.user = await call("GET", "/user");
  return call;
}

const root = await signIn(admin, password);
if ((await root("GET", "/projects?per_page=1")).length) throw new Error("this instance already has projects: seed an empty one");
const people = {};
for (const [username, name] of [["maya", "Maya Okafor"], ["liam", "Liam Brandt"], ["sofia", "Sofia Marchetti"], ["noah", "Noah Lindqvist"], ["priya", "Priya Raman"]]) {
  const token = (await root("POST", "/-/admin/users", { username, name })).enroll_url.split("/").pop();
  const pw = randomBytes(24).toString("base64url");
  const reg = opaque.client.startRegistration({ password: pw });
  const { data } = await http("POST", "/-/auth/opaque/register/start", {}, { token, registrationRequest: reg.registrationRequest });
  const { registrationRecord } = opaque.client.finishRegistration({ clientRegistrationState: reg.clientRegistrationState, registrationResponse: data.registrationResponse, password: pw });
  await http("POST", "/-/auth/opaque/register/finish", {}, { token, registrationRecord });
  people[username] = await signIn(username, pw);
}
const { maya, liam, sofia, noah, priya } = people;
check(true, "users maya, liam, sofia, noah and priya");

// Git pushes, packages and the registry want a token.
const { token: pat } = await root("POST", "/-/profile/tokens", { name: "demo seed", scopes: ["api"], expires_at: ago(-2).slice(0, 10) });
const basic = "Basic " + Buffer.from(`${admin}:${pat}`).toString("base64");
const gitEnv = { ...process.env, GIT_CONFIG_GLOBAL: devNull, GIT_CONFIG_NOSYSTEM: "1", GIT_TERMINAL_PROMPT: "0", GIT_CONFIG_COUNT: "1", GIT_CONFIG_KEY_0: "http.extraHeader", GIT_CONFIG_VALUE_0: `Authorization: ${basic}` };
const git = (cwd, args, env) => execFileSync("git", args, { cwd, env: { ...gitEnv, ...env }, stdio: ["ignore", "pipe", "pipe"], maxBuffer: 1 << 28 });

const dirs = [];
process.on("exit", () => dirs.forEach((d) => rmSync(d, { recursive: true, force: true })));
// A local repository: commit() writes `files` (each a content, or a function of the current text)
// as `who`, `days` ago; push() sends refs to a project.
function repo() {
  const dir = mkdtempSync(join(tmpdir(), "gitrs-seed-"));
  dirs.push(dir);
  const run = (...args) => git(dir, args);
  const as = ({ user }, days) => ({ GIT_AUTHOR_NAME: user.name, GIT_AUTHOR_EMAIL: user.commit_email, GIT_AUTHOR_DATE: ago(days), GIT_COMMITTER_NAME: user.name, GIT_COMMITTER_EMAIL: user.commit_email, GIT_COMMITTER_DATE: ago(days) });
  run("init", "-q", "-b", "main");
  return {
    dir,
    run,
    commit(who, days, message, files) {
      for (const [path, content] of Object.entries(files)) {
        const file = join(dir, path);
        mkdirSync(dirname(file), { recursive: true });
        writeFileSync(file, typeof content === "function" ? content(existsSync(file) ? readFileSync(file, "utf8") : "") : content);
      }
      run("add", "-A");
      git(dir, ["commit", "-q", "-m", message], as(who, days));
    },
    merge: (who, days, branch) => git(dir, ["merge", "-q", "--no-ff", "-m", `Merge branch '${branch}'`, branch], as(who, days)),
    // Answers the commit that was pushed from the current branch.
    push(project, ...refs) {
      run("push", "-q", `${base}/${project.path_with_namespace}.git`, ...refs);
      return run("rev-parse", "HEAD").toString().trim();
    },
  };
}
// The files as a tar made by `git archive`, so that git is the only program needed.
function archive(files, format = "tar", prefix = "") {
  const r = repo();
  r.commit(root, 1, "archive", files);
  return r.run("archive", `--format=${format}`, `--prefix=${prefix}`, "HEAD");
}
// File edits for commit(): replace `from` with `to` (pairs), or append.
const sub = (...pairs) => (text) => {
  for (let i = 0; i < pairs.length; i += 2) {
    if (!text.includes(pairs[i])) throw new Error(`nothing to replace: ${pairs[i]}`);
    text = text.replaceAll(pairs[i], pairs[i + 1]);
  }
  return text;
};
const add = (more) => (text) => text + more;
const project = (name, description, more) => root("POST", "/projects", { name, description, ...more });
const members = async (kind, id, levels) => {
  for (const [who, access_level] of levels) await root("POST", `/${kind}/${id}/members`, { user_id: who.user.id, access_level });
};

// ---- <admin>/ci-demo: the first pipeline fails on a test, the second one passes and deploys ----
const TESTS = [
  ["test_empty_cart_is_free", 0.001],
  ["test_sums_line_items", 0.002],
  ["test_applies_a_percentage_discount", 0.002],
  ["test_discount_is_capped_at_the_subtotal", 0.001],
  ["test_tax_follows_the_discount", 0.003],
  ["test_rounds_half_up", 0.004, "failure", "AssertionError: assert Decimal('2.12') == Decimal('2.13')"],
  ["test_rejects_negative_quantities", 0.001],
  ["test_free_shipping_over_the_threshold", 0.002],
  ["test_converts_currencies", 0, "skipped", "needs the exchange rate service"],
];
const junit = (fixed) =>
  `<?xml version="1.0" encoding="utf-8"?>\n<testsuites><testsuite name="pytest" tests="${TESTS.length}">` +
  TESTS.map(([name, time, kind, message]) => {
    const inner = !kind || (fixed && kind === "failure") ? "" : `<${kind} message="${message}">${kind === "failure" ? `    def ${name}():\n&gt;       assert total([(Decimal("2.125"), 1)], tax=Decimal(0)) == Decimal("2.13")\nE       ${message}\n\ntests/test_cart.py:41: AssertionError` : ""}</${kind}>`;
    return `<testcase classname="tests.test_cart" name="${name}" file="tests/test_cart.py" time="${time}">${inner}</testcase>`;
  }).join("") +
  "</testsuite></testsuites>\n";
// What each job prints after its script, and how long it pretends to work.
const JOBS = {
  build: [3, () => "Successfully built pricing-0.3.0.tar.gz and pricing-0.3.0-py3-none-any.whl"],
  lint: [2, () => "All checks passed!"],
  unit: [5, (fixed) => `collected ${TESTS.length} items\n\ntests/test_cart.py ${fixed ? "........s" : ".....F..s"}\n\nName                  Stmts   Miss  Cover\npricing/__init__.py       1      0   100%\npricing/cart.py          35      ${fixed ? 3 : 4}    ${fixed ? 91 : 89}%\nTOTAL                    36      ${fixed ? 3 : 4}    ${fixed ? 92 : 89}%\n\nRequired test coverage of 80% reached. Total coverage: ${fixed ? "91.67" : "88.89"}%\n${fixed ? "8 passed" : "1 failed, 7 passed"}, 1 skipped in 0.31s`],
  staging: [3, () => "pricing 0.3.0 is live on https://staging.shop.example.com"],
  production: [4, () => "pricing 0.3.0 is live on https://shop.example.com"],
};
const runner = await root("POST", "/user/runners", { runner_type: "instance_type", description: "demo runner" });
// A push answers before its pipeline exists: waits for the pipeline of a commit.
async function pipelineOf(pid, sha) {
  for (let tries = 0; tries < 80; tries++) {
    const pipeline = (await root("GET", `/projects/${pid}/pipelines?per_page=100`)).find((p) => p.sha === sha);
    if (pipeline) return pipeline;
    await sleep(250);
  }
  throw new Error(`no pipeline for ${sha}`);
}
// Plays the runner until the pipeline of a commit is over: takes each pending job, sends its log
// (for `unit` the JUnit report too) and its result. `fixed` says whether every test passes.
async function runPipeline(pid, sha, fixed) {
  for (let tries = 0; tries < 50; tries++) {
    const { status, data: job } = await http("POST", "/api/v4/jobs/request", {}, { token: runner.token, info: { name: "gitlab-runner", version: "18.6.1", platform: "linux", architecture: "amd64", executor: "docker" } });
    if (status === 204) {
      const pipeline = await pipelineOf(pid, sha);
      if (!/created|waiting|preparing|pending|running/.test(pipeline.status)) return pipeline;
      await sleep(250);
      continue;
    }
    const name = job.job_info.name;
    const [secs, out] = JOBS[name];
    const failed = name === "unit" && !fixed;
    const auth = { "job-token": job.token };
    await sleep(secs * 1000);
    const log = [...job.steps.flatMap((s) => s.script).map((l) => `$ ${l}`), out(fixed), failed ? "ERROR: Job failed: exit code 1" : "Job succeeded", ""].join("\n");
    await http("PATCH", `/api/v4/jobs/${job.id}/trace`, auth, Buffer.from(log));
    if (name === "unit") {
      const form = new FormData();
      form.append("file", new Blob([gzipSync(junit(fixed))]), "junit.xml.gz");
      await http("POST", `/api/v4/jobs/${job.id}/artifacts?artifact_type=junit&artifact_format=gzip`, auth, form);
    }
    await http("PUT", `/api/v4/jobs/${job.id}`, {}, { token: job.token, state: failed ? "failed" : "success", ...(failed && { failure_reason: "script_failure", exit_code: 1 }) });
  }
  throw new Error("the pipeline did not finish");
}

const ci = await project("ci-demo", "A price calculator with a complete pipeline: tests, coverage and deployments");
await members("projects", ci.id, [[maya, 40], [liam, 30]]);
const ciRepo = repo();
ciRepo.commit(root, 16, "Price a cart", {
  "README.md": "# ci-demo\n\nPrices a cart: line items, a discount and tax.\n\n    pip install -e .[test]\n    pytest\n\nThe pipeline builds the package, runs the tests with coverage and deploys `main` to staging and production.\n",
  "pyproject.toml": '[project]\nname = "pricing"\nversion = "0.3.0"\ndescription = "Prices a cart"\nrequires-python = ">=3.11"\n\n[project.optional-dependencies]\ntest = ["pytest>=8", "pytest-cov>=6"]\n',
  "pricing/__init__.py": '"""Prices a cart."""\n',
  "pricing/cart.py": `"""Cart totals: line items, a discount, tax."""
from decimal import ROUND_HALF_EVEN, Decimal

CENT = Decimal("0.01")


def total(items, discount=Decimal(0), tax=Decimal("0.22")):
    """Total of (price, quantity) items after a discount (a fraction of the subtotal) and tax."""
    if any(quantity < 0 for _, quantity in items):
        raise ValueError("a quantity cannot be negative")
    subtotal = sum((price * quantity for price, quantity in items), Decimal(0))
    discounted = subtotal * (1 - min(discount, Decimal(1)))
    return (discounted * (1 + tax)).quantize(CENT, rounding=ROUND_HALF_EVEN)
`,
  "tests/test_cart.py": `from decimal import Decimal

from pricing.cart import total


def test_empty_cart_is_free():
    assert total([]) == Decimal(0)


def test_sums_line_items():
    assert total([(Decimal("1.50"), 2), (Decimal("4"), 1)], tax=Decimal(0)) == Decimal("7.00")


def test_rounds_half_up():
    assert total([(Decimal("2.125"), 1)], tax=Decimal(0)) == Decimal("2.13")
`,
});
ciRepo.commit(maya, 2, "Run the tests and the deployments in CI", {
  "deploy.sh": '#!/bin/sh\n# Uploads the built package to the environment given as the first argument.\nset -eu\nscp dist/*.whl "deploy@$1.shop.example.com:/srv/pricing/"\nssh "deploy@$1.shop.example.com" systemctl restart pricing\n',
  ".gitlab-ci.yml": `stages: [build, test, deploy, release]

default:
  image: python:3.13-slim

build:
  stage: build
  script:
    - pip install build
    - python -m build

lint:
  stage: test
  script:
    - pip install ruff
    - ruff check .

unit:
  stage: test
  script:
    - pip install -e .[test]
    - pytest --junitxml=report.xml --cov=pricing --cov-fail-under=80
  coverage: '/Total coverage: \\d+\\.\\d+%/'
  artifacts:
    when: always
    reports:
      junit: report.xml

staging:
  stage: deploy
  script:
    - sh deploy.sh staging
  environment:
    name: staging
    url: https://staging.shop.example.com
  rules:
    - if: $CI_COMMIT_BRANCH == $CI_DEFAULT_BRANCH

production:
  stage: release
  script:
    - sh deploy.sh production
  environment:
    name: production
    url: https://shop.example.com
  rules:
    - if: $CI_COMMIT_BRANCH == $CI_DEFAULT_BRANCH
`,
});
const failing = await runPipeline(ci.id, ciRepo.push(ci, "main"), false);
ciRepo.commit(root, 1, "Round half up, as the invoices do", { "pricing/cart.py": sub("ROUND_HALF_EVEN", "ROUND_HALF_UP") });
const passing = await runPipeline(ci.id, ciRepo.push(ci, "main"), true);
const report = await root("GET", `/projects/${ci.id}/pipelines/${failing.id}/test_report`);
check(failing.id === 1 && failing.status === "failed" && report.test_suites[0]?.name === "unit" && report.failed_count === 1, "ci-demo: pipeline 1 failed with a test report");
const envs = await root("GET", `/projects/${ci.id}/environments`);
check(passing.status === "success" && envs.length === 2, "ci-demo: pipeline 2 passed and deployed to staging and production");

// ---- <admin>/demo: a small URL shortener with its history, issues, merge requests, wiki and packages ----
const demo = await project("demo", "Short links for the team: a small Flask service on SQLite");
await members("projects", demo.id, [[maya, 40], [liam, 30], [sofia, 30], [noah, 30], [priya, 30]]);
const d = repo();
d.commit(root, 118, "Initial commit", {
  "README.md": "# demo\n\nShort links for the team: a small Flask service that keeps its links in SQLite.\n\n## Run\n\n    pip install -e .\n    flask --app shortener.app run\n\n## API\n\n| Request | Answer |\n|---|---|\n| `POST /` with `url=…` | the short code |\n| `GET /<code>` | a redirect to the link, or 404 |\n",
  "pyproject.toml": '[project]\nname = "shortener"\nversion = "0.1.0"\ndescription = "Short links for the team"\nrequires-python = ">=3.11"\ndependencies = ["flask>=3.0"]\n\n[project.optional-dependencies]\ntest = ["pytest>=8"]\n',
  "shortener/__init__.py": '"""Short links for the team."""\n',
  ".gitignore": "__pycache__/\n*.egg-info/\nlinks.db\n",
});
d.commit(root, 117, "Add the link store", {
  "shortener/config.py": '"""Settings."""\n\nDATABASE = "links.db"\nCODE_LENGTH = 6\n',
  "shortener/store.py": `"""Link storage on SQLite."""
import secrets
import sqlite3

from . import config

ALPHABET = "abcdefghijklmnopqrstuvwxyz0123456789"
SCHEMA = """
CREATE TABLE IF NOT EXISTS links (
    code TEXT PRIMARY KEY,
    url TEXT NOT NULL
)
"""


def connect(path=None):
    db = sqlite3.connect(path or config.DATABASE)
    db.execute(SCHEMA)
    return db


def new_code():
    return "".join(secrets.choice(ALPHABET) for _ in range(config.CODE_LENGTH))


def add(db, url):
    code = new_code()
    db.execute("INSERT INTO links (code, url) VALUES (?, ?)", (code, url))
    db.commit()
    return code


def resolve(db, code):
    row = db.execute("SELECT url FROM links WHERE code = ?", (code,)).fetchone()
    return row and row[0]
`,
});
d.commit(maya, 110, "Serve the links with Flask", {
  "shortener/app.py": `"""HTTP front end."""
from flask import Flask, abort, redirect, request

from . import store

app = Flask(__name__)


@app.post("/")
def create():
    return store.add(store.connect(), request.form["url"]), 201


@app.get("/<code>")
def follow(code):
    url = store.resolve(store.connect(), code)
    return redirect(url) if url else abort(404)
`,
});
d.commit(liam, 104, "Test the store", {
  "tests/test_store.py": `from shortener import store


def test_a_link_resolves():
    db = store.connect(":memory:")
    assert store.resolve(db, store.add(db, "https://example.com")) == "https://example.com"


def test_an_unknown_code_resolves_to_nothing():
    assert store.resolve(store.connect(":memory:"), "nope") is None
`,
});
d.run("switch", "-q", "-c", "feature/expiry");
d.commit(sofia, 97, "Let links expire", {
  "shortener/config.py": add("DAY = 24 * 3600\nDEFAULT_TTL = 30 * DAY  # seconds; None keeps a link forever\n"),
  "shortener/store.py": sub(
    "import sqlite3\n",
    "import sqlite3\nimport time\n",
    "    url TEXT NOT NULL\n",
    "    url TEXT NOT NULL,\n    expires REAL\n",
    'def add(db, url):\n    code = new_code()\n    db.execute("INSERT INTO links (code, url) VALUES (?, ?)", (code, url))',
    'def add(db, url, ttl=config.DEFAULT_TTL):\n    expires = time.time() + ttl if ttl else None\n    code = new_code()\n    db.execute("INSERT INTO links (code, url, expires) VALUES (?, ?, ?)", (code, url, expires))',
    'row = db.execute("SELECT url FROM links WHERE code = ?", (code,)).fetchone()\n    return row and row[0]',
    'row = db.execute("SELECT url, expires FROM links WHERE code = ?", (code,)).fetchone()\n    if row is None or (row[1] is not None and row[1] < time.time()):\n        return None\n    return row[0]',
  ),
});
d.commit(sofia, 96, "Test that an expired link is gone", {
  "tests/test_store.py": add('\n\ndef test_an_expired_link_resolves_to_nothing():\n    db = store.connect(":memory:")\n    assert store.resolve(db, store.add(db, "https://example.com", ttl=-1)) is None\n'),
});
d.run("switch", "-q", "main");
d.merge(root, 95, "feature/expiry");
d.run("tag", "v0.1.0");
d.commit(noah, 88, "Leave look-alike characters out of the codes", {
  "shortener/store.py": sub('ALPHABET = "abcdefghijklmnopqrstuvwxyz0123456789"', 'ALPHABET = "abcdefghijkmnpqrstuvwxyz23456789"  # no l, o, 0 or 1'),
});
d.commit(maya, 80, "Count the hits of a link", {
  "shortener/store.py": (text) =>
    sub(
      "    expires REAL\n",
      "    expires REAL,\n    hits INTEGER NOT NULL DEFAULT 0\n",
      "        return None\n    return row[0]",
      '        return None\n    db.execute("UPDATE links SET hits = hits + 1 WHERE code = ?", (code,))\n    db.commit()\n    return row[0]',
    )(text) + '\n\ndef stats(db, code):\n    row = db.execute("SELECT url, hits FROM links WHERE code = ?", (code,)).fetchone()\n    return row and {"url": row[0], "hits": row[1]}\n',
});
d.run("switch", "-q", "-c", "feature/stats-api");
d.commit(liam, 74, "Add GET /stats/<code>", {
  "shortener/app.py": add('\n\n@app.get("/stats/<code>")\ndef stats(code):\n    return store.stats(store.connect(), code) or abort(404)\n'),
});
d.commit(liam, 73, "Document the stats endpoint", { "README.md": add("| `GET /stats/<code>` | the link and how often it was followed |\n") });
d.run("switch", "-q", "main");
d.commit(root, 72, "Reject links that are not HTTP", {
  "shortener/store.py": sub("    expires = time.time()", '    if not url.startswith(("http://", "https://")):\n        raise ValueError("only http and https links can be shortened")\n    expires = time.time()'),
});
d.merge(maya, 71, "feature/stats-api");
d.commit(priya, 60, "Add a Dockerfile", {
  Dockerfile: 'FROM python:3.13-slim\nWORKDIR /app\nCOPY . .\nRUN pip install --no-cache-dir . gunicorn\nVOLUME /data\nENV SHORTENER_DB=/data/links.db\nEXPOSE 8000\nCMD ["gunicorn", "--bind", "0.0.0.0:8000", "shortener.app:app"]\n',
});
d.commit(noah, 52, "Read the settings from the environment", {
  "shortener/config.py": sub('"""Settings."""\n', '"""Settings, read once from the environment."""\nimport os\n', 'DATABASE = "links.db"', 'DATABASE = os.environ.get("SHORTENER_DB", "links.db")', "CODE_LENGTH = 6", 'CODE_LENGTH = int(os.environ.get("SHORTENER_CODE_LENGTH", "6"))'),
});
d.commit(root, 45, "Release 0.2.0", { "pyproject.toml": sub('version = "0.1.0"', 'version = "0.2.0"') });
d.run("tag", "v0.2.0");
d.commit(maya, 30, "Add a health check", { "shortener/app.py": add('\n\n@app.get("/-/health")\ndef health():\n    store.connect().execute("SELECT 1")\n    return "ok"\n') });
// Three open branches: documentation, a feature under review, and a change that main overtook.
d.run("switch", "-q", "-c", "fix/default-ttl");
d.commit(noah, 9, "Keep links for 90 days by default", { "shortener/config.py": sub("DEFAULT_TTL = 30 * DAY", "DEFAULT_TTL = 90 * DAY") });
d.run("switch", "-q", "main");
d.commit(sofia, 8, "Make the default TTL a setting", {
  "shortener/config.py": sub("DEFAULT_TTL = 30 * DAY  # seconds; None keeps a link forever", 'DEFAULT_TTL = int(os.environ.get("SHORTENER_TTL", 30 * DAY))  # seconds; 0 keeps a link forever'),
});
d.run("switch", "-q", "-c", "feature/custom-codes");
d.commit(priya, 6, "Let callers choose the code", {
  "shortener/store.py": sub(
    "def add(db, url, ttl=config.DEFAULT_TTL):",
    "def add(db, url, ttl=config.DEFAULT_TTL, code=None):",
    "    code = new_code()\n",
    '    if code and not set(code) <= set(ALPHABET):\n        raise ValueError("a code may only use " + ALPHABET)\n    code = code or new_code()\n',
  ),
});
const reviewed = readFileSync(join(d.dir, "shortener/store.py"), "utf8").split("\n").findIndex((l) => l.includes("if code and not")) + 1;
d.commit(priya, 5, "Test custom codes", {
  "tests/test_store.py": add('\n\ndef test_a_custom_code_is_kept():\n    db = store.connect(":memory:")\n    assert store.add(db, "https://example.com", code="team") == "team"\n'),
});
d.run("switch", "-q", "-c", "docs/deployment", "main");
d.commit(sofia, 3, "Describe the deployment", {
  "docs/deployment.md": "# Deployment\n\nThe service runs as one container behind the proxy.\n\n    podman run -d --name links -p 8000:8000 -v links:/data registry.example.com/demo:0.2.0\n\nThe database is the file `/data/links.db`: back up the `links` volume.\n\n## Proxy\n\nThe proxy terminates TLS and forwards everything to port 8000. It must pass the `Host` header on.\n",
});
d.run("switch", "-q", "main");
d.push(demo, "--all");
d.push(demo, "--tags");

const P = `/projects/${demo.id}`;
for (const [name, color] of [["bug", "#dd2b0e"], ["feature", "#1f75cb"], ["documentation", "#108548"], ["priority::high", "#c17d10"], ["priority::low", "#737278"], ["workflow::ready", "#6699cc"], ["workflow::doing", "#e9be74"], ["workflow::review", "#9475db"]]) {
  await root("POST", `${P}/labels`, { name, color });
}
const milestone = await root("POST", `${P}/milestones`, { title: "0.3", description: "Custom codes, a configurable TTL and the deployment guide", start_date: ago(14).slice(0, 10), due_date: ago(-21).slice(0, 10) });
// In iid order; an issue of the administrator can be back-dated, by `days`.
const ISSUES = [
  [root, "Expired links answer 500 instead of 404", "bug,priority::high,workflow::doing", { days: 6, assignee_ids: [maya.user.id], milestone_id: milestone.id, description: "Following a link after its TTL should answer 404. Links made before 0.1 have no expiry at all and make `follow()` fail instead.\n\n1. `POST /` with `url=https://example.com`\n2. set `expires` of the row to `NULL`, as old rows have it\n3. `GET /<code>` answers 500\n\n- [x] reproduce it in a test\n- [ ] answer 404 from `follow()`\n- [ ] say in the README when links expire" }],
  [priya, "Let callers choose their own code", "feature,workflow::review", { assignee_ids: [priya.user.id], milestone_id: milestone.id, description: "For links that are read aloud or printed, `go.example.com/team` beats six random letters. `POST /` could take an optional `code`." }],
  [noah, "Keep links for 90 days by default", "feature,workflow::review", { assignee_ids: [noah.user.id], description: "Thirty days is short for links printed on posters: two of them expired during the last campaign." }],
  [root, "Release 0.3", "", { days: 13, assignee_ids: [root.user.id], milestone_id: milestone.id, description: "- [ ] merge what is in review\n- [ ] update the changelog\n- [ ] tag `v0.3.0` and publish the package" }],
  [sofia, "Describe the deployment", "documentation,workflow::doing", { assignee_ids: [sofia.user.id], milestone_id: milestone.id, description: "The container, the volume of the database and the proxy in front are only described in chat messages." }],
  [root, "Limit how fast one client can create links", "feature,priority::high,workflow::ready", { days: 27, assignee_ids: [liam.user.id], description: "The form is public: one client should not be able to fill the database. Ten links a minute per address would do." }],
  [liam, "QR code for a short link", "feature,priority::low,workflow::ready", { description: "`GET /<code>.png` could answer the QR code of the short link, for slides and posters." }],
  [root, "Import links from a CSV file", "feature,priority::low", { days: 41, description: "To move the links of the old wiki over: one `code,url` pair per line." }],
  [maya, "Show the hit counts on a small dashboard", "feature", { assignee_ids: [root.user.id], description: "`/stats/<code>` answers one link at a time. A page with the twenty most followed links would answer most questions." }],
  [root, "Reject links that are not HTTP", "bug", { days: 75, closed: true, description: "`javascript:` and `file:` links can be shortened today." }],
  [root, "Look-alike characters make codes hard to read aloud", "bug", { days: 90, closed: true, description: "`l`, `1`, `o` and `0` get mixed up on the phone." }],
  [root, "Let links expire", "feature", { days: 101, closed: true, description: "Most links are only useful for a few weeks." }],
];
for (const [who, title, labels, { days, closed, ...more }] of ISSUES) {
  const issue = await who("POST", `${P}/issues`, { title, labels, ...(days && { created_at: ago(days) }), ...more });
  if (closed) await root("PUT", `${P}/issues/${issue.iid}`, { state_event: "close" });
}
await root("POST", `${P}/issues/1/links`, { target_project_id: demo.id, target_issue_iid: 4, link_type: "blocks" });
for (const [who, name] of [[liam, "thumbsup"], [sofia, "thumbsup"], [noah, "eyes"]]) await who("POST", `${P}/issues/1/award_emoji`, { name });
await liam("POST", `${P}/issues/1/notes`, { body: "I can reproduce it on `main` with a row from before 0.1. @maya shall I write the test while you fix `follow()`?" });
await maya("POST", `${P}/issues/1/notes`, { body: "Yes please. I'll answer 404 for those too, and @root can then go on with #4." });
const labels = await root("GET", `${P}/labels`);
const board = await root("POST", `${P}/boards`, { name: "Development" });
for (const name of ["workflow::ready", "workflow::doing", "workflow::review"]) await root("POST", `${P}/boards/${board.id}/lists`, { label_id: labels.find((l) => l.name === name).id });
check((await root("GET", `${P}/issues?state=opened`)).length === 9, "demo: twelve issues, nine of them open, and a board");

const mr = (who, source_branch, title, more) => who("POST", `${P}/merge_requests`, { source_branch, target_branch: "main", title, ...more });
await mr(sofia, "docs/deployment", "Describe the deployment", { labels: "documentation", reviewer_ids: [root.user.id], description: "Adds `docs/deployment.md`: the container, the volume of the database and the proxy.\n\nCloses #5. @root could you check the part about the proxy?" });
const custom = await mr(priya, "feature/custom-codes", "Let callers choose the code", { labels: "feature", assignee_ids: [priya.user.id], reviewer_ids: [maya.user.id, root.user.id], milestone_id: milestone.id, description: "`add()` takes an optional `code`. It uses the alphabet of the generated codes, so that it stays easy to read aloud. The form field of `POST /` follows in a second merge request.\n\nPart of #2" });
const stale = await mr(noah, "fix/default-ttl", "Keep links for 90 days by default", { labels: "feature", assignee_ids: [noah.user.id], reviewer_ids: [sofia.user.id], description: "Thirty days turned out to be short for links printed on posters.\n\nCloses #3" });
const thread = await maya("POST", `${P}/merge_requests/${custom.iid}/discussions`, {
  body: "A one-letter code passes this check, and so does one of 500 letters. Let's bound the length here:\n\n```suggestion\n    if code and not (3 <= len(code) <= 32 and set(code) <= set(ALPHABET)):\n```",
  position: { position_type: "text", ...custom.diff_refs, old_path: "shortener/store.py", new_path: "shortener/store.py", new_line: reviewed },
});
await priya("POST", `${P}/merge_requests/${custom.iid}/discussions/${thread.id}/notes`, { body: "Good catch. Three to 32 sounds right, I'll add a test for both ends." });
check(custom.iid === 2 && thread.notes[0].suggestions?.length === 1, "demo: merge request !2 has a suggestion");
// Conflicts are computed in the background: wait for the answer.
let conflicts;
for (let i = 0; i < 40 && !conflicts?.has_conflicts; i++) {
  if (i) await sleep(250);
  conflicts = await root("GET", `${P}/merge_requests/${stale.iid}`);
}
check(stale.iid === 3 && conflicts.has_conflicts, "demo: merge request !3 has conflicts");

for (const [title, content] of [
  ["home", "Short links for the team. The code is small; this wiki keeps what does not belong in the README.\n\n## Where it runs\n\n| Environment | Address | Database |\n|---|---|---|\n| production | `go.example.com` | `/data/links.db` on the `links` volume |\n| staging | `go.staging.example.com` | thrown away at every deployment |\n\n## How we work\n\n- Issues move across the board from *ready* to *review*.\n- Every change goes through a merge request and needs one approval.\n- A release is a tag: `v0.3.0` builds the package and the image.\n\n## Pages\n\n- [Deployment](Deployment): the container, the volume and the proxy\n- [Runbook](Runbook): what to do when links stop resolving\n\n## Try it\n\n```sh\ncurl -d url=https://example.com https://go.example.com/\n```\n"],
  ["Deployment", "One container behind the proxy, with the database on a volume.\n\n```sh\npodman run -d --name links -p 8000:8000 -v links:/data registry.example.com/demo:0.2.0\n```\n\nBack up the `links` volume: the database is the single file `/data/links.db`.\n"],
  ["Runbook", "## Links stop resolving\n\n1. `GET /-/health` says whether the database can be read.\n2. If the volume is full, delete the expired rows: `DELETE FROM links WHERE expires < strftime('%s', 'now')`.\n3. Restart the container and follow one known link.\n"],
]) {
  await root("POST", `${P}/wikis`, { title, content });
}
// Packages: the source archives of the two tags, and an npm client.
const token = { "private-token": pat };
for (const version of ["0.1.0", "0.2.0"]) {
  await http("PUT", `/api/v4${P}/packages/generic/shortener/${version}/shortener-${version}.tar.gz`, token, d.run("archive", "--format=tar.gz", `--prefix=shortener-${version}/`, `v${version}`));
}
for (const version of ["1.0.0", "1.1.0"]) {
  const pkg = { name: "@demo/shortener-client", version, description: "Client of the demo link shortener", main: "index.js", license: "MIT" };
  const tgz = archive({
    "package.json": JSON.stringify(pkg, null, 2) + "\n",
    "index.js": `// Shortens \`url\` on the service at \`base\` and answers the short link.\nexport async function shorten(base, url) {\n  const r = await fetch(base, { method: "POST", body: new URLSearchParams({ url }) });\n  if (!r.ok) throw new Error(\`shortener: \${r.status}\`);\n  return new URL(await r.text(), base).href;\n}\n${version === "1.1.0" ? "\nexport const stats = async (base, code) => (await fetch(new URL(`stats/${code}`, base))).json();\n" : ""}`,
  }, "tar.gz", "package/");
  await http("PUT", `/api/v4${P}/packages/npm/${pkg.name.replace("/", "%2f")}`, token, {
    name: pkg.name,
    description: pkg.description,
    "dist-tags": { latest: version },
    versions: { [version]: { ...pkg, dist: { shasum: hash("sha1", tgz), integrity: `sha512-${hash("sha512", tgz, "base64")}` } } },
    _attachments: { [`${pkg.name}-${version}.tgz`]: { content_type: "application/octet-stream", data: tgz.toString("base64"), length: tgz.length } },
  });
}
check((await root("GET", `${P}/packages`)).length === 4, "demo: a wiki and four packages");

// ---- acme: a group with a subgroup, and an image in the registry of acme/tools/cli ----
const acme = await root("POST", "/groups", { name: "Acme", path: "acme", description: "Tools and services of the Acme team" });
const tools = await root("POST", "/groups", { name: "Tools", path: "tools", parent_id: acme.id, description: "Command line and client libraries" });
await members("groups", acme.id, [[maya, 40], [liam, 30], [noah, 30], [sofia, 20]]);
const made = {};
for (const [name, description, group, days] of [["cli", "The acme command line", tools, 210], ["sdk-python", "Python client of the Acme API", tools, 160], ["website", "acme.example.com", acme, 300], ["handbook", "How the team works", acme, 255]]) {
  made[name] = await project(name, description, { namespace_id: group.id });
  const r = repo();
  r.commit(root, days, "Initial commit", { "README.md": `# ${name}\n\n${description}.\n` });
  r.push(made[name], "main");
}
const { cli } = made;
// Pushed the way a registry client does: blobs first, then the manifest under each tag. The layer
// holds random bytes the size of a small static binary: nothing ever runs this image.
const v2 = (method, path, type, body) => http(method, `/v2/${cli.path_with_namespace}/${path}`, { authorization: basic, "content-type": type }, body);
const blob = async (mediaType, bytes) => {
  const digest = `sha256:${hash("sha256", bytes)}`;
  await v2("POST", `blobs/uploads/?digest=${digest}`, "application/octet-stream", bytes);
  return { mediaType, digest, size: bytes.length };
};
for (const [days, megabytes, ...tags] of [[34, 3.1, "1.4.0"], [5, 3.4, "1.4.1", "latest"]]) {
  const tar = archive({ "usr/local/bin/acme": randomBytes(megabytes * 2 ** 20) });
  const config = { architecture: "amd64", os: "linux", created: ago(days), config: { Entrypoint: ["/usr/local/bin/acme"] }, rootfs: { type: "layers", diff_ids: [`sha256:${hash("sha256", tar)}`] } };
  const manifest = {
    schemaVersion: 2,
    mediaType: "application/vnd.oci.image.manifest.v1+json",
    config: await blob("application/vnd.oci.image.config.v1+json", Buffer.from(JSON.stringify(config))),
    layers: [await blob("application/vnd.oci.image.layer.v1.tar+gzip", gzipSync(tar))],
  };
  for (const tag of tags) await v2("PUT", `manifests/${tag}`, manifest.mediaType, Buffer.from(JSON.stringify(manifest)));
}
const [image] = await root("GET", `/projects/${cli.id}/registry/repositories?tags_count=true`);
check(image.id === 1 && image.tags_count === 3, "acme: tools/cli has image repository 1 with three tags");

// ---- <admin>/dotfiles: one small commit per line over the last year, for the contribution calendar ----
const DOTFILES = {
  "zsh/aliases.zsh": `alias g='git'
alias gs='git status -sb'
alias gd='git diff'
alias gl='git log --oneline --graph -20'
alias gp='git push'
alias gco='git switch'
alias ll='ls -lah'
alias ..='cd ..'
alias v='nvim'
alias t='tmux attach || tmux new'
alias k='kubectl'
alias dc='docker compose'
alias serve='python3 -m http.server'
alias week='date +%V'
alias path='echo $PATH | tr : "\\n"'`,
  "zsh/zshrc": `export EDITOR=nvim
export PATH="$HOME/.local/bin:$PATH"
HISTSIZE=50000
setopt HIST_IGNORE_DUPS
setopt SHARE_HISTORY
setopt AUTO_CD
bindkey -e
autoload -Uz compinit && compinit
source ~/.config/zsh/aliases.zsh`,
  "git/setup.sh": `git config --global init.defaultBranch main
git config --global pull.rebase true
git config --global push.autoSetupRemote true
git config --global rerere.enabled true
git config --global diff.algorithm histogram
git config --global commit.verbose true
git config --global alias.lg "log --oneline --graph --decorate"
git config --global alias.undo "reset --soft HEAD~1"`,
  "nvim/init.lua": `vim.g.mapleader = " "
vim.opt.number = true
vim.opt.relativenumber = true
vim.opt.expandtab = true
vim.opt.shiftwidth = 2
vim.opt.ignorecase = true
vim.opt.smartcase = true
vim.opt.undofile = true
vim.opt.scrolloff = 8
vim.opt.clipboard = "unnamedplus"
vim.keymap.set("n", "<leader>w", "<cmd>write<cr>")
vim.keymap.set("n", "<Esc>", "<cmd>nohlsearch<cr>")`,
  "tmux/tmux.conf": `set -g mouse on
set -g base-index 1
set -g history-limit 50000
set -sg escape-time 10
set -g status-position top
setw -g mode-keys vi
bind r source-file ~/.config/tmux/tmux.conf
bind | split-window -h
bind - split-window -v`,
};
const dotfiles = await project("dotfiles", "Shell, editor and git settings");
// A fixed pseudo-random spread, denser in the recent months; the files grow in turn.
let seed = 7;
const random = () => (seed = (seed * 16807) % 2147483647) / 2147483647;
const lines = Object.entries(DOTFILES).flatMap(([path, text]) => text.split("\n").map((line, i) => [i + random(), path, line]));
// Settings come in bursts: four times out of ten the next one is of the same day.
let day = 0;
const days = lines.map(() => (day = day && random() < 0.4 ? day : 2 + Math.floor(random() ** 1.5 * 340))).sort((a, b) => b - a);
const commits = lines.sort((a, b) => a[0] - b[0]).map(([, path, line], i) => {
  const what = line.replace(/^(alias |git config --global |vim\.(opt|g)\.|setw? -s?g |export )/, "");
  return [days[i], `${path.split("/")[0]}: ${what}`, { [path]: add(line + "\n") }];
});
// Most weeks the editor's plugins are updated too, which rewrites their lock file.
for (let week = 1; week < 49; week++) {
  if (random() < 0.15) continue;
  const lock = Object.fromEntries(["gitsigns.nvim", "lazy.nvim", "nvim-lspconfig", "nvim-treesitter", "plenary.nvim", "telescope.nvim"].map((plugin) => [plugin, { branch: "main", commit: hash("sha1", `${plugin} ${week}`) }]));
  commits.push([week * 7 + Math.floor(random() * 5), "nvim: update the plugins", { "nvim/lazy-lock.json": JSON.stringify(lock, null, 2) + "\n" }]);
}
const dots = repo();
dots.commit(root, 345, "Start the dotfiles", { "README.md": "# dotfiles\n\nShell, editor and git settings. `git/setup.sh` is run once on a new machine; the rest is linked into `~/.config`.\n" });
for (const [daysAgo, message, files] of commits.sort((a, b) => b[0] - a[0])) dots.commit(root, daysAgo, message, files);
dots.push(dotfiles, "main");
const calendar = await root("GET", `/-/users/${root.user.id}/contributions`);
check(Object.keys(calendar.days).length >= 80, `dotfiles: the calendar of ${admin} has ${Object.keys(calendar.days).length} active days`);

// ---- <admin>/gitrs: this repository. Its pipeline is deleted: it would wait for a real runner for ever. ----
const gitrs = await project("gitrs", "A self-hosted git forge in one binary, compatible with the GitLab API");
const here = fileURLToPath(new URL("../..", import.meta.url));
git(here, ["push", "-q", `${base}/${gitrs.path_with_namespace}.git`, "main:main"]);
if (existsSync(join(here, ".gitlab-ci.yml"))) {
  const waiting = await pipelineOf(gitrs.id, git(here, ["rev-parse", "main"]).toString().trim());
  await root("DELETE", `/projects/${gitrs.id}/pipelines/${waiting.id}`);
}
check((await root("GET", `/projects/${gitrs.id}/pipelines`)).length === 0, "gitrs: main of this repository, without a pipeline");

// ---- An MCP token and a short session with it (only when the server has mcp.enabled) ----
if ((await http("GET", "/-/session", {})).data.mcp_enabled) {
  const { token: gmcp } = await root("POST", "/-/profile/mcp/tokens", { name: "claude-code", level: "write" });
  const branch = "llm/expired-links";
  for (const [name, args] of [
    ["whoami"],
    ["get_project"],
    ["list_issues", { labels: ["bug"] }],
    ["get_issue", { iid: 1 }],
    ["get_file", { path: "shortener/app.py" }],
    ["search_code", { query: "expires" }],
    ["create_branch", { name: branch, from: "main" }],
    ["commit_files", { branch, message: "Test that a link without expiry resolves", actions: [{ action: "create", path: "tests/test_expiry.py", content: 'from shortener import store\n\n\ndef test_a_link_without_expiry_resolves():\n    db = store.connect(":memory:")\n    assert store.resolve(db, store.add(db, "https://example.com", ttl=0)) == "https://example.com"\n' }] }],
    ["create_mr", { source_branch: branch, target_branch: "main", title: "Test that a link without expiry resolves", description: "The test that #1 asks for." }],
    ["merge_mr", { iid: 4 }],
  ]) {
    const { data } = await http("POST", "/mcp", { authorization: `Bearer ${gmcp}` }, { jsonrpc: "2.0", id: 1, method: "tools/call", params: { name, arguments: name === "whoami" ? {} : { project: demo.path_with_namespace, ...args } } });
    // The last call is refused on purpose: merging is beyond a `write` token.
    if (Boolean(data.error || data.result?.isError) !== (name === "merge_mr")) throw new Error(`mcp ${name}: ${JSON.stringify(data).slice(0, 500)}`);
  }
  check(true, "an MCP token and ten calls");
}
console.log(`\nSeeded ${base}. Now: GITRS_URL=${base} node screenshots.mjs ${admin} <password> <out-dir>`);
