<p align="center">
  <img src="web/public/favicon.svg" width="96" alt="gitrs logo">
</p>

<h1 align="center">gitrs</h1>

<p align="center">
  <b>Your own forge, compatible with GitLab&trade;, in a single 33 MB binary.</b><br>
  Git hosting, merge requests, issues, CI/CD, groups, wikis and registries for homelabs and small teams.<br>
  It speaks the GitLab API v4, works with <code>glab</code> and the official <code>gitlab-runner</code>, and runs on a Raspberry Pi.
</p>

<p align="center">
  <sub>GITLAB is a trademark of GitLab Inc. in the United States and other countries and regions. gitrs is an independent project, not affiliated with, endorsed, sponsored or approved by GitLab Inc.</sub>
</p>

<p align="center">
  <img alt="idle RAM ~23 MB" src="https://img.shields.io/badge/idle%20RAM-~23%20MB-2ea44f">
  <img alt="image ~56 MB" src="https://img.shields.io/badge/container-~56%20MB-0969da">
  <img alt="GitLab API v4" src="https://img.shields.io/badge/GitLab%20API%20v4-322%20endpoints%20checked-fc6d26">
  <img alt="passwords never leave the browser" src="https://img.shields.io/badge/auth-OPAQUE%20%2B%20passkeys-8250df">
  <img alt="license" src="https://img.shields.io/badge/license-GPL--3.0--or--later-lightgrey">
</p>

<p align="center">
  <img src="docs/screenshots/project-dark.webp" alt="Project overview" width="900">
</p>

## Why gitrs

- **Small.** One static Rust binary, SQLite and the `git` binary: no PostgreSQL, Redis, Sidekiq or Gitaly.
  ~23 MB of RAM at idle with 100 repositories and 1,000 issues; packs stream from `git` to the client,
  so cloning a 1 GB repository adds ~132 KB. Multi-arch (`amd64`, `arm64`) image of ~56 MB that runs
  read-only as uid 10001.
