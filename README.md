<p align="center">
  <img src="web/public/favicon.svg" width="96" alt="gitrs logo">
</p>

<h1 align="center">gitrs</h1>

<p align="center">
  <b>Your own forge, compatible with GitLab&trade;, in a single 23 MB binary.</b><br>
  Git hosting, merge requests, issues and CI for homelabs and small teams.<br>
  It speaks the GitLab API, works with <code>glab</code> and the official <code>gitlab-runner</code>, and is at home on a Raspberry Pi.
</p>

<p align="center">
  <sub>GITLAB is a trademark of GitLab Inc. in the United States and other countries and regions. gitrs is an independent project, not affiliated with, endorsed, sponsored or approved by GitLab Inc.</sub>
</p>

<p align="center">
  <img alt="idle RAM ~19 MB" src="https://img.shields.io/badge/idle%20RAM-~19%20MB-2ea44f">
  <img alt="image ~46 MB" src="https://img.shields.io/badge/container-~46%20MB-0969da">
  <img alt="GitLab API v4" src="https://img.shields.io/badge/GitLab%20API%20v4-143%20endpoints%20checked-fc6d26">
  <img alt="passwords never leave the browser" src="https://img.shields.io/badge/auth-OPAQUE%20%2B%20passkeys-8250df">
  <img alt="license" src="https://img.shields.io/badge/license-GPL--3.0--or--later-lightgrey">
</p>

<p align="center">
  <img src="docs/screenshots/project-dark.webp" alt="Project overview" width="900">
</p>

## Why gitrs

### Featherweight

- **~19 MB of RAM at idle**, with 100 repositories and 1,000 issues (measured after 10 minutes, x86_64 musl build).
- **Cloning a 1 GB repository adds ~132 KB of RAM**: packs stream straight from `git` to the client, nothing is buffered.
- **One process, one file database**: a static Rust binary, SQLite in WAL mode and the `git` binary.
  No PostgreSQL, Redis, Sidekiq, Puma, Gitaly or Elasticsearch to run, tune or upgrade.
- **~46 MB container image** (Alpine + git + the binary), multi-arch `amd64`/`arm64`. It runs read-only as uid 10001.
- **2 worker threads by default.** It is made for Raspberry-Pi-class hardware, while a full GitLab install wants gigabytes of RAM.

### Secure by design