- **Secure.** Passwords never leave the browser ([OPAQUE](https://datatracker.ietf.org/doc/draft-irtf-cfrg-opaque/));
  passkeys, TOTP and OIDC; secrets encrypted at rest, tokens stored as hashes; scoped tokens, CSRF
  protection, rate-limited sign-in; outbound requests (webhooks, mirrors, remote CI includes) never
  reach loopback or link-local addresses. `cargo deny` and an npm license check gate every build. No telemetry.
- **Compatible.** 322 GitLab API v4 endpoints, each called and checked against GitLab 19.6's OpenAPI.
  `glab`, `gitlab-runner` 19.6, `git-lfs`, `npm`, `cargo`, `docker` and `podman` work with it unchanged.

## Features

| Area | What you get |
|---|---|
| **Code** | Tree with last commit per file, blame, history, compare, archives, web editor; code and commit search; commit graph and contributors; branches, tags, protected branches; forks with cross-project MRs; Git LFS; push and pull mirrors |
| **Merge requests** | Diffs with inline threads, applicable suggestions, draft reviews, approval rules and CODEOWNERS, conflict resolution in the browser, server-side rebase, cherry-pick and revert, squash, auto-merge, MR pipelines |
| **Planning** | Issues with threads, reactions, task lists, linked and blocking issues, quick actions, templates and description history; scoped and prioritized labels, milestones, Kanban boards, to-dos |
| **CI/CD** | `gitlab-runner` pipelines with live logs, artifacts and an artifact browser; schedules in any time zone; JUnit reports and coverage; environments and deployments; child and multi-project pipelines; `parallel:matrix`, `rules:changes`, `include`, `!reference`; instance, group and project runners |
| **Groups** | Subgroups up to 8 levels with `/group/sub/project` URLs and remotes; inherited roles, labels, milestones, CI variables and runners; group issue and MR lists; project transfer |
| **Wiki and snippets** | Markdown wikis with history and attachments, also as `<project>.wiki.git`; personal and project snippets with several files |
| **Registries** | Packages (generic, npm, NuGet, Cargo) and an OCI container registry on `/v2/`, both usable from CI with the job token |
| **Identity** | Several commit emails, SSH and GPG signed commits with a Verified badge, status and profile |
| **Everything else** | Releases, webhooks with delivery log, MCP server for AI assistants, 18 navigation and 21 syntax themes, light/dark mode, admin UI and CLI |

The design, its decisions and its limits are in [SPEC.md](SPEC.md) (Italian); the 1.1–2.0 additions in
[SPEC-EVOLUTIVA.md](SPEC-EVOLUTIVA.md).

## Screenshots

| | |
|---|---|
| ![Files](docs/screenshots/files-dark.webp) | ![Blame](docs/screenshots/blame-dark.webp) |
| A source file next to the repository's file tree | Blame, commit by commit |
| ![Web editor](docs/screenshots/editor-dark.webp) | ![Project switcher](docs/screenshots/switcher-dark.webp) |
| The web editor | Jumping to another project from the sidebar (`p`) |
| ![Issue](docs/screenshots/issue-dark.webp) | ![Issue board](docs/screenshots/board-light.webp) |
| Issue with tasks, reactions, scoped labels and a blocking link | Kanban board on scoped labels |
| ![Suggestion](docs/screenshots/suggestion-dark.webp) | ![Conflicts](docs/screenshots/conflicts-dark.webp) |
| A review suggestion, ready to apply | Resolving a conflict in the browser |
| ![Test report](docs/screenshots/tests-dark.webp) | ![Environments](docs/screenshots/environments-dark.webp) |
| JUnit test report and coverage of a pipeline | Environments and their deployments |
| ![Group](docs/screenshots/group-dark.webp) | ![Commit graph](docs/screenshots/graph-dark.webp) |
| A group with a subgroup and its projects | Commit graph of all branches and tags |
| ![Wiki](docs/screenshots/wiki-light.webp) | ![Packages](docs/screenshots/packages-light.webp) |
| Project wiki, also a git repository | Package registry with npm and generic packages |
| ![Container registry](docs/screenshots/registry-dark.webp) | ![Profile](docs/screenshots/profile-dark.webp) |
| Image tags in the container registry | A profile with its contribution calendar |
| ![Project settings](docs/screenshots/settings-dark.webp) | ![Themes](docs/screenshots/themes-dark.webp) |
| Project settings, one collapsible block per topic | Themes and appearance |
| ![MCP](docs/screenshots/mcp-dark.webp) | |
| MCP tokens and their activity | |

## Quick start

```sh
podman run -d --name gitrs --read-only --tmpfs /tmp -p 8080:8080 -v gitrs-data:/data \
  -e GITRS_EXTERNAL_URL=https://git.example.com ghcr.io/paol0b/gitrs:latest
podman logs gitrs   # one-time link (24 h) to set the root password; reprinted at every start until used
```

While this repository is private, so is the image: `podman login ghcr.io` with a `read:packages` token first.
Each [release](../../releases) also ships static binaries for `linux-amd64` and `linux-arm64`; they need
`git` 2.40 or newer on the `PATH`.

TLS is terminated by a reverse proxy (`external_url` must be `https://`). It must not buffer request
bodies and must accept large ones: git pushes, LFS objects, packages (npm publishes are base64, ~4/3 of
the tarball) and image layers on `/v2/`. With nginx:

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

List the proxy in `trusted_proxies`, so client IPs (rate limiting) come from `X-Forwarded-For`.

## Configuration

A TOML file (`--config` or `GITRS_CONFIG`). Every key can be overridden with `GITRS_<KEY>`, nesting
with `__` (for example `GITRS_LIMITS__MAX_PUSH_SIZE=2GiB`).

| Key | Default | Meaning |
|---|---|---|
| `external_url` | required | Public `https://` URL |
| `listen`, `workers` | `0.0.0.0:8080`, `2` | HTTP listener, Tokio worker threads |
| `data_dir` | `/data` | All state: `gitrs.db`, `master.key`, `repos/` (with `<id>.wiki.git`), `artifacts/`, `job-logs/`, `uploads/`, `lfs/`, `packages/`, `registry/` |
| `trusted_proxies` | empty | Proxy IPs or CIDRs whose `X-Forwarded-For` is trusted |
| `registration.open` | `false` | Self sign-up (also in Admin → Settings) |
| `groups.creation` | `users` | Who creates top-level groups: `users` or `admins` |
| `identity.auto_confirm_emails` | `false` | Confirm commit emails when added (otherwise a verified OIDC email or an administrator) |
| `oidc.<name>.{issuer,client_id,client_secret_file,auto_create}` | — | OIDC providers; callback `<external_url>/-/auth/oidc/<name>/callback` |
| `lfs.enabled`, `packages.enabled`, `registry.enabled` | `true` | Git LFS, package registry, container registry |
| `limits.max_push_size` | `1GiB` | Largest push |
| `limits.max_lfs_object_size`, `max_package_size`, `max_registry_blob_size` | `2GiB`, `512MiB`, `2GiB` | Largest LFS object, package file, image layer |
| `limits.max_artifact_size`, `max_upload_size`, `max_job_log_size`, `max_junit_size` | `100MiB`, `100MiB`, `16MiB`, `10MiB` | Job artifacts, attachments and release files, job log, compressed JUnit report |
| `limits.max_registry_project_size` | `50GiB` | Container images of a project, uploads in progress included |
| `limits.max_git_processes` | `4` | Concurrent git processes; one client (user or address) gets all but one |
| `limits.max_blob_render_size` | `1MiB` | Larger files are download-only in the UI |
| `limits.max_diff_files`, `max_diff_lines`, `max_diff_file_size` | `300`, `5000`, `500KiB` | Diff limits |
| `ci.default_job_timeout`, `ci.default_artifact_expiry` | `1h`, `30d` | Defaults for `timeout:` and `expire_in:` |
| `outbound.allow_local_network` | `false` | Let webhooks, mirrors and `include:remote` reach private networks (never loopback or link-local) |
| `search.code_timeout` | `10s` | Longest code search |
| `mirrors.min_interval` | `30m` | Pull mirror interval |
| `mcp.enabled`, `mcp.max_calls_per_minute`, `mcp.audit_retention` | `false`, `120`, `90d` | MCP server at `POST /mcp` ([SPEC-MCP.md](SPEC-MCP.md)) |

Over a size limit the request gets 413 (or git's own message). The body is still read and dropped up to
twice the limit (at least 64 MiB), so a proxy shows the real error instead of a 502.

## Usage notes

- **CLI**: `gitrs serve`; `gitrs admin reset-link <user>` prints a one-time link to set a new password
  (the server never knows passwords); `gitrs backup <dir>` writes a consistent copy of the database
  (the rest of `data_dir` can be copied live).
- **Runners**: create one in Admin → Runners, a group's or a project's CI/CD settings, or with
  `POST /api/v4/user/runners`, then `gitlab-runner register --url https://git.example.com --token glrt-…`.
  A group or project runner works while whoever registered it (and, for a project, whoever enabled it
  there) is an Owner of the group or a Maintainer of the project, or of the one through which it was enabled
  there; another one takes it over by resetting its token. Jobs it already holds end with it. Mirrors likewise stop with the
  role of the Maintainer who set them up, until another one saves them again.
- **Schedules**: a scheduled pipeline runs as the owner of the schedule, with what the owner may read
  (`include:project`, multi-project triggers, images), and with the CI file of the branch. Only the owner
  edits a schedule. Whoever can push to its branch decides what it runs, so give schedules of shared
  branches to an account without access to unrelated private projects.
- **Pipeline variables**: encrypted at rest; pipeline webhooks carry their names, not their values.
- **Packages**: under `/api/v4/projects/<id>/packages/` (`generic`, `npm`, `nuget`, `cargo`); each
  package page shows the client setup. Cargo uses the sparse index
  `sparse+https://<host>/api/v4/projects/<id>/packages/cargo/` with `credential-provider = ["cargo:token"]`.
  The manifest of one npm version, or the index line of one crate version, may take 1 MiB.
- **Container images**: `docker login <host>` with a token that has `read_registry` or `write_registry`;
  images are `<host>/<project path>[/<name>]`, up to two levels below the project. Jobs get
  `CI_REGISTRY`, `CI_REGISTRY_IMAGE`, `CI_REGISTRY_USER` and `CI_REGISTRY_PASSWORD`. Deleting images
  needs Maintainer. The path of a group or project does not change while images, or npm packages in the
  scope of a top-level group, carry it.
- **MCP**: set `mcp.enabled = true` and create a token in User settings → MCP. A token is limited by
  level (`read`, `write`, `destructive`), toolsets, projects and branch patterns (default `llm/*`), and
  never exceeds your own permissions; the pipelines it causes reach no other project either. Example:
  `claude mcp add --transport http gitrs https://git.example.com/mcp --header "Authorization: Bearer gmcp-…"`.
- **Accounts**: changing credentials (password, second factors, passkeys, connected accounts, tokens)
  and administering users ask for a proof of identity if you signed in more than 15 minutes ago. A
  reset link also revokes the user's access tokens and removes their passkeys, authenticator app, recovery
  codes and connected accounts; a password change revokes the tokens if you ask for it. Only an
  administrator gives out the username of a deleted account again.
- **Upgrading from 2.0**: public emails carried over from 1.0 stop counting as confirmed (except those
  of administrators or verified by an OIDC provider) until an administrator confirms them in Admin →
  Users; CI caches start empty, because protected branches now have their own; a project runner that
  someone else enabled on a further project must be enabled there again.

## Build and test

```sh
cd web && npm ci && npm run build && cd ..   # the UI is embedded into the binary
cargo build --release                         # or: podman build -t gitrs .
```

- `cargo test`; `cd web && npm test && npm run check-licenses`; `cargo deny check`.
- `tests/e2e/` (against a running instance behind TLS, `npm ci` there first): OPAQUE, MFA, OIDC,
  webhooks, a proxy check that no request carries the password, and `seed-demo.mjs` with
  `screenshots.mjs`, which fill an empty instance with demo data and capture the images above.
- `tests/openapi/validate.py` calls every API endpoint and checks the answers against GitLab 19.6's OpenAPI.
- `scripts/release.sh v1.2.3 [notes.md]` builds and pushes the multi-arch image and creates the GitHub
  release with static binaries and `SHA256SUMS` (needs `podman` and `gh` with `write:packages`).

## License

GPL-3.0-or-later, see [LICENSE](LICENSE). gitrs is an independent project, not affiliated with, endorsed, sponsored or approved by GitLab Inc.
GITLAB is a trademark of GitLab Inc. in the United States and other countries and regions.