- **Your password never leaves the browser.** Sign-in uses [OPAQUE](https://datatracker.ietf.org/doc/draft-irtf-cfrg-opaque/),
  an asymmetric PAKE: the server never sees the password and stores nothing an attacker could crack offline.
  A test proxy records every request of a real UI sign-in and password change and checks that the password is in none of them.
- **Passkeys (WebAuthn)**, passwordless or as a second factor; **TOTP** with recovery codes; **OIDC** single sign-on.
- **Secrets encrypted at rest** with XChaCha20-Poly1305 under a master key: CI variables, webhook tokens, TOTP seeds, the OPAQUE server key.
  Sessions and access tokens are stored only as hashes.
- **Defense in depth**:
  - CSRF tokens on every cookie-authenticated write, rate-limited sign-in, scoped personal access tokens (`read_api` / `api`);
  - protected branches enforced in the git hooks; size limits on pushes, artifacts and uploads;
  - webhooks can't reach loopback or link-local addresses, and private networks are opt-in;
  - uploads and avatars are served with `nosniff` and a sandboxing CSP; images are checked by content and SVG avatars are refused.
- **Supply chain**: `cargo deny` blocks non-allowed licenses and RustSEC advisories on every build; npm licenses are checked the same way. No telemetry.

### GitLab compatible

- A subset of the **GitLab REST API v4**: 143 endpoints, each one called and validated against GitLab 19.6's own OpenAPI document.
- Works with **`glab`** (clone, issues, merge requests, `ci status`), and with the **official `gitlab-runner`** (19.6)
  running `.gitlab-ci.yml` pipelines: stages, `needs`, `rules`, artifacts, cache, manual jobs, cancel and retry.
- Git over smart HTTP, `glpat-` personal access tokens, CI job tokens, webhooks with GitLab's payloads.

## Features

- **Code**:
  - file tree, blame, history, compare and archives;
  - a web editor to create, edit, rename, delete and upload files or add directories, committing to a new branch and opening an MR from there;
  - branches, tags, protected branches, and a language bar.
- **Merge requests**: diffs, inline comments that follow their line across pushes, approvals, merge or squash, pipelines.
- **Planning**: issues, labels, milestones, to-dos, GitLab-flavored Markdown with `#1`, `!2` and `@user` references, attachments.
- **CI/CD**: pipelines and jobs with live logs, artifacts, manual jobs, masked and protected variables, instance runners.
- **Releases, webhooks** (with a delivery log), **avatars** for users and projects.
- **MCP server for AI assistants** (off by default): 59 tools over repositories, issues, merge requests, CI and project settings, behind dedicated tokens limited by level (read, write, destructive), toolsets, projects and branch patterns; every call is logged on a page where tokens can be paused or revoked.
- **Make it yours**:
  - 18 navigation themes plus fully custom colors, with a built-in WCAG contrast check;
  - 21 syntax themes, including Visual Studio, Rider, IntelliJ, One Dark, Dracula and Solarized;
  - light, dark or auto mode, density, layout width and font size.
- **Admin**: users, runners and settings in the UI; a CLI for backups and password-reset links.

## Screenshots

| | |
|---|---|
| ![Merge request diff](docs/screenshots/merge-request-dark.webp) | ![Pipeline](docs/screenshots/pipeline-dark.webp) |
| Merge request changes | A pipeline run by the official gitlab-runner |
| ![Web editor](docs/screenshots/editor-dark.webp) | ![Themes](docs/screenshots/themes-dark.webp) |
| The web editor | Themes and appearance |
| ![Light mode with the Indigo theme](docs/screenshots/file-light.webp) | ![Issues](docs/screenshots/issues-light.webp) |
| Light mode, Indigo theme | Issues with labels and milestones |

<p align="center">
  <img src="docs/screenshots/sign-in.webp" alt="Sign in" width="700"><br>
  <sub>Sign-in with OPAQUE, passkeys and OIDC providers</sub>
</p>

## Quick start

```sh
podman run -d --name gitrs --read-only --tmpfs /tmp -p 8080:8080 -v gitrs-data:/data \
  -e GITRS_EXTERNAL_URL=https://git.example.com ghcr.io/paol0b/gitrs:latest
podman logs gitrs   # prints the one-time link that sets the root password
```

Put a TLS reverse proxy in front (see below). While this repository is private, so is the image:
run `podman login ghcr.io` with a token that has `read:packages` first.
Each [release](../../releases) also ships static `gitrs` binaries for `linux-amd64` and `linux-arm64`;
they need `git` 2.38 or newer on the `PATH`.

The design, its decisions and its limits are written down in [SPEC.md](SPEC.md) (Italian).

## Reverse proxy and first start

On first start, with no administrator yet, gitrs prints a one-time link (valid 24 hours) to set
the password of the user `root`. A new one is printed at every start until it is used.

TLS is terminated by a reverse proxy; `external_url` must be `https://`. With nginx, disable
request buffering for git pushes and allow large bodies:

```nginx
location / {
    proxy_pass http://127.0.0.1:8080;
    proxy_http_version 1.1;
    proxy_request_buffering off;
    proxy_buffering off;
    proxy_read_timeout 3600s;
    client_max_body_size 0;
    proxy_set_header Host $host;
    proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
}
```

and list the proxy in `trusted_proxies` so client IPs (rate limiting) are read from
`X-Forwarded-For`.

## Configuration

A TOML file (`--config` or `GITRS_CONFIG`); every key can be overridden with `GITRS_<KEY>`,
nesting with `__` (for example `GITRS_LIMITS__MAX_PUSH_SIZE=2GiB`).

| Key | Default | Meaning |
|---|---|---|
| `external_url` | required | Public URL, `https://` |
| `listen` | `0.0.0.0:8080` | HTTP listener |
| `data_dir` | `/data` | All state: `gitrs.db`, `master.key`, `repos/`, `artifacts/`, `job-logs/`, `uploads/` |
| `trusted_proxies` | empty | Proxy IPs/CIDRs whose `X-Forwarded-For` is trusted |
| `workers` | `2` | Tokio worker threads |
| `registration.open` | `false` | Self sign-up (can also be toggled in Admin → Settings) |
| `oidc.<name>.{issuer,client_id,client_secret_file,auto_create}` | — | External OIDC providers |
| `limits.max_git_processes` | `4` | Concurrent git processes |
| `limits.max_push_size` | `1GiB` | Largest accepted push |
| `limits.max_artifact_size` | `100MiB` | Job artifacts (413 above) |
| `limits.max_upload_size` | `100MiB` | Markdown attachments and release files |
| `limits.max_job_log_size` | `16MiB` | Job log size |
| `limits.max_blob_render_size` | `1MiB` | Larger files are download-only in the UI |
| `limits.max_diff_files` / `max_diff_lines` / `max_diff_file_size` | `300` / `5000` / `500KiB` | Diff limits |
| `ci.default_job_timeout` | `1h` | Job timeout without `timeout:` |
| `ci.default_artifact_expiry` | `30d` | Artifact expiry without `expire_in:` |
| `webhooks.allow_local_network` | `false` | Allow webhooks to private networks (loopback/link-local never) |
| `mcp.enabled` | `false` | MCP server at `POST /mcp` and the user page User settings → MCP ([SPEC-MCP.md](SPEC-MCP.md)) |
| `mcp.max_calls_per_minute` | `120` | Tool calls per minute per MCP token |
| `mcp.audit_retention` | `90d` | How long the MCP activity log is kept |

A push, artifact or upload over its limit is still read and discarded for up to twice the limit
(at least 64 MiB) so that, behind a proxy like nginx, the client sees the real error (413, or
git's message) instead of a 502; bodies beyond that are cut off.

OIDC callback URL to register at the provider: `<external_url>/-/auth/oidc/<name>/callback`.

## Command line

- `gitrs serve`
- `gitrs admin reset-link <user>`: one-time link to set a new password (the server never knows passwords)
- `gitrs backup <dir>`: consistent copy of the database; the rest of `data_dir` can be copied live

## CI runners

Create an instance runner in Admin → Runners (or `POST /api/v4/user/runners`), then:

```sh
gitlab-runner register --url https://git.example.com --token glrt-…
```

## MCP (AI assistants)

Set `mcp.enabled = true`, then create a token in User settings → MCP. A token's limits are:
- its level: `read` (the default), `write` or `destructive`;
- its toolsets: `repo`, `issues`, `mrs`, `ci` and `admin` (all but `admin` by default);
- its projects: all you can see, or a list;
- its branch patterns: default `llm/*`; tools that commit to, create, delete or merge into a branch work only on matching branches.

It never exceeds your own permissions. Connect any client that speaks MCP over Streamable HTTP with
a bearer token (OAuth-only connectors cannot), for example Claude Code:

```sh
claude mcp add --transport http gitrs https://git.example.com/mcp --header "Authorization: Bearer gmcp-…"
```

The same page shows every call live, with filters, and pauses or revokes tokens. Details are in
[SPEC-MCP.md](SPEC-MCP.md).

<p align="center">
  <img src="docs/screenshots/mcp-dark.webp" alt="MCP tokens and activity" width="700"><br>
  <sub>MCP tokens and their activity: a <code>write</code> token is refused a merge, which needs <code>destructive</code></sub>
</p>

## Build from source

The web UI is embedded into the binary, so build it first:

```sh
cd web && npm ci && npm run build && cd ..
cargo build --release
```

Or build the container image (Node only in the build stage, final image: binary + git):

```sh
podman build -t gitrs .
```

## Releases

`scripts/release.sh v1.2.3 [notes.md]` builds the `amd64` and `arm64` images locally (arm64 through
QEMU), pushes the multi-arch image to GHCR as `1.2.3` and `latest`, and creates the GitHub release
with the static binaries and `SHA256SUMS`. It needs `podman` and `gh` with the `write:packages` scope.
The `release` GitHub Action does the same on demand, but QEMU makes it slow, so it only runs by hand.

## Tests

- `cargo test`: unit tests (config, crypto, diff, markdown, CI parser and rules, …)
- `cd web && npm test && npm run check-licenses`
- `cargo deny check`: licenses and advisories (spec §15)
- End to end, against a running instance behind TLS (`tests/e2e`, `npm ci` there first):
  `opaque.mjs` (registration/login/key confirmation), `mfa.mjs` (TOTP, recovery codes, passkeys with
  a software authenticator), `oidc.mjs` (test identity provider), `webhook.mjs`,
  `capture-proxy.mjs` (checks that no request carries the password)
- `tests/e2e/screenshots.mjs`: regenerates the screenshots below from a running instance
- `tests/openapi/validate.py`: calls every API endpoint and validates responses against GitLab
  19.6's published OpenAPI

## License

GPL-3.0-or-later, see [LICENSE](LICENSE). gitrs is an independent project, not affiliated with, endorsed, sponsored or approved by GitLab Inc.
GITLAB is a trademark of GitLab Inc. in the United States and other countries and regions.
