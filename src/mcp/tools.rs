//! Tool registry (§9, §15.2), argument validation, the in-process bridge to the API v4 and the
//! adapters. The registry is the only description of a tool: `tools/list`, the permission
//! checks, the annotations, the UI preview and the activity log all read it.

use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use base64::Engine;
use serde_json::{Map, Value, json};
use tokio::io::AsyncBufReadExt;
use tower::ServiceExt;

use super::Token;
use crate::auth::Auth;
use crate::error::ApiError;
use crate::models::{Project, User};
use crate::state::AppState;

// ---- Levels, toolsets, schema types ----

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Level {
    Read = 0,
    Write = 1,
    Destructive = 2,
}

impl Level {
    pub fn name(self) -> &'static str {
        match self {
            Level::Read => "read",
            Level::Write => "write",
            Level::Destructive => "destructive",
        }
    }
    pub fn from_i64(n: i64) -> Option<Level> {
        match n {
            0 => Some(Level::Read),
            1 => Some(Level::Write),
            2 => Some(Level::Destructive),
            _ => None,
        }
    }
    pub fn parse(s: &str) -> Option<Level> {
        [Level::Read, Level::Write, Level::Destructive]
            .into_iter()
            .find(|l| l.name() == s)
    }
}

pub const TOOLSETS: [&str; 5] = ["repo", "issues", "mrs", "ci", "admin"];
pub const DEFAULT_TOOLSETS: [&str; 4] = ["repo", "issues", "mrs", "ci"];

#[derive(Clone, Copy)]
pub enum Ty {
    Str,
    Int(i64, i64),
    Bool,
    Enum(&'static [&'static str]),
    Strs,
    Obj(&'static [P]),
    Objs(&'static [P]),
}

#[derive(Clone, Copy)]
pub struct P {
    pub name: &'static str,
    pub ty: Ty,
    pub req: bool,
    pub desc: &'static str,
}

const fn p(name: &'static str, ty: Ty) -> P {
    P {
        name,
        ty,
        req: false,
        desc: "",
    }
}

impl P {
    const fn req(self) -> P {
        P { req: true, ..self }
    }
    const fn d(self, desc: &'static str) -> P {
        P { desc, ..self }
    }
}

const S: Ty = Ty::Str;
const B: Ty = Ty::Bool;
const ID: Ty = Ty::Int(1, i64::MAX);
const LINE: Ty = Ty::Int(1, i64::MAX);

pub type R = Result<Out, ToolError>;
type BoxFut = Pin<Box<dyn Future<Output = R> + Send>>;

pub struct Tool {
    pub name: &'static str,
    pub toolset: &'static str,
    pub level: Level,
    pub idempotent: bool,
    /// Takes `project` (all tools but `whoami` and `list_projects`).
    pub project: bool,
    /// Takes `page` and `per_page`.
    pub list: bool,
    pub description: &'static str,
    pub params: &'static [P],
    pub run: fn(Arc<Call>) -> BoxFut,
}

const PROJECT: P = p("project", S).req().d("Path (user/project) or numeric id");
const PAGE: P = p("page", Ty::Int(1, 100_000));
const PER_PAGE: P = p("per_page", Ty::Int(1, 100));
const REF: P = p("ref", S).d("Branch, tag or SHA; default: default branch");
const START: P = p("start_line", LINE);
const END: P = p("end_line", LINE);
const USERS: Ty = Ty::Strs;
const STATE_IO: Ty = Ty::Enum(&["opened", "closed"]);
const ACCESS: Ty = Ty::Enum(&["guest", "reporter", "developer", "maintainer"]);
const PROTECT: Ty = Ty::Enum(&["no_access", "developer", "maintainer", "admin"]);
const PIPELINE_STATUS: Ty = Ty::Enum(&[
    "created",
    "waiting_for_resource",
    "preparing",
    "pending",
    "running",
    "success",
    "failed",
    "canceled",
    "canceling",
    "skipped",
    "manual",
    "scheduled",
]);
const ACTIONS: &[P] = &[
    p("action", Ty::Enum(&["create", "update", "delete", "move"])).req(),
    p("path", S).req(),
    p("content", S),
    p("encoding", Ty::Enum(&["text", "base64"])),
    p("previous_path", S),
    p("last_commit_id", S),
];
const POSITION: &[P] = &[
    p("path", S).req(),
    p("line", LINE).req(),
    p("side", Ty::Enum(&["new", "old"])),
];
const VARIABLES: &[P] = &[p("key", S).req(), p("value", S).req()];

macro_rules! tool {
    ($name:ident, $set:literal, $lvl:ident, idem=$idem:literal, project=$proj:literal, list=$list:literal, $desc:literal, [$($p:expr),* $(,)?]) => {
        Tool {
            name: stringify!($name),
            toolset: $set,
            level: Level::$lvl,
            idempotent: $idem,
            project: $proj,
            list: $list,
            description: $desc,
            params: &[$($p),*],
            run: |c| Box::pin($name(c)),
        }
    };
}

/// Fixed order: `tools/list` returns the allowed subset in this order.
pub static TOOLS: &[Tool] = &[
    // Base
    tool!(
        whoami,
        "base",
        Read,
        idem = true,
        project = false,
        list = false,
        "Call first. Your user, this token's level, toolsets, projects, branch patterns, expiry and limits.",
        []
    ),
    tool!(
        list_projects,
        "base",
        Read,
        idem = true,
        project = false,
        list = true,
        "Projects this token can reach.",
        [p("search", S)]
    ),
    tool!(
        get_project,
        "base",
        Read,
        idem = true,
        project = true,
        list = false,
        "Project details, default branch and your role.",
        []
    ),
    // repo
    tool!(
        list_tree,
        "repo",
        Read,
        idem = true,
        project = true,
        list = true,
        "Files and directories under `path` at a ref.",
        [REF, p("path", S), p("recursive", B)]
    ),
    tool!(
        get_file,
        "repo",
        Read,
        idem = true,
        project = true,
        list = false,
        "Read a file: metadata, then raw lines in block 2 (binary: metadata only). Without a range: first 2000 lines or 256 KiB.",
        [p("path", S).req(), REF, START, END]
    ),
    tool!(
        search_code,
        "repo",
        Read,
        idem = true,
        project = true,
        list = false,
        "git grep at a ref. Fixed string unless `regex`; case-insensitive unless `case_sensitive`.",
        [
            p("query", S).req(),
            REF,
            p("path", S),
            p("regex", B),
            p("case_sensitive", B),
            p("max_results", Ty::Int(1, 200)).d("Default 50")
        ]
    ),
    tool!(
        list_commits,
        "repo",
        Read,
        idem = true,
        project = true,
        list = true,
        "Commit history of a ref, newest first.",
        [
            REF,
            p("path", S),
            p("author", S).d("Substring of author name or e-mail"),
            p("since", S).d("ISO 8601"),
            p("until", S).d("ISO 8601")
        ]
    ),
    tool!(
        get_commit,
        "repo",
        Read,
        idem = true,
        project = true,
        list = false,
        "Commit metadata, parents and changed files with added and removed lines.",
        [p("sha", S).req()]
    ),
    tool!(
        get_commit_diff,
        "repo",
        Read,
        idem = true,
        project = true,
        list = false,
        "Unified diff of a commit against its first parent, in block 2.",
        [p("sha", S).req(), p("path", S)]
    ),
    tool!(
        compare_refs,
        "repo",
        Read,
        idem = true,
        project = true,
        list = false,
        "Commits and unified diff (block 2) from the merge base of `base` to `head`.",
        [p("base", S).req(), p("head", S).req(), p("path", S)]
    ),
    tool!(
        blame_file,
        "repo",
        Read,
        idem = true,
        project = true,
        list = false,
        "Blame as line ranges with commit, author, date and title, without the text. At most 500 lines per call.",
        [p("path", S).req(), REF, START, END]
    ),
    tool!(
        list_branches,
        "repo",
        Read,
        idem = true,
        project = true,
        list = true,
        "Branches; `writable` = this token may move the branch.",
        [p("search", S)]
    ),
    tool!(
        list_tags,
        "repo",
        Read,
        idem = true,
        project = true,
        list = true,
        "Tags, newest first; `target` is what delete_tag expects as expected_sha.",
        [p("search", S)]
    ),
    tool!(
        list_releases,
        "repo",
        Read,
        idem = true,
        project = true,
        list = true,
        "Releases, newest first.",
        []
    ),
    tool!(
        create_branch,
        "repo",
        Write,
        idem = false,
        project = true,
        list = false,
        "Create branch `name` at `from` (branch, tag or SHA).",
        [p("name", S).req(), p("from", S).req()]
    ),
    tool!(
        commit_files,
        "repo",
        Write,
        idem = false,
        project = true,
        list = false,
        "One commit of up to 100 file actions on `branch`, all or none. update, delete and move need last_commit_id from get_file.",
        [
            p("branch", S).req(),
            p("message", S).req(),
            p("actions", Ty::Objs(ACTIONS)).req(),
            p("start_branch", S).d("Only when `branch` does not exist yet: create it from here")
        ]
    ),
    tool!(
        create_tag,
        "repo",
        Write,
        idem = false,
        project = true,
        list = false,
        "Create tag `name` at `ref`; annotated when `message` is given.",
        [p("name", S).req(), p("ref", S).req(), p("message", S)]
    ),
    tool!(
        create_release,
        "repo",
        Write,
        idem = false,
        project = true,
        list = false,
        "Create the release of an existing tag.",
        [p("tag", S).req(), p("name", S), p("description", S)]
    ),
    tool!(
        delete_branch,
        "repo",
        Destructive,
        idem = true,
        project = true,
        list = false,
        "Delete branch `name` if it still points to `expected_sha`.",
        [p("name", S).req(), p("expected_sha", S).req()]
    ),
    tool!(
        delete_tag,
        "repo",
        Destructive,
        idem = true,
        project = true,
        list = false,
        "Delete tag `name` if its target is still `expected_sha`.",
        [p("name", S).req(), p("expected_sha", S).req()]
    ),
    tool!(
        delete_release,
        "repo",
        Destructive,
        idem = true,
        project = true,
        list = false,
        "Delete the release of `tag`; the git tag stays.",
        [p("tag", S).req()]
    ),
    // issues
    tool!(
        list_issues,
        "issues",
        Read,
        idem = true,
        project = true,
        list = true,
        "Issues, newest first.",
        [
            p("state", Ty::Enum(&["opened", "closed", "all"])).d("Default opened"),
            p("labels", Ty::Strs).d("All must match"),
            p("milestone", S).d("Title"),
            p("assignee", S).d("Username"),
            p("author", S).d("Username"),
            p("search", S)
        ]
    ),
    tool!(
        get_issue,
        "issues",
        Read,
        idem = true,
        project = true,
        list = false,
        "One issue with its description.",
        [p("iid", ID).req()]
    ),
    tool!(
        list_issue_comments,
        "issues",
        Read,
        idem = true,
        project = true,
        list = true,
        "Comments of an issue, oldest first.",
        [p("iid", ID).req()]
    ),
    tool!(
        list_labels,
        "issues",
        Read,
        idem = true,
        project = true,
        list = true,
        "Labels of the project.",
        []
    ),
    tool!(
        list_milestones,
        "issues",
        Read,
        idem = true,
        project = true,
        list = true,
        "Milestones of the project.",
        [p("state", Ty::Enum(&["active", "closed"]))]
    ),
    tool!(
        create_issue,
        "issues",
        Write,
        idem = false,
        project = true,
        list = false,
        "Create an issue. Labels, assignees (usernames) and milestone (title) must exist.",
        [
            p("title", S).req(),
            p("description", S),
            p("labels", Ty::Strs),
            p("assignees", USERS),
            p("milestone", S)
        ]
    ),
    tool!(
        update_issue,
        "issues",
        Write,
        idem = true,
        project = true,
        list = false,
        "Change only the fields passed. `labels` and `assignees` replace the set; `milestone: \"\"` removes it.",
        [
            p("iid", ID).req(),
            p("title", S),
            p("description", S),
            p("labels", Ty::Strs),
            p("add_labels", Ty::Strs),
            p("remove_labels", Ty::Strs),
            p("assignees", USERS),
            p("milestone", S),
            p("state", STATE_IO)
        ]
    ),
    tool!(
        add_issue_comment,
        "issues",
        Write,
        idem = false,
        project = true,
        list = false,
        "Comment on an issue.",
        [p("iid", ID).req(), p("body", S).req()]
    ),
    tool!(
        delete_issue,
        "issues",
        Destructive,
        idem = true,
        project = true,
        list = false,
        "Delete an issue.",
        [p("iid", ID).req()]
    ),
    // mrs
    tool!(
        list_mrs,
        "mrs",
        Read,
        idem = true,
        project = true,
        list = true,
        "Merge requests, newest first.",
        [
            p("state", Ty::Enum(&["opened", "merged", "closed", "all"])).d("Default opened"),
            p("source_branch", S),
            p("target_branch", S),
            p("author", S).d("Username"),
            p("labels", Ty::Strs),
            p("search", S)
        ]
    ),
    tool!(
        get_mr,
        "mrs",
        Read,
        idem = true,
        project = true,
        list = false,
        "One merge request: description, mergeability, approvals, head SHA and latest pipeline.",
        [p("iid", ID).req()]
    ),
    tool!(
        get_mr_diff,
        "mrs",
        Read,
        idem = true,
        project = true,
        list = false,
        "Unified diff of a merge request, in block 2.",
        [p("iid", ID).req(), p("path", S)]
    ),
    tool!(
        list_mr_discussions,
        "mrs",
        Read,
        idem = true,
        project = true,
        list = true,
        "Discussions of a merge request with diff positions.",
        [p("iid", ID).req(), p("unresolved_only", B)]
    ),
    tool!(
        create_mr,
        "mrs",
        Write,
        idem = false,
        project = true,
        list = false,
        "Open a merge request. Labels and users (usernames) must exist.",
        [
            p("source_branch", S).req(),
            p("target_branch", S).req(),
            p("title", S).req(),
            p("description", S),
            p("labels", Ty::Strs),
            p("assignees", USERS),
            p("reviewers", USERS),
            p("draft", B)
        ]
    ),
    tool!(
        update_mr,
        "mrs",
        Write,
        idem = true,
        project = true,
        list = false,
        "Change only the fields passed. `labels`, `assignees` and `reviewers` replace the set.",
        [
            p("iid", ID).req(),
            p("title", S),
            p("description", S),
            p("labels", Ty::Strs),
            p("add_labels", Ty::Strs),
            p("remove_labels", Ty::Strs),
            p("assignees", USERS),
            p("reviewers", USERS),
            p("target_branch", S),
            p("draft", B),
            p("state", STATE_IO)
        ]
    ),
    tool!(
        add_mr_comment,
        "mrs",
        Write,
        idem = false,
        project = true,
        list = false,
        "Comment on a merge request: new discussion, reply (`discussion_id`) or comment on a diff line (`position`).",
        [
            p("iid", ID).req(),
            p("body", S).req(),
            p("discussion_id", S),
            p("position", Ty::Obj(POSITION))
        ]
    ),
    tool!(
        resolve_mr_discussion,
        "mrs",
        Write,
        idem = true,
        project = true,
        list = false,
        "Resolve or reopen a discussion.",
        [
            p("iid", ID).req(),
            p("discussion_id", S).req(),
            p("resolved", B).req()
        ]
    ),
    tool!(
        set_mr_approval,
        "mrs",
        Write,
        idem = true,
        project = true,
        list = false,
        "Approve or withdraw your approval.",
        [p("iid", ID).req(), p("approved", B).req()]
    ),
    tool!(
        merge_mr,
        "mrs",
        Destructive,
        idem = false,
        project = true,
        list = false,
        "Merge if the head is still `expected_sha` (get_mr `sha`). Target branch, and source if deleted, must match the token's patterns.",
        [
            p("iid", ID).req(),
            p("expected_sha", S).req(),
            p("squash", B),
            p("delete_source_branch", B)
        ]
    ),
    // ci
    tool!(
        list_pipelines,
        "ci",
        Read,
        idem = true,
        project = true,
        list = true,
        "Pipelines, newest first.",
        [p("ref", S), p("status", PIPELINE_STATUS)]
    ),
    tool!(
        get_pipeline,
        "ci",
        Read,
        idem = true,
        project = true,
        list = false,
        "A pipeline and all its jobs.",
        [p("pipeline_id", ID).req()]
    ),
    tool!(
        get_job_log,
        "ci",
        Read,
        idem = true,
        project = true,
        list = false,
        "Job log as plain text in block 2, without ANSI codes. Default: last 200 lines; at most 2000 per call.",
        [p("job_id", ID).req(), START, END]
    ),
    tool!(
        create_pipeline,
        "ci",
        Write,
        idem = false,
        project = true,
        list = false,
        "Run a pipeline on a branch or tag.",
        [p("ref", S).req(), p("variables", Ty::Objs(VARIABLES))]
    ),
    tool!(
        retry_pipeline,
        "ci",
        Write,
        idem = false,
        project = true,
        list = false,
        "Retry the failed and canceled jobs of a pipeline.",
        [p("pipeline_id", ID).req()]
    ),
    tool!(
        cancel_pipeline,
        "ci",
        Write,
        idem = true,
        project = true,
        list = false,
        "Cancel the running jobs of a pipeline.",
        [p("pipeline_id", ID).req()]
    ),
    tool!(
        retry_job,
        "ci",
        Write,
        idem = false,
        project = true,
        list = false,
        "Run a finished job again.",
        [p("job_id", ID).req()]
    ),
    tool!(
        cancel_job,
        "ci",
        Write,
        idem = true,
        project = true,
        list = false,
        "Cancel a job.",
        [p("job_id", ID).req()]
    ),
    tool!(
        play_job,
        "ci",
        Write,
        idem = false,
        project = true,
        list = false,
        "Start a manual job.",
        [p("job_id", ID).req()]
    ),
    // admin
    tool!(
        list_members,
        "admin",
        Read,
        idem = true,
        project = true,
        list = true,
        "Project members and their roles.",
        []
    ),
    tool!(
        list_variables,
        "admin",
        Read,
        idem = true,
        project = true,
        list = true,
        "CI variables: key and flags, never the value.",
        []
    ),
    tool!(
        list_protected_branches,
        "admin",
        Read,
        idem = true,
        project = true,
        list = true,
        "Protected branch rules.",
        []
    ),
    tool!(
        set_member,
        "admin",
        Destructive,
        idem = true,
        project = true,
        list = false,
        "Add a member or change their role.",
        [p("username", S).req(), p("access_level", ACCESS).req()]
    ),
    tool!(
        remove_member,
        "admin",
        Destructive,
        idem = true,
        project = true,
        list = false,
        "Remove a member.",
        [p("username", S).req()]
    ),
    tool!(
        set_variable,
        "admin",
        Destructive,
        idem = true,
        project = true,
        list = false,
        "Create or replace a CI variable. The value is never returned or logged.",
        [
            p("key", S).req(),
            p("value", S).req(),
            p("protected", B),
            p("masked", B)
        ]
    ),
    tool!(
        delete_variable,
        "admin",
        Destructive,
        idem = true,
        project = true,
        list = false,
        "Delete a CI variable.",
        [p("key", S).req()]
    ),
    tool!(
        protect_branch,
        "admin",
        Destructive,
        idem = false,
        project = true,
        list = false,
        "Protect a branch name or wildcard. Levels default to maintainer.",
        [
            p("name", S).req(),
            p("push_level", PROTECT),
            p("merge_level", PROTECT),
            p("allow_force_push", B)
        ]
    ),
    tool!(
        unprotect_branch,
        "admin",
        Destructive,
        idem = true,
        project = true,
        list = false,
        "Remove a branch protection.",
        [p("name", S).req()]
    ),
    tool!(
        update_project,
        "admin",
        Destructive,
        idem = true,
        project = true,
        list = false,
        "Change the description and/or default branch.",
        [p("description", S), p("default_branch", S)]
    ),
];

pub fn find(name: &str) -> Option<&'static Tool> {
    TOOLS.iter().find(|t| t.name == name)
}

pub fn allowed(t: &Tool, level: Level, toolsets: &[String]) -> bool {
    t.level <= level && (t.toolset == "base" || toolsets.iter().any(|s| s == t.toolset))
}

pub fn list_json(level: Level, toolsets: &[String]) -> Vec<Value> {
    TOOLS
        .iter()
        .filter(|t| allowed(t, level, toolsets))
        .map(tool_json)
        .collect()
}

pub fn description(t: &Tool) -> String {
    format!("[{}] {}", t.level.name(), t.description)
}

fn all_params(t: &Tool) -> Vec<P> {
    let mut v = vec![];
    if t.project {
        v.push(PROJECT);
    }
    v.extend_from_slice(t.params);
    if t.list {
        v.extend([PAGE, PER_PAGE]);
    }
    v
}

fn ty_schema(ty: Ty) -> Value {
    match ty {
        Ty::Str => json!({"type": "string"}),
        Ty::Bool => json!({"type": "boolean"}),
        Ty::Int(min, max) => {
            let mut v = json!({"type": "integer", "minimum": min});
            if max != i64::MAX {
                v["maximum"] = json!(max);
            }
            v
        }
        Ty::Enum(e) => json!({"type": "string", "enum": e}),
        Ty::Strs => json!({"type": "array", "items": {"type": "string"}}),
        Ty::Obj(ps) => obj_schema(ps),
        Ty::Objs(ps) => json!({"type": "array", "items": obj_schema(ps)}),
    }
}

fn obj_schema(ps: &[P]) -> Value {
    let mut props = Map::new();
    let mut req = vec![];
    for p in ps {
        let mut s = ty_schema(p.ty);
        if !p.desc.is_empty() {
            s["description"] = json!(p.desc);
        }
        props.insert(p.name.into(), s);
        if p.req {
            req.push(p.name);
        }
    }
    let mut v = json!({"type": "object", "properties": props});
    if !req.is_empty() {
        v["required"] = json!(req);
    }
    v["additionalProperties"] = json!(false);
    v
}

pub fn input_schema(t: &Tool) -> Value {
    obj_schema(&all_params(t))
}

pub fn tool_json(t: &Tool) -> Value {
    json!({
        "name": t.name, "description": description(t), "inputSchema": input_schema(t),
        "annotations": {
            "readOnlyHint": t.level == Level::Read, "destructiveHint": t.level == Level::Destructive,
            "idempotentHint": t.idempotent, "openWorldHint": false,
        },
    })
}

// ---- Validation: the schema above is the parser's only source (rule 7.2) ----

fn check(field: &str, ty: Ty, v: &Value) -> Result<(), ToolError> {
    let bad = |what: &str| inv(field, format!("{field} must be {what}"));
    match ty {
        Ty::Str => v.is_string().then_some(()).ok_or_else(|| bad("a string")),
        Ty::Bool => v.is_boolean().then_some(()).ok_or_else(|| bad("a boolean")),
        Ty::Int(min, max) => match v.as_i64() {
            Some(n) if v.is_i64() && n >= min && n <= max => Ok(()),
            _ if max == i64::MAX => Err(bad(&format!("an integer >= {min}"))),
            _ => Err(bad(&format!("an integer from {min} to {max}"))),
        },
        Ty::Enum(e) => match v.as_str() {
            Some(s) if e.contains(&s) => Ok(()),
            _ => Err(bad(&format!("one of: {}", e.join(", ")))),
        },
        Ty::Strs => match v.as_array() {
            Some(a) if a.iter().all(Value::is_string) => Ok(()),
            _ => Err(bad("an array of strings")),
        },
        Ty::Obj(ps) => match v.as_object() {
            Some(o) => check_obj(&format!("{field}."), ps, o),
            None => Err(bad("an object")),
        },
        Ty::Objs(ps) => match v.as_array() {
            Some(a) => {
                for (i, item) in a.iter().enumerate() {
                    let f = format!("{field}[{i}]");
                    match item.as_object() {
                        Some(o) => check_obj(&format!("{f}."), ps, o)?,
                        None => return Err(inv(&f, format!("{f} must be an object"))),
                    }
                }
                Ok(())
            }
            None => Err(bad("an array of objects")),
        },
    }
}

fn check_obj(prefix: &str, ps: &[P], o: &Map<String, Value>) -> Result<(), ToolError> {
    for k in o.keys() {
        if !ps.iter().any(|p| p.name == k) {
            let f = format!("{prefix}{k}");
            return Err(inv(&f, format!("Unknown argument {f}")));
        }
    }
    for p in ps {
        let f = format!("{prefix}{}", p.name);
        match o.get(p.name) {
            None if p.req => return Err(inv(&f, format!("Missing required argument {f}"))),
            None => {}
            // The v4 API reads a blank string as "not given": it must not stand for a user, a branch
            // or the commit to compare with. The value of a variable may be empty.
            Some(Value::String(s))
                if s.trim().is_empty()
                    && matches!(p.ty, Ty::Str)
                    && (p.req || p.name == "last_commit_id")
                    && p.name != "value" =>
            {
                return Err(inv(&f, format!("{f} must not be blank")));
            }
            Some(v) => check(&f, p.ty, v)?,
        }
    }
    Ok(())
}

pub fn validate(t: &Tool, args: &Value) -> Result<Map<String, Value>, ToolError> {
    let o = match args {
        Value::Null => Map::new(),
        Value::Object(o) => o.clone(),
        _ => {
            return Err(ToolError::new(
                "invalid_arguments",
                "arguments must be an object",
            ));
        }
    };
    check_obj("", &all_params(t), &o)?;
    Ok(o)
}

// ---- Results ----

#[derive(Debug)]
pub struct ToolError {
    pub code: &'static str,
    pub message: String,
    pub field: Option<String>,
    /// Refused by the token's own limits (log outcome `denied`).
    pub denied: bool,
}

impl ToolError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        ToolError {
            code,
            message: message.into(),
            field: None,
            denied: false,
        }
    }
    fn denied(mut self) -> Self {
        self.denied = true;
        self
    }
    pub fn block(&self) -> Value {
        let mut e = json!({"code": self.code, "message": self.message});
        if let Some(f) = &self.field {
            e["field"] = json!(f);
        }
        json!({ "error": e })
    }
    pub fn result(&self) -> Value {
        json!({"content": [{"type": "text", "text": self.block().to_string()}], "isError": true})
    }
}

fn inv(field: &str, msg: impl Into<String>) -> ToolError {
    ToolError {
        field: Some(field.to_string()),
        ..ToolError::new("invalid_arguments", msg)
    }
}

fn internal(e: impl std::fmt::Display) -> ToolError {
    tracing::error!(error = %e, "mcp tool failed");
    ToolError::new("internal", "Internal server error")
}

fn project_not_found() -> ToolError {
    // Same body as a project that does not exist (§6.3).
    ToolError::new("not_found", "404 Project Not Found")
}

pub struct Out {
    pub json: Value,
    pub raw: Option<String>,
}

impl Out {
    pub fn result(&self) -> Value {
        let mut content = vec![json!({"type": "text", "text": self.json.to_string()})];
        if let Some(r) = &self.raw {
            content.push(json!({"type": "text", "text": r}));
        }
        json!({ "content": content })
    }
}

fn ok(v: Value) -> R {
    Ok(Out { json: v, raw: None })
}

/// Maps a v4 status and body to the closed error list of §8.4 (message unchanged).
fn status_err(status: StatusCode, body: &Value) -> ToolError {
    let msg = match (&body["message"], &body["error"]) {
        (Value::String(s), _) => s.clone(),
        (Value::Object(o), _) => o
            .iter()
            .map(|(k, v)| match v {
                Value::Array(a) => format!(
                    "{k} {}",
                    a.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                other => format!("{k} {other}"),
            })
            .collect::<Vec<_>>()
            .join("; "),
        (_, Value::String(s)) => s.clone(),
        _ => status.to_string(),
    };
    let code = match status.as_u16() {
        400 | 422 => {
            let m = msg.to_lowercase();
            if m.contains("already exists")
                || m.contains("has changed since")
                || m.contains("changed by someone else")
            {
                "conflict"
            } else if m.contains("too large") {
                "too_large"
            } else {
                "invalid_arguments"
            }
        }
        401 | 403 => "forbidden",
        404 => "not_found",
        405 | 406 | 409 => "conflict",
        413 => "too_large",
        429 => "rate_limited",
        _ => return internal(format!("v4 returned {status}: {msg}")),
    };
    ToolError::new(code, msg)
}

fn api_err(e: ApiError) -> ToolError {
    status_err(e.status, &e.body)
}

// ---- Execution ----

pub struct Call {
    pub app: AppState,
    pub user: User,
    pub auth: Auth,
    pub token: TokenInfo,
    pub args: Map<String, Value>,
    pub project: Option<Project>,
}

/// What adapters need of the token.
pub struct TokenInfo {
    pub name: String,
    pub level: Level,
    pub toolsets: Vec<String>,
    pub patterns: Vec<String>,
    pub projects: Option<Arc<[i64]>>,
    pub expires_at: String,
}

/// §6: level and toolset, arguments, project perimeter; then the adapter (which checks branch
/// patterns before writing) runs with the user's identity.
pub async fn run(
    app: &AppState,
    token: &Token,
    user: &User,
    auth: &Auth,
    tool: &'static Tool,
    args: &Value,
    project_id: &mut Option<i64>,
) -> R {
    if !allowed(tool, token.level, &token.toolsets) {
        let set = if tool.toolset == "base" {
            String::new()
        } else {
            format!(" and the `{}` toolset", tool.toolset)
        };
        return Err(ToolError::new(
            "forbidden_tool",
            format!(
                "{} needs level `{}`{set}; this token has level `{}` and toolsets [{}]",
                tool.name,
                tool.level.name(),
                token.level.name(),
                token.toolsets.join(", ")
            ),
        )
        .denied());
    }
    let args = validate(tool, args)?;
    let project = if tool.project {
        let key = match &args["project"] {
            Value::String(s) => s.clone(),
            _ => String::new(),
        };
        let pr = crate::perm::find_project(app, &key)
            .await
            .map_err(api_err)?
            .ok_or_else(project_not_found)?;
        // A project the user cannot see is a project that does not exist, in the log too.
        let as_user = Auth {
            user: Some(user.clone()),
            via: crate::auth::Via::Session,
        };
        crate::perm::ctx_for(app, &as_user, pr.clone())
            .await
            .map_err(|_| project_not_found())?;
        *project_id = Some(pr.id);
        if token
            .projects
            .as_ref()
            .is_some_and(|ids| !ids.contains(&pr.id))
        {
            return Err(project_not_found().denied());
        }
        Some(pr)
    } else {
        None
    };
    let call = Arc::new(Call {
        app: app.clone(),
        user: user.clone(),
        auth: auth.clone(),
        token: TokenInfo {
            name: token.row.name.clone(),
            level: token.level,
            toolsets: token.toolsets.clone(),
            patterns: token.patterns.clone(),
            projects: token.projects.clone(),
            expires_at: token.row.expires_at.clone(),
        },
        args,
        project,
    });
    let fut = (tool.run)(call);
    super::scoped_read_only(tool.level == Level::Read, fut).await
}

fn enc(s: &str) -> String {
    percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string()
}

type Query<'a> = Vec<(&'a str, String)>;

impl Call {
    fn s(&self, k: &str) -> Option<&str> {
        self.args.get(k).and_then(Value::as_str)
    }
    /// A required string (presence checked by `validate`).
    fn rs(&self, k: &str) -> &str {
        self.s(k).unwrap_or_default()
    }
    fn i(&self, k: &str) -> Option<i64> {
        self.args.get(k).and_then(Value::as_i64)
    }
    fn b(&self, k: &str) -> Option<bool> {
        self.args.get(k).and_then(Value::as_bool)
    }
    fn strs(&self, k: &str) -> Option<Vec<String>> {
        self.args.get(k).and_then(Value::as_array).map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
    }
    fn pid(&self) -> i64 {
        self.project.as_ref().map_or(0, |p| p.id)
    }
    fn pp(&self, rest: &str) -> String {
        format!("/api/v4/projects/{}{rest}", self.pid())
    }
    fn web(&self) -> String {
        self.project
            .as_ref()
            .map(|p| crate::entities::project_url(&self.app, p))
            .unwrap_or_default()
    }
    fn paging(&self) -> (i64, i64) {
        (
            self.i("page").unwrap_or(1),
            self.i("per_page").unwrap_or(20),
        )
    }

    /// `branch_not_allowed` unless the branch matches one of the token's patterns (§6.4).
    fn check_branch(&self, branch: &str) -> Result<(), ToolError> {
        if super::branch_allowed(&self.token.patterns, branch) {
            return Ok(());
        }
        Err(ToolError::new(
            "branch_not_allowed",
            format!(
                "Branch `{branch}` is outside this token's branch patterns [{}]",
                self.token.patterns.join(", ")
            ),
        )
        .denied())
    }

    /// Runs one API v4 request in-process with the already resolved identity (§15.3).
    async fn send(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<Value>,
    ) -> Result<axum::response::Response, ToolError> {
        let mut uri = path.to_string();
        if !query.is_empty() {
            uri.push('?');
            uri.push_str(&serde_urlencoded::to_string(query).map_err(internal)?);
        }
        let mut b = Request::builder().method(method).uri(uri);
        let body = match body {
            Some(v) => {
                b = b.header("content-type", "application/json");
                Body::from(v.to_string())
            }
            None => Body::empty(),
        };
        let mut req = b.body(body).map_err(internal)?;
        req.extensions_mut().insert(self.auth.clone());
        super::within(
            self.token.projects.clone(),
            crate::api::router()
                .with_state(self.app.clone())
                .oneshot(req),
        )
        .await
        .map_err(internal)
    }

    async fn v4(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<Value>,
    ) -> Result<(HeaderMap, Value), ToolError> {
        let r = self.send(method, path, query, body).await?;
        let status = r.status();
        let headers = r.headers().clone();
        let bytes = axum::body::to_bytes(r.into_body(), 64 << 20)
            .await
            .map_err(internal)?;
        let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        if !status.is_success() {
            return Err(status_err(status, &v));
        }
        Ok((headers, v))
    }

    async fn get(&self, path: &str, query: &[(&str, String)]) -> Result<Value, ToolError> {
        Ok(self.v4(Method::GET, path, query, None).await?.1)
    }

    async fn post(&self, path: &str, body: Value) -> Result<Value, ToolError> {
        Ok(self.v4(Method::POST, path, &[], Some(body)).await?.1)
    }

    async fn put(&self, path: &str, body: Value) -> Result<Value, ToolError> {
        Ok(self.v4(Method::PUT, path, &[], Some(body)).await?.1)
    }

    async fn delete(&self, path: &str, query: &[(&str, String)]) -> Result<(), ToolError> {
        self.v4(Method::DELETE, path, query, None).await.map(|_| ())
    }

    /// Whether a GET succeeds (`not_found` = false, other errors propagate).
    async fn exists(&self, path: &str) -> Result<bool, ToolError> {
        match self.get(path, &[]).await {
            Ok(_) => Ok(true),
            Err(e) if e.code == "not_found" => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// One page of a v4 list, as `{items, page, per_page, next_page, total}`.
    async fn list(
        &self,
        path: &str,
        mut query: Query<'_>,
        row: impl Fn(&Value) -> Value,
    ) -> Result<Value, ToolError> {
        let (page, per_page) = self.paging();
        query.push(("page", page.to_string()));
        query.push(("per_page", per_page.to_string()));
        let (h, v) = self.v4(Method::GET, path, &query, None).await?;
        let items: Vec<Value> = v
            .as_array()
            .map(|a| a.iter().map(&row).collect())
            .unwrap_or_default();
        let mut m = Map::new();
        m.insert("items".into(), json!(items));
        m.insert("page".into(), json!(page));
        m.insert("per_page".into(), json!(per_page));
        if let Some(n) = header_num(&h, "x-next-page") {
            m.insert("next_page".into(), json!(n));
        }
        if let Some(t) = header_num(&h, "x-total") {
            m.insert("total".into(), json!(t));
        }
        Ok(Value::Object(m))
    }

    /// Every page of a v4 list (bounded lists only: diffs, jobs, labels).
    async fn all(
        &self,
        path: &str,
        query: Query<'_>,
    ) -> Result<(Vec<Value>, HeaderMap), ToolError> {
        let mut out = vec![];
        let mut page = 1;
        loop {
            let mut q = query.clone();
            q.push(("page", page.to_string()));
            q.push(("per_page", "100".into()));
            let (h, v) = self.v4(Method::GET, path, &q, None).await?;
            out.extend(v.as_array().cloned().unwrap_or_default());
            if header_num(&h, "x-next-page").is_none() || page >= 1000 {
                return Ok((out, h));
            }
            page += 1;
        }
    }

    /// Resolves `rev` (default: the default branch) to a commit; returns (ref used, sha).
    async fn resolve_ref(&self, rev: Option<&str>) -> Result<(String, String), ToolError> {
        let ctx = crate::api::repository::code_ctx(&self.app, &self.auth, &self.pid().to_string())
            .await
            .map_err(api_err)?;
        let rev = match rev {
            Some(r) => r.to_string(),
            None => ctx
                .project
                .default_branch
                .clone()
                .ok_or_else(|| ToolError::new("not_found", "The repository is empty"))?,
        };
        let sha = crate::api::repository::resolve(&self.app, &ctx, Some(rev.clone()))
            .await
            .map_err(|_| ToolError::new("not_found", format!("Ref `{rev}` not found")))?;
        Ok((rev, sha.to_string()))
    }

    async fn user_id(&self, field: &str, username: &str) -> Result<i64, ToolError> {
        let v = self
            .get("/api/v4/users", &[("username", username.to_string())])
            .await?;
        v.as_array()
            .and_then(|a| {
                a.iter().find(|u| {
                    u["username"]
                        .as_str()
                        .is_some_and(|n| n.eq_ignore_ascii_case(username))
                })
            })
            .and_then(|u| u["id"].as_i64())
            .ok_or_else(|| inv(field, format!("No user named `{username}`")))
    }

    async fn user_ids(&self, field: &str) -> Result<Option<Vec<i64>>, ToolError> {
        let Some(names) = self.strs(field) else {
            return Ok(None);
        };
        let mut ids = vec![];
        for n in &names {
            ids.push(self.user_id(field, n).await?);
        }
        Ok(Some(ids))
    }

    /// Labels by name must exist (v4 would create them).
    async fn check_labels(&self, field: &str) -> Result<Option<String>, ToolError> {
        let Some(names) = self.strs(field) else {
            return Ok(None);
        };
        if !names.is_empty() {
            let (all, _) = self.all(&self.pp("/labels"), vec![]).await?;
            let known: HashSet<&str> = all.iter().filter_map(|l| l["name"].as_str()).collect();
            let missing: Vec<&str> = names
                .iter()
                .map(String::as_str)
                .filter(|n| !known.contains(n))
                .collect();
            if !missing.is_empty() {
                return Err(inv(
                    field,
                    format!("Unknown labels: {}", missing.join(", ")),
                ));
            }
        }
        Ok(Some(names.join(",")))
    }

    async fn milestone_id(&self, field: &str, title: &str) -> Result<i64, ToolError> {
        let v = self
            .get(&self.pp("/milestones"), &[("title", title.to_string())])
            .await?;
        v.as_array()
            .and_then(|a| a.iter().find(|m| m["title"] == title))
            .and_then(|m| m["id"].as_i64())
            .ok_or_else(|| inv(field, format!("No milestone titled `{title}`")))
    }
}

fn header_num(h: &HeaderMap, k: &str) -> Option<i64> {
    h.get(k)?.to_str().ok()?.trim().parse().ok()
}

// ---- Output helpers (§8.2) ----

fn is_empty(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::String(s) => s.is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
        _ => false,
    }
}

/// ISO 8601 UTC to the second.
fn utc(v: Value) -> Value {
    match v
        .as_str()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
    {
        Some(d) => json!(
            d.with_timezone(&chrono::Utc)
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
        ),
        None => v,
    }
}

/// An object with fixed fields; null and empty values are left out, dates normalized.
fn o<const N: usize>(pairs: [(&str, Value); N]) -> Value {
    let mut m = Map::new();
    for (k, v) in pairs {
        if is_empty(&v) {
            continue;
        }
        let v = if k.ends_with("_at") || k.ends_with("_date") || k == "date" {
            utc(v)
        } else {
            v
        };
        m.insert(k.to_string(), v);
    }
    Value::Object(m)
}

/// Appends the fields of `tail` to `head`.
fn with(mut head: Value, tail: Value) -> Value {
    if let (Some(h), Value::Object(t)) = (head.as_object_mut(), tail) {
        h.extend(t);
    }
    head
}

fn set(v: &mut Value, k: &str, x: Value) {
    if let Some(o) = v.as_object_mut() {
        o.insert(k.to_string(), x);
    }
}

/// Cuts `s` to at most `max` bytes on a char boundary.
fn cut(s: &str, max: usize) -> (&str, bool) {
    if s.len() <= max {
        return (s, false);
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    (&s[..end], true)
}

const DESC_MAX: usize = 32 << 10;
const BODY_MAX: usize = 8 << 10;
const RAW_MAX: usize = 256 << 10;

/// Adds `description` capped at 32 KiB, flagging the cut (§8.3).
fn add_description(v: &mut Value, d: &Value) {
    let (text, cutoff) = cut(d.as_str().unwrap_or(""), DESC_MAX);
    if !text.is_empty() {
        set(v, "description", json!(text));
    }
    if cutoff {
        set(v, "truncated", json!(true));
        set(
            v,
            "note",
            json!("description cut at 32 KiB; the full text is at web_url"),
        );
    }
}

fn user(v: &Value) -> Value {
    v["username"].clone()
}

fn users(v: &Value) -> Value {
    json!(
        v.as_array()
            .map(|a| a.iter().map(user).collect::<Vec<_>>())
            .unwrap_or_default()
    )
}

fn access_name(n: i64) -> &'static str {
    match n {
        0 => "no_access",
        10 => "guest",
        20 => "reporter",
        30 => "developer",
        40 => "maintainer",
        50 => "owner",
        60 => "admin",
        _ => "unknown",
    }
}

fn access_level(name: &str) -> i64 {
    match name {
        "no_access" => 0,
        "guest" => 10,
        "reporter" => 20,
        "developer" => 30,
        "maintainer" => 40,
        "admin" => 60,
        _ => -1,
    }
}

fn project_row(v: &Value) -> Value {
    o([
        ("id", v["id"].clone()),
        ("path", v["path_with_namespace"].clone()),
        ("name", v["name"].clone()),
        ("visibility", v["visibility"].clone()),
        ("default_branch", v["default_branch"].clone()),
        ("last_activity_at", v["last_activity_at"].clone()),
    ])
}

fn commit_row(v: &Value) -> Value {
    o([
        ("sha", v["id"].clone()),
        ("title", v["title"].clone()),
        ("author", v["author_name"].clone()),
        ("date", v["authored_date"].clone()),
    ])
}

fn issue_row(v: &Value) -> Value {
    o([
        ("iid", v["iid"].clone()),
        ("title", v["title"].clone()),
        ("state", v["state"].clone()),
        ("labels", v["labels"].clone()),
        ("assignees", users(&v["assignees"])),
        ("author", user(&v["author"])),
        ("milestone", v["milestone"]["title"].clone()),
        ("comments", v["user_notes_count"].clone()),
        ("created_at", v["created_at"].clone()),
        ("updated_at", v["updated_at"].clone()),
    ])
}

fn mr_row(v: &Value) -> Value {
    o([
        ("iid", v["iid"].clone()),
        ("title", v["title"].clone()),
        ("state", v["state"].clone()),
        ("draft", v["draft"].clone()),
        ("source_branch", v["source_branch"].clone()),
        ("target_branch", v["target_branch"].clone()),
        ("author", user(&v["author"])),
        ("labels", v["labels"].clone()),
        ("updated_at", v["updated_at"].clone()),
    ])
}

fn note_row(v: &Value) -> Value {
    let (body, cutoff) = cut(v["body"].as_str().unwrap_or(""), BODY_MAX);
    let pos = &v["position"];
    let position = if pos.is_object() {
        let (line, side) = match pos["new_line"].as_i64() {
            Some(n) => (json!(n), "new"),
            None => (pos["old_line"].clone(), "old"),
        };
        o([
            ("path", pos["new_path"].clone()),
            ("line", line),
            ("side", json!(side)),
        ])
    } else {
        Value::Null
    };
    o([
        ("id", v["id"].clone()),
        ("author", user(&v["author"])),
        ("body", json!(body)),
        ("truncated", if cutoff { json!(true) } else { Value::Null }),
        (
            "system",
            if v["system"] == true {
                json!(true)
            } else {
                Value::Null
            },
        ),
        ("position", position),
        ("created_at", v["created_at"].clone()),
    ])
}

fn pipeline_row(v: &Value) -> Value {
    o([
        ("id", v["id"].clone()),
        ("status", v["status"].clone()),
        ("ref", v["ref"].clone()),
        ("sha", v["sha"].clone()),
        ("source", v["source"].clone()),
        ("created_at", v["created_at"].clone()),
        ("updated_at", v["updated_at"].clone()),
    ])
}

fn job_row(v: &Value) -> Value {
    o([
        ("id", v["id"].clone()),
        ("name", v["name"].clone()),
        ("stage", v["stage"].clone()),
        ("status", v["status"].clone()),
        ("duration", v["duration"].clone()),
        (
            "allow_failure",
            if v["allow_failure"] == true {
                json!(true)
            } else {
                Value::Null
            },
        ),
    ])
}

fn tag_row(v: &Value) -> Value {
    o([
        ("name", v["name"].clone()),
        ("target", v["target"].clone()),
        ("sha", v["commit"]["id"].clone()),
        ("message", v["message"].clone()),
        ("created_at", v["created_at"].clone()),
    ])
}

fn written(c: &Call, id_field: &str, id: Value, rest: &str) -> Value {
    o([
        (id_field, id),
        ("web_url", json!(format!("{}{rest}", c.web()))),
    ])
}

// ---- Diffs ----

/// Lines added and removed in a unified diff body.
fn counts(diff: &str) -> (usize, usize) {
    diff.lines().fold((0, 0), |(a, d), l| {
        if l.starts_with('+') && !l.starts_with("+++") {
            (a + 1, d)
        } else if l.starts_with('-') && !l.starts_with("---") {
            (a, d + 1)
        } else {
            (a, d)
        }
    })
}

/// File list (block 1) and raw unified diff (block 2) within 256 KiB: whatever does not fit is
/// listed with `included: false` and read with `path`.
fn diff_out(
    files: &[Value],
    path: Option<&str>,
    overflow: bool,
    max_files: usize,
) -> Result<(Vec<Value>, String, bool, Option<String>), ToolError> {
    let selected: Vec<&Value> = files
        .iter()
        .filter(|f| path.is_none_or(|p| f["new_path"] == p || f["old_path"] == p))
        .collect();
    if let Some(p) = path
        && selected.is_empty()
    {
        return Err(ToolError::new(
            "not_found",
            format!("`{p}` is not in this diff"),
        ));
    }
    let mut raw = String::new();
    let mut meta = vec![];
    let mut truncated = false;
    let mut notes = vec![];
    let mut big = false;
    for f in selected {
        let new = f["new_path"].as_str().unwrap_or("");
        let old = f["old_path"].as_str().unwrap_or(new);
        let status = if f["new_file"] == true {
            "added"
        } else if f["deleted_file"] == true {
            "deleted"
        } else if f["renamed_file"] == true {
            "renamed"
        } else {
            "modified"
        };
        let body = f["diff"].as_str().unwrap_or("");
        let too_large = (f["too_large"] == true || f["collapsed"] == true) && body.is_empty();
        let (a, d) = counts(body);
        let mut chunk = format!(
            "diff --git a/{old} b/{new}\n--- {}\n+++ {}\n{body}",
            if status == "added" {
                "/dev/null".to_string()
            } else {
                format!("a/{old}")
            },
            if status == "deleted" {
                "/dev/null".to_string()
            } else {
                format!("b/{new}")
            },
        );
        if !chunk.ends_with('\n') {
            chunk.push('\n');
        }
        let included = !too_large && raw.len() + chunk.len() <= RAW_MAX;
        if included {
            raw.push_str(&chunk);
        } else if !too_large {
            truncated = true;
        } else {
            big = true;
        }
        meta.push(o([
            ("path", json!(new)),
            (
                "old_path",
                if old != new { json!(old) } else { Value::Null },
            ),
            ("status", json!(status)),
            ("additions", if too_large { Value::Null } else { json!(a) }),
            ("deletions", if too_large { Value::Null } else { json!(d) }),
            ("included", json!(included)),
            (
                "too_large",
                if too_large { json!(true) } else { Value::Null },
            ),
        ]));
    }
    if truncated {
        notes.push(
            "files with included:false did not fit in 256 KiB; read each one with `path`"
                .to_string(),
        );
    }
    if big {
        truncated = true;
        notes.push("files with too_large:true exceed the instance diff limits; compare them with get_file at both commits".into());
    }
    if overflow {
        truncated = true;
        notes.push(format!(
            "more than {max_files} files changed; files beyond the instance limit are not listed"
        ));
    }
    let note = (!notes.is_empty()).then(|| notes.join("; "));
    Ok((meta, raw, truncated, note))
}

fn diff_overflow(h: &HeaderMap) -> bool {
    h.contains_key("x-gitrs-diff-overflow")
}

fn file_lines(data: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(data)
        .split_inclusive('\n')
        .map(str::to_string)
        .collect()
}

/// `start_line` (default 1) and `end_line` checked against a file of `total` lines.
fn line_range(
    total: i64,
    start: Option<i64>,
    end: Option<i64>,
) -> Result<(i64, Option<i64>), ToolError> {
    let s = start.unwrap_or(1);
    if let Some(e) = end
        && e < s
    {
        return Err(inv("end_line", "end_line must be >= start_line"));
    }
    if s > total.max(1) {
        return Err(inv(
            "start_line",
            format!("start_line is past the end ({total} lines)"),
        ));
    }
    Ok((s, end))
}

// ---- Base ----

async fn whoami(c: Arc<Call>) -> R {
    let projects = match &c.token.projects {
        None => json!("all"),
        Some(ids) => {
            let mut out = vec![];
            for id in ids.iter() {
                // Not those the user no longer sees.
                if let Ok(x) = crate::perm::project_ctx(&c.app, &c.auth, &id.to_string()).await {
                    out.push(json!(x.project.full_path()));
                }
            }
            json!(out)
        }
    };
    let cfg = &c.app.cfg;
    ok(json!({
        "user": c.user.username, "token": c.token.name, "level": c.token.level.name(),
        "toolsets": c.token.toolsets, "projects": projects, "branch_patterns": c.token.patterns,
        "expires_at": c.token.expires_at,
        "limits": {
            "calls_per_minute": cfg.mcp_max_calls_per_minute, "per_page_max": 100, "raw_block_bytes": RAW_MAX,
            "get_file_lines": 2000, "blame_lines": 500, "job_log_lines": 2000, "search_results_max": 200,
            "commit_actions": 100, "description_bytes": DESC_MAX, "comment_bytes": BODY_MAX,
        },
        "server": {"name": "gitrs", "version": crate::REVISION},
    }))
}

async fn list_projects(c: Arc<Call>) -> R {
    let mut q = vec![];
    if let Some(s) = c.s("search") {
        q.push(("search", s.to_string()));
    }
    ok(c.list("/api/v4/projects", q, project_row).await?)
}

async fn get_project(c: Arc<Call>) -> R {
    let v = c.get(&c.pp(""), &[]).await?;
    let role = match v["permissions"]["project_access"]["access_level"].as_i64() {
        Some(n) => access_name(n),
        None if c.user.is_admin => "admin",
        None => "none",
    };
    let mut out = o([
        ("id", v["id"].clone()),
        ("path", v["path_with_namespace"].clone()),
        ("name", v["name"].clone()),
        ("visibility", v["visibility"].clone()),
        ("default_branch", v["default_branch"].clone()),
        ("role", json!(role)),
        ("created_at", v["created_at"].clone()),
        ("last_activity_at", v["last_activity_at"].clone()),
        ("web_url", v["web_url"].clone()),
    ]);
    add_description(&mut out, &v["description"]);
    ok(out)
}

// ---- repo ----

async fn list_tree(c: Arc<Call>) -> R {
    let (r, sha) = c.resolve_ref(c.s("ref")).await?;
    let mut q = vec![("ref", sha.clone())];
    if let Some(p) = c.s("path") {
        q.push(("path", p.to_string()));
    }
    let recursive = c.b("recursive").unwrap_or(false);
    if recursive {
        q.push(("recursive", "true".into()));
    }
    let list = c
        .list(&c.pp("/repository/tree"), q, |e| {
            o([
                ("name", e["name"].clone()),
                ("type", e["type"].clone()),
                ("path", e["path"].clone()),
            ])
        })
        .await?;
    let head = o([
        ("ref", json!(r)),
        ("commit", json!(sha)),
        ("path", json!(c.s("path").unwrap_or(""))),
        ("recursive", json!(recursive)),
    ]);
    ok(with(head, list))
}

async fn get_file(c: Arc<Call>) -> R {
    let path = c.rs("path");
    let (r, sha) = c.resolve_ref(c.s("ref")).await?;
    let v = c
        .get(
            &c.pp(&format!("/repository/files/{}", enc(path))),
            &[("ref", sha.clone())],
        )
        .await?;
    let data = base64::engine::general_purpose::STANDARD
        .decode(v["content"].as_str().unwrap_or(""))
        .map_err(internal)?;
    let mut out = o([
        ("path", json!(path)),
        ("ref", json!(r)),
        ("commit", json!(sha)),
        ("blob_sha", v["blob_id"].clone()),
        ("last_commit_id", v["last_commit_id"].clone()),
        ("size", v["size"].clone()),
    ]);
    if crate::git::repo::is_binary(&data) {
        set(&mut out, "binary", json!(true));
        return ok(out);
    }
    let lines = file_lines(&data);
    let total = lines.len() as i64;
    let (start, end) = line_range(total, c.i("start_line"), c.i("end_line"))?;
    set(&mut out, "total_lines", json!(total));
    set(&mut out, "binary", json!(false));
    let want = end.unwrap_or(total).min(total);
    let mut raw = String::new();
    let mut last = start - 1;
    for n in start..=want {
        let l = &lines[(n - 1) as usize];
        if (end.is_none() && n - start >= 2000) || raw.len() + l.len() > RAW_MAX {
            break;
        }
        raw.push_str(l);
        last = n;
    }
    if total > 0 && last < start {
        return Err(ToolError::new(
            "too_large",
            format!("Line {start} alone is larger than 256 KiB"),
        ));
    }
    if total > 0 {
        set(&mut out, "start_line", json!(start));
        set(&mut out, "end_line", json!(last));
    }
    if last < want {
        set(&mut out, "truncated", json!(true));
        set(&mut out, "next_start_line", json!(last + 1));
    }
    Ok(Out {
        json: out,
        raw: Some(raw),
    })
}

const GREP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

async fn search_code(c: Arc<Call>) -> R {
    let query = c.rs("query").to_string();
    let (r, sha) = c.resolve_ref(c.s("ref")).await?;
    let max = c.i("max_results").unwrap_or(50) as usize;
    let regex = c.b("regex").unwrap_or(false);
    let case = c.b("case_sensitive").unwrap_or(false);
    let app = &c.app;
    let _permits = crate::git::cmd::scan_permit(app).await.map_err(api_err)?;
    let mut cmd = crate::git::cmd::command(app, Some(&app.cfg.repo_path(c.pid())));
    cmd.args([
        "grep",
        "-n",
        "-I",
        "-z",
        "--no-color",
        if regex { "-E" } else { "-F" },
    ]);
    if !case {
        cmd.arg("-i");
    }
    cmd.arg("-e").arg(&query).arg(&sha);
    if let Some(p) = c.s("path") {
        cmd.arg("--").arg(p);
    }
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(internal)?;
    let mut out = tokio::io::BufReader::new(child.stdout.take().expect("piped"));
    let deadline = tokio::time::Instant::now() + GREP_TIMEOUT;
    let prefix = format!("{sha}:");
    let mut items = vec![];
    let mut more = false;
    let mut timed_out = false;
    let mut buf = vec![];
    loop {
        buf.clear();
        match tokio::time::timeout_at(deadline, out.read_until(b'\n', &mut buf)).await {
            Err(_) => {
                timed_out = true;
                break;
            }
            Ok(Err(e)) => return Err(internal(e)),
            Ok(Ok(0)) => break,
            Ok(Ok(_)) => {}
        }
        if items.len() == max {
            more = true;
            break;
        }
        let rec = String::from_utf8_lossy(&buf);
        let mut parts = rec.trim_end_matches('\n').splitn(3, '\0');
        let (Some(file), Some(line), Some(text)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let (text, cutoff) = cut(text, 300);
        items.push(o([
            ("path", json!(file.strip_prefix(&prefix).unwrap_or(file))),
            ("line", json!(line.parse::<i64>().unwrap_or(0))),
            ("text", json!(text)),
            ("truncated", if cutoff { json!(true) } else { Value::Null }),
        ]));
    }
    let finished = !more && !timed_out;
    let _ = child.start_kill();
    let status = child.wait().await.map_err(internal)?;
    if finished && !matches!(status.code(), Some(0 | 1)) {
        let mut err = String::new();
        if let Some(mut e) = child.stderr.take() {
            use tokio::io::AsyncReadExt;
            let _ = e.read_to_string(&mut err).await;
        }
        return Err(inv("query", format!("git grep failed: {}", err.trim())));
    }
    let mut head = o([
        ("ref", json!(r)),
        ("commit", json!(sha)),
        ("query", json!(query)),
        ("regex", json!(regex)),
        ("case_sensitive", json!(case)),
        ("max_results", json!(max)),
    ]);
    set(&mut head, "items", json!(items));
    if more {
        set(&mut head, "truncated", json!(true));
        set(
            &mut head,
            "note",
            json!(
                "more matches exist: narrow `query` or `path`, or raise `max_results` (up to 200)"
            ),
        );
    } else if timed_out {
        set(&mut head, "truncated", json!(true));
        set(
            &mut head,
            "note",
            json!("search stopped after 10 s: narrow `path` or `query`"),
        );
    }
    ok(head)
}

async fn list_commits(c: Arc<Call>) -> R {
    let (r, sha) = c.resolve_ref(c.s("ref")).await?;
    let mut q = vec![("ref_name", sha.clone())];
    for k in ["path", "author", "since", "until"] {
        if let Some(v) = c.s(k) {
            q.push((k, v.to_string()));
        }
    }
    let list = c.list(&c.pp("/repository/commits"), q, commit_row).await?;
    ok(with(o([("ref", json!(r)), ("commit", json!(sha))]), list))
}

async fn get_commit(c: Arc<Call>) -> R {
    let (_, sha) = c.resolve_ref(Some(c.rs("sha"))).await?;
    let v = c
        .get(&c.pp(&format!("/repository/commits/{sha}")), &[])
        .await?;
    let (files, h) = c
        .all(&c.pp(&format!("/repository/commits/{sha}/diff")), vec![])
        .await?;
    let (meta, _, truncated, note) =
        diff_out(&files, None, diff_overflow(&h), c.app.cfg.max_diff_files)?;
    let meta: Vec<Value> = meta
        .into_iter()
        .map(|mut f| {
            if let Some(m) = f.as_object_mut() {
                m.remove("included");
            }
            f
        })
        .collect();
    let (message, cutoff) = cut(v["message"].as_str().unwrap_or(""), DESC_MAX);
    let mut out = o([
        ("sha", v["id"].clone()),
        ("parents", v["parent_ids"].clone()),
        ("title", v["title"].clone()),
        ("message", json!(message)),
        ("author", v["author_name"].clone()),
        ("author_email", v["author_email"].clone()),
        ("authored_date", v["authored_date"].clone()),
        ("committer", v["committer_name"].clone()),
        ("committed_date", v["committed_date"].clone()),
        (
            "stats",
            o([
                ("additions", v["stats"]["additions"].clone()),
                ("deletions", v["stats"]["deletions"].clone()),
            ]),
        ),
        ("files", json!(meta)),
        ("web_url", v["web_url"].clone()),
    ]);
    if truncated || cutoff {
        set(&mut out, "truncated", json!(true));
        let mut n = vec![];
        if cutoff {
            n.push("message cut at 32 KiB".to_string());
        }
        n.extend(note.filter(|_| truncated));
        set(&mut out, "note", json!(n.join("; ")));
    }
    ok(out)
}

async fn get_commit_diff(c: Arc<Call>) -> R {
    let (_, sha) = c.resolve_ref(Some(c.rs("sha"))).await?;
    let (files, h) = c
        .all(&c.pp(&format!("/repository/commits/{sha}/diff")), vec![])
        .await?;
    let (meta, raw, truncated, note) = diff_out(
        &files,
        c.s("path"),
        diff_overflow(&h),
        c.app.cfg.max_diff_files,
    )?;
    let out = o([
        ("sha", json!(sha)),
        ("files", json!(meta)),
        (
            "truncated",
            if truncated { json!(true) } else { Value::Null },
        ),
        ("note", json!(note)),
    ]);
    Ok(Out {
        json: out,
        raw: Some(raw),
    })
}

async fn compare_refs(c: Arc<Call>) -> R {
    let (base, base_sha) = c.resolve_ref(Some(c.rs("base"))).await?;
    let (head, head_sha) = c.resolve_ref(Some(c.rs("head"))).await?;
    let (h, v) = c
        .v4(
            Method::GET,
            &c.pp("/repository/compare"),
            &[("from", base_sha.clone()), ("to", head_sha.clone())],
            None,
        )
        .await?;
    let commits = v["commits"].as_array().cloned().unwrap_or_default();
    let files = v["diffs"].as_array().cloned().unwrap_or_default();
    let (meta, raw, mut truncated, note) = diff_out(
        &files,
        c.s("path"),
        diff_overflow(&h),
        c.app.cfg.max_diff_files,
    )?;
    let mut notes: Vec<String> = note.into_iter().collect();
    if commits.len() > 100 {
        truncated = true;
        notes.push(format!(
            "{} commits, only the newest 100 are listed; use list_commits on `head` for the rest",
            if commits.len() >= 1000 {
                "1000 or more".to_string()
            } else {
                commits.len().to_string()
            }
        ));
    }
    let listed: Vec<Value> = commits.iter().rev().take(100).map(commit_row).collect();
    let out = o([
        ("base", json!(base)),
        ("head", json!(head)),
        ("base_commit", json!(base_sha)),
        ("head_commit", json!(head_sha)),
        ("commits_count", json!(commits.len())),
        ("commits", json!(listed)),
        ("files", json!(meta)),
        (
            "truncated",
            if truncated { json!(true) } else { Value::Null },
        ),
        (
            "note",
            if notes.is_empty() {
                Value::Null
            } else {
                json!(notes.join("; "))
            },
        ),
    ]);
    Ok(Out {
        json: out,
        raw: Some(raw),
    })
}

async fn blame_file(c: Arc<Call>) -> R {
    let path = c.rs("path");
    let (r, sha) = c.resolve_ref(c.s("ref")).await?;
    let fp = c.pp(&format!("/repository/files/{}", enc(path)));
    let f = c.get(&fp, &[("ref", sha.clone())]).await?;
    let data = base64::engine::general_purpose::STANDARD
        .decode(f["content"].as_str().unwrap_or(""))
        .map_err(internal)?;
    if crate::git::repo::is_binary(&data) {
        return Err(inv("path", "Binary files have no line blame"));
    }
    let total = file_lines(&data).len() as i64;
    let (start, end) = line_range(total, c.i("start_line"), c.i("end_line"))?;
    let want = end.unwrap_or(total).min(total);
    let last = want.min(start + 499);
    let mut out = o([
        ("path", json!(path)),
        ("ref", json!(r)),
        ("commit", json!(sha)),
        ("total_lines", json!(total)),
    ]);
    let mut ranges = vec![];
    if total > 0 {
        let v = c
            .get(
                &format!("{fp}/blame"),
                &[
                    ("ref", sha.clone()),
                    ("range[start]", start.to_string()),
                    ("range[end]", last.to_string()),
                ],
            )
            .await?;
        let mut n = start;
        for g in v.as_array().cloned().unwrap_or_default() {
            let len = g["lines"].as_array().map_or(0, Vec::len) as i64;
            let cm = &g["commit"];
            ranges.push(o([
                ("start", json!(n)),
                ("end", json!(n + len - 1)),
                ("sha", cm["id"].clone()),
                ("author", cm["author_name"].clone()),
                ("date", cm["authored_date"].clone()),
                ("title", cm["message"].clone()),
            ]));
            n += len;
        }
        set(&mut out, "start_line", json!(start));
        set(&mut out, "end_line", json!(last));
    }
    set(&mut out, "ranges", json!(ranges));
    if last < want {
        set(&mut out, "truncated", json!(true));
        set(&mut out, "next_start_line", json!(last + 1));
    }
    ok(out)
}

async fn list_branches(c: Arc<Call>) -> R {
    let mut q = vec![];
    if let Some(s) = c.s("search") {
        q.push(("search", s.to_string()));
    }
    let cc = c.clone();
    ok(c.list(&c.pp("/repository/branches"), q, move |b| {
        let name = b["name"].as_str().unwrap_or("");
        json!({
            "name": name, "sha": b["commit"]["id"], "default": b["default"] == true,
            "protected": b["protected"] == true, "writable": cc.check_branch(name).is_ok(),
        })
    })
    .await?)
}

async fn list_tags(c: Arc<Call>) -> R {
    let mut q = vec![];
    if let Some(s) = c.s("search") {
        q.push(("search", s.to_string()));
    }
    ok(c.list(&c.pp("/repository/tags"), q, tag_row).await?)
}

async fn list_releases(c: Arc<Call>) -> R {
    ok(c.list(&c.pp("/releases"), vec![], |r| {
        o([
            ("tag", r["tag_name"].clone()),
            ("name", r["name"].clone()),
            ("created_at", r["created_at"].clone()),
            ("released_at", r["released_at"].clone()),
        ])
    })
    .await?)
}

async fn create_branch(c: Arc<Call>) -> R {
    let name = c.rs("name");
    c.check_branch(name)?;
    let v = c
        .post(
            &c.pp("/repository/branches"),
            json!({"branch": name, "ref": c.rs("from")}),
        )
        .await?;
    ok(o([
        ("branch", json!(name)),
        ("sha", v["commit"]["id"].clone()),
        ("web_url", v["web_url"].clone()),
    ]))
}

async fn commit_files(c: Arc<Call>) -> R {
    let branch = c.rs("branch");
    let list = c.args["actions"].as_array().cloned().unwrap_or_default();
    if list.is_empty() {
        return Err(inv("actions", "actions needs at least one action"));
    }
    if list.len() > 100 {
        return Err(ToolError {
            field: Some("actions".into()),
            ..ToolError::new(
                "too_large",
                format!("{} actions; at most 100 per commit", list.len()),
            )
        });
    }
    let mut actions = vec![];
    for (i, a) in list.iter().enumerate() {
        let f = |k: &str| format!("actions[{i}].{k}");
        let kind = a["action"].as_str().unwrap_or("");
        let has = |k: &str| a.get(k).is_some();
        if matches!(kind, "create" | "update") && !has("content") {
            return Err(inv(
                &f("content"),
                format!("{} is required for {kind}", f("content")),
            ));
        }
        if kind == "delete" && has("content") {
            return Err(inv(
                &f("content"),
                format!("{} is not allowed for delete", f("content")),
            ));
        }
        if has("encoding") && !has("content") {
            return Err(inv(
                &f("encoding"),
                format!("{} needs content", f("encoding")),
            ));
        }
        if (kind == "move") != has("previous_path") {
            return Err(inv(
                &f("previous_path"),
                format!(
                    "{} is required for move and only allowed there",
                    f("previous_path")
                ),
            ));
        }
        if kind == "create" && has("last_commit_id") {
            return Err(inv(
                &f("last_commit_id"),
                format!("{} is not allowed for create", f("last_commit_id")),
            ));
        }
        if kind != "create" && !has("last_commit_id") {
            return Err(inv(
                &f("last_commit_id"),
                format!(
                    "{} is required for {kind}: pass the last_commit_id returned by get_file",
                    f("last_commit_id")
                ),
            ));
        }
        let mut x = json!({"action": kind, "file_path": a["path"]});
        for k in ["content", "encoding", "previous_path", "last_commit_id"] {
            if let Some(v) = a.get(k) {
                x[k] = v.clone();
            }
        }
        actions.push(x);
    }
    c.check_branch(branch)?;
    let exists = c
        .exists(&c.pp(&format!("/repository/branches/{}", enc(branch))))
        .await?;
    let start = c.s("start_branch");
    match (exists, start) {
        (true, Some(_)) => {
            return Err(inv(
                "start_branch",
                format!(
                    "Branch `{branch}` already exists; start_branch is only for creating a branch"
                ),
            ));
        }
        (false, None) => {
            let (any, _) = c
                .v4(
                    Method::GET,
                    &c.pp("/repository/branches"),
                    &[("per_page", "1".into())],
                    None,
                )
                .await?;
            if header_num(&any, "x-total").unwrap_or(0) > 0 {
                return Err(inv(
                    "start_branch",
                    format!("Branch `{branch}` does not exist; pass start_branch to create it"),
                ));
            }
        }
        _ => {}
    }
    let mut body = json!({"branch": branch, "commit_message": c.rs("message"), "actions": actions});
    if let Some(s) = start {
        body["start_branch"] = json!(s);
    }
    let v = c.post(&c.pp("/repository/commits"), body).await?;
    ok(o([
        ("sha", v["id"].clone()),
        ("branch", json!(branch)),
        ("created_branch", json!(!exists)),
        ("web_url", v["web_url"].clone()),
    ]))
}

async fn create_tag(c: Arc<Call>) -> R {
    let name = c.rs("name");
    let mut body = json!({"tag_name": name, "ref": c.rs("ref")});
    if let Some(m) = c.s("message") {
        body["message"] = json!(m);
    }
    let v = c.post(&c.pp("/repository/tags"), body).await?;
    ok(with(
        tag_row(&v),
        o([("web_url", json!(format!("{}/-/tags/{name}", c.web())))]),
    ))
}

async fn create_release(c: Arc<Call>) -> R {
    let tag = c.rs("tag");
    if !c
        .exists(&c.pp(&format!("/repository/tags/{}", enc(tag))))
        .await?
    {
        return Err(inv(
            "tag",
            format!("Tag `{tag}` does not exist; create it with create_tag first"),
        ));
    }
    let mut body = json!({"tag_name": tag});
    for k in ["name", "description"] {
        if let Some(v) = c.s(k) {
            body[k] = json!(v);
        }
    }
    let v = c.post(&c.pp("/releases"), body).await?;
    ok(o([
        ("tag", json!(tag)),
        ("name", v["name"].clone()),
        ("web_url", v["_links"]["self"].clone()),
    ]))
}

async fn delete_branch(c: Arc<Call>) -> R {
    let name = c.rs("name");
    c.check_branch(name)?;
    c.delete(
        &c.pp(&format!("/repository/branches/{}", enc(name))),
        &[("expected_sha", c.rs("expected_sha").to_string())],
    )
    .await?;
    ok(json!({"branch": name, "deleted": true}))
}

async fn delete_tag(c: Arc<Call>) -> R {
    let name = c.rs("name");
    c.delete(
        &c.pp(&format!("/repository/tags/{}", enc(name))),
        &[("expected_sha", c.rs("expected_sha").to_string())],
    )
    .await?;
    ok(json!({"tag": name, "deleted": true}))
}

async fn delete_release(c: Arc<Call>) -> R {
    let tag = c.rs("tag");
    c.delete(&c.pp(&format!("/releases/{}", enc(tag))), &[])
        .await?;
    ok(json!({"tag": tag, "deleted": true}))
}

// ---- issues ----

async fn list_issues(c: Arc<Call>) -> R {
    let mut q = vec![("state", c.s("state").unwrap_or("opened").to_string())];
    if let Some(l) = c.check_labels("labels").await? {
        q.push(("labels", l));
    }
    if let Some(m) = c.s("milestone") {
        c.milestone_id("milestone", m).await?;
        q.push(("milestone", m.to_string()));
    }
    for (k, v4) in [
        ("assignee", "assignee_username"),
        ("author", "author_username"),
    ] {
        if let Some(u) = c.s(k) {
            c.user_id(k, u).await?;
            q.push((v4, u.to_string()));
        }
    }
    if let Some(s) = c.s("search") {
        q.push(("search", s.to_string()));
    }
    let list = c.list(&c.pp("/issues"), q.clone(), issue_row).await?;
    ok(with(o([("state", json!(q[0].1))]), list))
}

async fn get_issue(c: Arc<Call>) -> R {
    let v = c
        .get(&c.pp(&format!("/issues/{}", c.i("iid").unwrap_or(0))), &[])
        .await?;
    let mut out = o([
        ("iid", v["iid"].clone()),
        ("title", v["title"].clone()),
        ("state", v["state"].clone()),
        ("labels", v["labels"].clone()),
        ("assignees", users(&v["assignees"])),
        ("author", user(&v["author"])),
        ("milestone", v["milestone"]["title"].clone()),
        ("due_date", v["due_date"].clone()),
        ("comments", v["user_notes_count"].clone()),
        ("created_at", v["created_at"].clone()),
        ("updated_at", v["updated_at"].clone()),
        ("closed_at", v["closed_at"].clone()),
        ("closed_by", user(&v["closed_by"])),
        ("web_url", v["web_url"].clone()),
    ]);
    add_description(&mut out, &v["description"]);
    ok(out)
}

async fn list_issue_comments(c: Arc<Call>) -> R {
    let iid = c.i("iid").unwrap_or(0);
    let q = vec![("sort", "asc".into()), ("order_by", "created_at".into())];
    let list = c
        .list(&c.pp(&format!("/issues/{iid}/notes")), q, note_row)
        .await?;
    ok(with(json!({"iid": iid}), list))
}

async fn list_labels(c: Arc<Call>) -> R {
    ok(c.list(&c.pp("/labels"), vec![], |l| {
        o([("name", l["name"].clone()), ("color", l["color"].clone())])
    })
    .await?)
}

async fn list_milestones(c: Arc<Call>) -> R {
    let mut q = vec![];
    if let Some(s) = c.s("state") {
        q.push(("state", s.to_string()));
    }
    ok(c.list(&c.pp("/milestones"), q, |m| {
        o([
            ("title", m["title"].clone()),
            ("state", m["state"].clone()),
            ("start_date", m["start_date"].clone()),
            ("due_date", m["due_date"].clone()),
        ])
    })
    .await?)
}

/// Common body of issue and MR create/update: names resolved to ids, unknown names refused.
async fn issuable_body(c: &Call, update: bool) -> Result<Value, ToolError> {
    if c.args.contains_key("labels")
        && (c.args.contains_key("add_labels") || c.args.contains_key("remove_labels"))
    {
        return Err(inv(
            "labels",
            "labels replaces the set: do not combine it with add_labels or remove_labels",
        ));
    }
    let mut b = json!({});
    for k in ["title", "description", "source_branch", "target_branch"] {
        if let Some(v) = c.s(k) {
            b[k] = json!(v);
        }
    }
    if let Some(d) = c.b("draft") {
        b["draft"] = json!(d);
    }
    for k in ["labels", "add_labels", "remove_labels"] {
        if let Some(l) = c.check_labels(k).await? {
            b[k] = json!(l);
        }
    }
    for (k, v4) in [("assignees", "assignee_ids"), ("reviewers", "reviewer_ids")] {
        if let Some(ids) = c.user_ids(k).await? {
            b[v4] = json!(ids);
        }
    }
    if let Some(m) = c.s("milestone") {
        b["milestone_id"] = json!(if m.is_empty() {
            0
        } else {
            c.milestone_id("milestone", m).await?
        });
    }
    if let Some(s) = c.s("state") {
        b["state_event"] = json!(if s == "closed" { "close" } else { "reopen" });
    }
    if update && b.as_object().is_some_and(Map::is_empty) {
        return Err(ToolError::new(
            "invalid_arguments",
            "Nothing to change: pass at least one field",
        ));
    }
    Ok(b)
}

async fn create_issue(c: Arc<Call>) -> R {
    let body = issuable_body(&c, false).await?;
    let v = c.post(&c.pp("/issues"), body).await?;
    ok(o([
        ("iid", v["iid"].clone()),
        ("web_url", v["web_url"].clone()),
    ]))
}

async fn update_issue(c: Arc<Call>) -> R {
    let body = issuable_body(&c, true).await?;
    let iid = c.i("iid").unwrap_or(0);
    let v = c.put(&c.pp(&format!("/issues/{iid}")), body).await?;
    ok(o([
        ("iid", v["iid"].clone()),
        ("state", v["state"].clone()),
        ("web_url", v["web_url"].clone()),
    ]))
}

async fn add_issue_comment(c: Arc<Call>) -> R {
    let iid = c.i("iid").unwrap_or(0);
    let v = c
        .post(
            &c.pp(&format!("/issues/{iid}/notes")),
            json!({"body": c.rs("body")}),
        )
        .await?;
    let id = v["id"].as_i64().unwrap_or(0);
    ok(written(
        &c,
        "id",
        json!(id),
        &format!("/-/issues/{iid}#note_{id}"),
    ))
}

async fn delete_issue(c: Arc<Call>) -> R {
    let iid = c.i("iid").unwrap_or(0);
    c.delete(&c.pp(&format!("/issues/{iid}")), &[]).await?;
    ok(json!({"iid": iid, "deleted": true}))
}

// ---- mrs ----

async fn list_mrs(c: Arc<Call>) -> R {
    let mut q = vec![("state", c.s("state").unwrap_or("opened").to_string())];
    for k in ["source_branch", "target_branch", "search"] {
        if let Some(v) = c.s(k) {
            q.push((k, v.to_string()));
        }
    }
    if let Some(u) = c.s("author") {
        c.user_id("author", u).await?;
        q.push(("author_username", u.to_string()));
    }
    if let Some(l) = c.check_labels("labels").await? {
        q.push(("labels", l));
    }
    let list = c.list(&c.pp("/merge_requests"), q.clone(), mr_row).await?;
    ok(with(o([("state", json!(q[0].1))]), list))
}

async fn get_mr(c: Arc<Call>) -> R {
    let iid = c.i("iid").unwrap_or(0);
    let v = c.get(&c.pp(&format!("/merge_requests/{iid}")), &[]).await?;
    let a = c
        .get(&c.pp(&format!("/merge_requests/{iid}/approvals")), &[])
        .await?;
    let approved_by: Vec<Value> = a["approved_by"]
        .as_array()
        .map(|l| l.iter().map(|x| user(&x["user"])).collect())
        .unwrap_or_default();
    let pl = &v["head_pipeline"];
    let mut out = o([
        ("iid", v["iid"].clone()),
        ("title", v["title"].clone()),
        ("state", v["state"].clone()),
        ("draft", v["draft"].clone()),
        ("source_branch", v["source_branch"].clone()),
        ("target_branch", v["target_branch"].clone()),
        ("sha", v["sha"].clone()),
        ("author", user(&v["author"])),
        ("assignees", users(&v["assignees"])),
        ("reviewers", users(&v["reviewers"])),
        ("labels", v["labels"].clone()),
        ("milestone", v["milestone"]["title"].clone()),
        ("merge_status", v["detailed_merge_status"].clone()),
        ("has_conflicts", v["has_conflicts"].clone()),
        (
            "approvals",
            json!({"count": approved_by.len(), "approved_by": approved_by}),
        ),
        (
            "pipeline",
            if pl.is_object() {
                o([("id", pl["id"].clone()), ("status", pl["status"].clone())])
            } else {
                Value::Null
            },
        ),
        ("diff_refs", v["diff_refs"].clone()),
        ("created_at", v["created_at"].clone()),
        ("updated_at", v["updated_at"].clone()),
        ("merged_at", v["merged_at"].clone()),
        ("merged_by", user(&v["merged_by"])),
        ("merge_commit_sha", v["merge_commit_sha"].clone()),
        ("web_url", v["web_url"].clone()),
    ]);
    add_description(&mut out, &v["description"]);
    ok(out)
}

async fn get_mr_diff(c: Arc<Call>) -> R {
    let iid = c.i("iid").unwrap_or(0);
    let mr = c.get(&c.pp(&format!("/merge_requests/{iid}")), &[]).await?;
    let (files, h) = c
        .all(&c.pp(&format!("/merge_requests/{iid}/diffs")), vec![])
        .await?;
    let (meta, raw, truncated, note) = diff_out(
        &files,
        c.s("path"),
        diff_overflow(&h),
        c.app.cfg.max_diff_files,
    )?;
    let out = o([
        ("iid", json!(iid)),
        ("base_sha", mr["diff_refs"]["base_sha"].clone()),
        ("head_sha", mr["diff_refs"]["head_sha"].clone()),
        ("files", json!(meta)),
        (
            "truncated",
            if truncated { json!(true) } else { Value::Null },
        ),
        ("note", json!(note)),
    ]);
    Ok(Out {
        json: out,
        raw: Some(raw),
    })
}

async fn list_mr_discussions(c: Arc<Call>) -> R {
    let iid = c.i("iid").unwrap_or(0);
    let unresolved = c.b("unresolved_only").unwrap_or(false);
    let mut q = vec![];
    if unresolved {
        q.push(("unresolved_only", "true".to_string()));
    }
    let list = c
        .list(
            &c.pp(&format!("/merge_requests/{iid}/discussions")),
            q,
            |d| {
                let notes: Vec<Value> = d["notes"]
                    .as_array()
                    .map(|n| n.iter().map(note_row).collect())
                    .unwrap_or_default();
                o([
                    ("id", d["id"].clone()),
                    ("resolvable", d["resolvable"].clone()),
                    ("resolved", d["resolved"].clone()),
                    ("notes", json!(notes)),
                ])
            },
        )
        .await?;
    ok(with(
        json!({"iid": iid, "unresolved_only": unresolved}),
        list,
    ))
}

/// Quick actions that merge or move branches have tools with their own level and pattern checks: a
/// text that hides one is refused whole, so that nobody runs it later either (editing a description
/// runs its commands as the editor).
fn no_branch_commands(c: &Call, field: &str) -> Result<(), ToolError> {
    use crate::api::quick::{NOT_FOR_MCP, split};
    let (_, cmds) = split(c.s(field).unwrap_or_default(), |n| NOT_FOR_MCP.contains(&n));
    match cmds.first() {
        None => Ok(()),
        Some((name, _)) => Err(inv(
            field,
            format!(
                "The quick action /{name} is not available to MCP tokens: use merge_mr or update_mr"
            ),
        )),
    }
}

async fn create_mr(c: Arc<Call>) -> R {
    no_branch_commands(&c, "description")?;
    let body = issuable_body(&c, false).await?;
    let v = c.post(&c.pp("/merge_requests"), body).await?;
    ok(o([
        ("iid", v["iid"].clone()),
        ("web_url", v["web_url"].clone()),
    ]))
}

async fn update_mr(c: Arc<Call>) -> R {
    no_branch_commands(&c, "description")?;
    let body = issuable_body(&c, true).await?;
    let iid = c.i("iid").unwrap_or(0);
    let v = c
        .put(&c.pp(&format!("/merge_requests/{iid}")), body)
        .await?;
    ok(o([
        ("iid", v["iid"].clone()),
        ("state", v["state"].clone()),
        ("web_url", v["web_url"].clone()),
    ]))
}

async fn add_mr_comment(c: Arc<Call>) -> R {
    no_branch_commands(&c, "body")?;
    let iid = c.i("iid").unwrap_or(0);
    let base = c.pp(&format!("/merge_requests/{iid}/discussions"));
    let body = c.rs("body");
    let (did, note) = match (c.s("discussion_id"), c.args.get("position")) {
        (Some(_), Some(_)) => {
            return Err(inv(
                "position",
                "Pass either discussion_id (reply) or position (diff comment), not both",
            ));
        }
        (Some(did), None) => {
            let n = c
                .post(&format!("{base}/{}/notes", enc(did)), json!({"body": body}))
                .await?;
            (json!(did), n["id"].clone())
        }
        (None, pos) => {
            let mut b = json!({"body": body});
            if let Some(pos) = pos {
                let mr = c.get(&c.pp(&format!("/merge_requests/{iid}")), &[]).await?;
                let refs = &mr["diff_refs"];
                if !refs.is_object() {
                    return Err(inv(
                        "position",
                        "This merge request has no diff to comment on",
                    ));
                }
                let side = pos["side"].as_str().unwrap_or("new");
                let mut x = json!({
                    "position_type": "text", "base_sha": refs["base_sha"], "start_sha": refs["start_sha"],
                    "head_sha": refs["head_sha"], "new_path": pos["path"], "old_path": pos["path"],
                });
                x[if side == "old" {
                    "old_line"
                } else {
                    "new_line"
                }] = pos["line"].clone();
                b["position"] = x;
            }
            let d = c.post(&base, b).await?;
            (d["id"].clone(), d["notes"][0]["id"].clone())
        }
    };
    ok(o([
        ("discussion_id", did),
        ("note_id", note.clone()),
        (
            "web_url",
            json!(format!("{}/-/merge_requests/{iid}#note_{}", c.web(), note)),
        ),
    ]))
}

async fn resolve_mr_discussion(c: Arc<Call>) -> R {
    let iid = c.i("iid").unwrap_or(0);
    let did = c.rs("discussion_id");
    let resolved = c.b("resolved").unwrap_or(false);
    let v = c
        .put(
            &c.pp(&format!("/merge_requests/{iid}/discussions/{}", enc(did))),
            json!({"resolved": resolved}),
        )
        .await?;
    ok(json!({"iid": iid, "discussion_id": did, "resolved": v["resolved"]}))
}

async fn set_mr_approval(c: Arc<Call>) -> R {
    let iid = c.i("iid").unwrap_or(0);
    let approved = c.b("approved").unwrap_or(false);
    let action = if approved { "approve" } else { "unapprove" };
    let v = c
        .post(&c.pp(&format!("/merge_requests/{iid}/{action}")), json!({}))
        .await?;
    let count = v["approved_by"].as_array().map(Vec::len);
    ok(with(
        json!({"iid": iid, "approved": approved}),
        o([("approvals_count", json!(count))]),
    ))
}

async fn merge_mr(c: Arc<Call>) -> R {
    let iid = c.i("iid").unwrap_or(0);
    let del = c.b("delete_source_branch").unwrap_or(false);
    let ctx = crate::perm::project_ctx(&c.app, &c.auth, &c.pid().to_string())
        .await
        .map_err(api_err)?;
    let mr = crate::api::mrs::load(&c.app, &ctx, iid)
        .await
        .map_err(api_err)?;
    c.check_branch(&mr.target_branch)?;
    if mr.force_remove_source_branch && !del {
        return Err(inv(
            "delete_source_branch",
            "This merge request always deletes its source branch when merged: pass delete_source_branch: true",
        ));
    }
    if del {
        c.check_branch(&mr.source_branch)?;
    }
    let mut body = json!({"sha": c.rs("expected_sha"), "should_remove_source_branch": del});
    // The branch just checked is the one to merge into, whatever update_mr does meanwhile.
    body[crate::api::mrs::AGREED_TARGET] = json!(mr.target_branch);
    if let Some(s) = c.b("squash") {
        body["squash"] = json!(s);
    }
    let v = c
        .put(&c.pp(&format!("/merge_requests/{iid}/merge")), body)
        .await?;
    ok(o([
        ("iid", json!(iid)),
        ("state", v["state"].clone()),
        ("merge_commit_sha", v["merge_commit_sha"].clone()),
        ("squash_commit_sha", v["squash_commit_sha"].clone()),
        ("source_branch_deleted", json!(del)),
        ("web_url", v["web_url"].clone()),
    ]))
}

// ---- ci ----

async fn list_pipelines(c: Arc<Call>) -> R {
    let mut q = vec![];
    for k in ["ref", "status"] {
        if let Some(v) = c.s(k) {
            q.push((k, v.to_string()));
        }
    }
    ok(c.list(&c.pp("/pipelines"), q, pipeline_row).await?)
}

async fn get_pipeline(c: Arc<Call>) -> R {
    let id = c.i("pipeline_id").unwrap_or(0);
    let v = c.get(&c.pp(&format!("/pipelines/{id}")), &[]).await?;
    let (jobs, _) = c
        .all(&c.pp(&format!("/pipelines/{id}/jobs")), vec![])
        .await?;
    let out = o([
        ("id", v["id"].clone()),
        ("status", v["status"].clone()),
        ("ref", v["ref"].clone()),
        ("sha", v["sha"].clone()),
        ("source", v["source"].clone()),
        ("user", user(&v["user"])),
        ("created_at", v["created_at"].clone()),
        ("started_at", v["started_at"].clone()),
        ("finished_at", v["finished_at"].clone()),
        ("duration", v["duration"].clone()),
        ("web_url", v["web_url"].clone()),
        ("jobs", json!(jobs.iter().map(job_row).collect::<Vec<_>>())),
    ]);
    ok(out)
}

/// Job log cleanup, same rules as `web/src/joblog.js`: runner timestamps (with `+`
/// continuation lines), section markers and terminal escapes removed; `\r` keeps the last rewrite.
struct LogRules {
    section: regex::Regex,
    esc: regex::Regex,
    ts: regex::Regex,
}

static LOG_RULES: std::sync::LazyLock<LogRules> = std::sync::LazyLock::new(|| LogRules {
    section: regex::Regex::new(
        r"section_(?:start|end):\d+:[A-Za-z0-9_.-]+(?:\[[^\]]*\])?\r?\x1b\[0K",
    )
    .unwrap(),
    esc: regex::Regex::new(r"\x1b\[[0-9;?]*[A-Za-z]|\x1b\][^\x07]*\x07|\x1b[()][A-Z0-9]").unwrap(),
    ts: regex::Regex::new(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?Z [0-9a-f]{2}[OE]([ +])")
        .unwrap(),
});

impl LogRules {
    /// (line body, continues the previous line)
    fn split<'a>(&self, raw: &'a str) -> (&'a str, bool) {
        match self.ts.captures(raw) {
            Some(m) => (&raw[m.get(0).map_or(0, |x| x.end())..], &m[1] == "+"),
            None => (raw, false),
        }
    }
    /// None for a line that only carried section markers.
    fn clean(&self, line: &str) -> Option<String> {
        let line = line.trim_end_matches('\r');
        let stripped = self.section.replace_all(line, "");
        let had_marker = stripped.len() != line.len();
        let text = self.esc.replace_all(&stripped, "");
        let text = text.rsplit('\r').next().unwrap_or("").to_string();
        (!(had_marker && text.is_empty())).then_some(text)
    }
}

/// Keeps the last 200 lines (`tail`) or the lines `first..=last` of the cleaned log.
struct LogSink {
    tail: bool,
    first: i64,
    last: i64,
    kept: std::collections::VecDeque<String>,
    total: i64,
}

impl LogSink {
    fn add(&mut self, line: Option<String>) {
        let Some(l) = line else { return };
        self.total += 1;
        if self.tail {
            self.kept.push_back(l);
            if self.kept.len() > 200 {
                self.kept.pop_front();
            }
        } else if self.total >= self.first && self.total <= self.last {
            self.kept.push_back(l);
        }
    }
}

/// Cleans a whole log stream into `sink`.
async fn read_log<Rd: tokio::io::AsyncBufRead + Unpin>(
    mut reader: Rd,
    sink: &mut LogSink,
) -> std::io::Result<()> {
    let rules = &*LOG_RULES;
    let mut pending: Option<String> = None;
    let mut buf = vec![];
    loop {
        buf.clear();
        if reader.read_until(b'\n', &mut buf).await? == 0 {
            break;
        }
        let raw = String::from_utf8_lossy(&buf);
        let raw = raw.strip_suffix('\n').unwrap_or(&raw);
        let (body, cont) = rules.split(raw);
        if cont && let Some(p) = &mut pending {
            p.push_str(body);
            continue;
        }
        if let Some(prev) = pending.replace(body.to_string()) {
            sink.add(rules.clean(&prev));
        }
    }
    if let Some(prev) = pending {
        sink.add(rules.clean(&prev));
    }
    Ok(())
}

async fn get_job_log(c: Arc<Call>) -> R {
    use futures_util::TryStreamExt;
    let id = c.i("job_id").unwrap_or(0);
    let job = c.get(&c.pp(&format!("/jobs/{id}")), &[]).await?;
    let start = c.i("start_line");
    let end = c.i("end_line");
    if let (Some(s), Some(e)) = (start, end)
        && e < s
    {
        return Err(inv("end_line", "end_line must be >= start_line"));
    }
    if end.is_some() && start.is_none() {
        return Err(inv("start_line", "start_line is required with end_line"));
    }
    let r = c
        .send(Method::GET, &c.pp(&format!("/jobs/{id}/trace")), &[], None)
        .await?;
    if !r.status().is_success() {
        return Err(status_err(r.status(), &Value::Null));
    }
    let stream = r
        .into_body()
        .into_data_stream()
        .map_err(std::io::Error::other);
    let reader = tokio::io::BufReader::new(tokio_util::io::StreamReader::new(stream));
    let tail = start.is_none();
    let first = start.unwrap_or(1);
    let mut sink = LogSink {
        tail,
        first,
        last: end.unwrap_or(i64::MAX).min(first + 1999),
        kept: Default::default(),
        total: 0,
    };
    read_log(reader, &mut sink).await.map_err(internal)?;
    let total = sink.total;
    if !tail && first > total.max(1) {
        return Err(inv(
            "start_line",
            format!("start_line is past the end ({total} lines)"),
        ));
    }
    // Block 2 holds at most 256 KiB: a tail keeps its newest lines, a range its first ones.
    let mut lines: Vec<String> = sink.kept.into_iter().collect();
    let mut size: usize = lines.iter().map(|l| l.len() + 1).sum();
    while size > RAW_MAX {
        let l = if tail {
            lines.remove(0)
        } else {
            lines.pop().unwrap_or_default()
        };
        size -= l.len() + 1;
    }
    let shown = lines.len() as i64;
    let (s, e) = if tail {
        (total - shown + 1, total)
    } else {
        (first, first + shown - 1)
    };
    let mut raw = String::with_capacity(size);
    for l in &lines {
        raw.push_str(l);
        raw.push('\n');
    }
    let mut out = o([
        ("job_id", json!(id)),
        ("name", job["name"].clone()),
        ("status", job["status"].clone()),
        ("total_lines", json!(total)),
    ]);
    if shown > 0 {
        set(&mut out, "start_line", json!(s));
        set(&mut out, "end_line", json!(e));
    }
    let wanted_end = end.unwrap_or(total).min(total);
    if tail && s > 1 {
        set(&mut out, "truncated", json!(true));
        set(
            &mut out,
            "note",
            json!("only the last lines are shown; pass start_line (and end_line) for earlier ones"),
        );
    } else if !tail && e < wanted_end {
        set(&mut out, "truncated", json!(true));
        set(&mut out, "next_start_line", json!(e + 1));
    }
    Ok(Out {
        json: out,
        raw: Some(raw),
    })
}

async fn create_pipeline(c: Arc<Call>) -> R {
    let mut body = json!({"ref": c.rs("ref")});
    if let Some(v) = c.args.get("variables") {
        body["variables"] = v.clone();
    }
    let v = c.post(&c.pp("/pipeline"), body).await?;
    ok(o([
        ("id", v["id"].clone()),
        ("status", v["status"].clone()),
        ("ref", v["ref"].clone()),
        ("sha", v["sha"].clone()),
        ("web_url", v["web_url"].clone()),
    ]))
}

async fn pipeline_action(c: &Call, action: &str) -> R {
    let id = c.i("pipeline_id").unwrap_or(0);
    let v = c
        .post(&c.pp(&format!("/pipelines/{id}/{action}")), json!({}))
        .await?;
    ok(o([
        ("id", v["id"].clone()),
        ("status", v["status"].clone()),
        ("web_url", v["web_url"].clone()),
    ]))
}

async fn retry_pipeline(c: Arc<Call>) -> R {
    pipeline_action(&c, "retry").await
}

async fn cancel_pipeline(c: Arc<Call>) -> R {
    pipeline_action(&c, "cancel").await
}

async fn job_action(c: &Call, action: &str) -> R {
    let id = c.i("job_id").unwrap_or(0);
    let v = c
        .post(&c.pp(&format!("/jobs/{id}/{action}")), json!({}))
        .await?;
    ok(o([
        ("id", v["id"].clone()),
        ("name", v["name"].clone()),
        ("status", v["status"].clone()),
        (
            "from_job_id",
            if v["id"] != id {
                json!(id)
            } else {
                Value::Null
            },
        ),
        ("web_url", v["web_url"].clone()),
    ]))
}

async fn retry_job(c: Arc<Call>) -> R {
    job_action(&c, "retry").await
}

async fn cancel_job(c: Arc<Call>) -> R {
    job_action(&c, "cancel").await
}

async fn play_job(c: Arc<Call>) -> R {
    job_action(&c, "play").await
}

// ---- admin ----

async fn list_members(c: Arc<Call>) -> R {
    ok(c.list(&c.pp("/members"), vec![], |m| {
        o([
            ("username", m["username"].clone()),
            (
                "access_level",
                json!(access_name(m["access_level"].as_i64().unwrap_or(-1))),
            ),
            ("expires_at", m["expires_at"].clone()),
        ])
    })
    .await?)
}

fn var_row(v: &Value) -> Value {
    json!({"key": v["key"], "protected": v["protected"] == true, "masked": v["masked"] == true})
}

async fn list_variables(c: Arc<Call>) -> R {
    ok(c.list(&c.pp("/variables"), vec![], var_row).await?)
}

fn protected_row(b: &Value) -> Value {
    let lvl = |k: &str| json!(access_name(b[k][0]["access_level"].as_i64().unwrap_or(-1)));
    json!({
        "name": b["name"], "push_level": lvl("push_access_levels"), "merge_level": lvl("merge_access_levels"),
        "allow_force_push": b["allow_force_push"] == true,
    })
}

async fn list_protected_branches(c: Arc<Call>) -> R {
    ok(c.list(&c.pp("/protected_branches"), vec![], protected_row)
        .await?)
}

async fn set_member(c: Arc<Call>) -> R {
    let username = c.rs("username");
    let uid = c.user_id("username", username).await?;
    let level = access_level(c.rs("access_level"));
    let path = c.pp(&format!("/members/{uid}"));
    let v = if c.exists(&path).await? {
        c.put(&path, json!({"access_level": level})).await?
    } else {
        c.post(
            &c.pp("/members"),
            json!({"user_id": uid, "access_level": level}),
        )
        .await?
    };
    ok(json!({
        "username": v["username"], "access_level": access_name(v["access_level"].as_i64().unwrap_or(-1)),
    }))
}

async fn remove_member(c: Arc<Call>) -> R {
    let username = c.rs("username");
    let uid = c.user_id("username", username).await?;
    c.delete(&c.pp(&format!("/members/{uid}")), &[]).await?;
    ok(json!({"username": username, "removed": true}))
}

async fn set_variable(c: Arc<Call>) -> R {
    let key = c.rs("key");
    let path = c.pp(&format!("/variables/{}", enc(key)));
    let mut body = json!({"key": key, "value": c.rs("value")});
    for k in ["protected", "masked"] {
        if let Some(b) = c.b(k) {
            body[k] = json!(b);
        }
    }
    let v = if c.exists(&path).await? {
        c.put(&path, body).await?
    } else {
        c.post(&c.pp("/variables"), body).await?
    };
    ok(var_row(&v))
}

async fn delete_variable(c: Arc<Call>) -> R {
    let key = c.rs("key");
    c.delete(&c.pp(&format!("/variables/{}", enc(key))), &[])
        .await?;
    ok(json!({"key": key, "deleted": true}))
}

async fn protect_branch(c: Arc<Call>) -> R {
    let mut body = json!({"name": c.rs("name")});
    for (k, v4) in [
        ("push_level", "push_access_level"),
        ("merge_level", "merge_access_level"),
    ] {
        if let Some(l) = c.s(k) {
            body[v4] = json!(access_level(l));
        }
    }
    if let Some(f) = c.b("allow_force_push") {
        body["allow_force_push"] = json!(f);
    }
    let v = c.post(&c.pp("/protected_branches"), body).await?;
    ok(protected_row(&v))
}

async fn unprotect_branch(c: Arc<Call>) -> R {
    let name = c.rs("name");
    c.delete(&c.pp(&format!("/protected_branches/{}", enc(name))), &[])
        .await?;
    ok(json!({"name": name, "unprotected": true}))
}

async fn update_project(c: Arc<Call>) -> R {
    let mut body = json!({});
    for k in ["description", "default_branch"] {
        if let Some(v) = c.s(k) {
            body[k] = json!(v);
        }
    }
    if body.as_object().is_some_and(Map::is_empty) {
        return Err(ToolError::new(
            "invalid_arguments",
            "Nothing to change: pass description and/or default_branch",
        ));
    }
    let v = c.put(&c.pp(""), body).await?;
    let mut out = o([
        ("id", v["id"].clone()),
        ("default_branch", v["default_branch"].clone()),
        ("web_url", v["web_url"].clone()),
    ]);
    add_description(&mut out, &v["description"]);
    ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sets(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    /// A value of the right type for every property, nested objects included.
    fn sample(ty: Ty) -> Value {
        match ty {
            Ty::Str => json!("x"),
            Ty::Int(min, _) => json!(min),
            Ty::Bool => json!(true),
            Ty::Enum(e) => json!(e[0]),
            Ty::Strs => json!(["a"]),
            Ty::Obj(ps) => sample_obj(ps),
            Ty::Objs(ps) => json!([sample_obj(ps)]),
        }
    }

    fn sample_obj(ps: &[P]) -> Value {
        Value::Object(
            ps.iter()
                .map(|p| (p.name.to_string(), sample(p.ty)))
                .collect(),
        )
    }

    #[test]
    fn counts_and_token_budget() {
        // §9.7: (level, toolsets) → (tools, max bytes of the tools/list result)
        let all = sets(&TOOLSETS);
        let def = sets(&DEFAULT_TOOLSETS);
        for (level, ts, n, max) in [
            (Level::Read, &def, 26, 14 << 10),
            (Level::Write, &def, 44, 24 << 10),
            (Level::Destructive, &all, 59, 32 << 10),
        ] {
            let list = list_json(level, ts);
            let bytes = json!({"tools": list}).to_string().len();
            assert_eq!(list.len(), n, "{level:?}");
            assert!(bytes <= max, "{level:?}: {bytes} > {max}");
        }
        assert_eq!(TOOLS.len(), 59);
        let mut names: Vec<&str> = TOOLS.iter().map(|t| t.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), 59);
    }

    #[test]
    fn every_tool_is_consistent() {
        for t in TOOLS {
            let d = description(t);
            assert!(
                d.len() <= 200,
                "{}: description has {} chars",
                t.name,
                d.len()
            );
            assert!(d.starts_with(&format!("[{}] ", t.level.name())));
            let j = tool_json(t);
            let a = &j["annotations"];
            assert_eq!(a["readOnlyHint"], t.level == Level::Read, "{}", t.name);
            assert_eq!(
                a["destructiveHint"],
                t.level == Level::Destructive,
                "{}",
                t.name
            );
            assert_eq!(a["idempotentHint"], t.idempotent);
            assert_eq!(a["openWorldHint"], false);
            assert_eq!(j["inputSchema"]["additionalProperties"], false);
            assert_eq!(t.project, !matches!(t.name, "whoami" | "list_projects"));
            if t.toolset == "admin" {
                assert!(
                    t.level != Level::Write,
                    "{}: admin writes are destructive",
                    t.name
                );
            }
            // Every schema property is accepted...
            let full = sample_obj(&all_params(t));
            validate(t, &full).unwrap_or_else(|e| panic!("{}: {}", t.name, e.message));
            // ...an unknown one is refused and named...
            let mut extra = full.clone();
            extra["bogus"] = json!(1);
            assert_eq!(
                validate(t, &extra).unwrap_err().field.as_deref(),
                Some("bogus")
            );
            // ...and so is a missing required one or a wrong type.
            for p in all_params(t) {
                let mut v = full.clone();
                if p.req {
                    v.as_object_mut().unwrap().remove(p.name);
                    assert_eq!(validate(t, &v).unwrap_err().field.as_deref(), Some(p.name));
                }
                let mut v = full.clone();
                v[p.name] = json!({"wrong": "type"});
                if !matches!(p.ty, Ty::Obj(_)) {
                    assert_eq!(validate(t, &v).unwrap_err().field.as_deref(), Some(p.name));
                }
            }
        }
    }

    #[test]
    fn nested_validation_names_the_field() {
        let t = find("commit_files").unwrap();
        let e = validate(
            t,
            &json!({"project": "a/b", "branch": "x", "message": "m", "actions": [{"action": "create", "path": "a", "x": 1}]}),
        )
        .unwrap_err();
        assert_eq!(e.field.as_deref(), Some("actions[0].x"));
        let e = validate(t, &json!({"project": "a/b", "branch": "x", "message": "m", "actions": [{"action": "nope", "path": "a"}]})).unwrap_err();
        assert_eq!(e.field.as_deref(), Some("actions[0].action"));
        let e = validate(
            find("list_issues").unwrap(),
            &json!({"project": "a/b", "per_page": 101}),
        )
        .unwrap_err();
        assert_eq!(e.field.as_deref(), Some("per_page"));
        let e = validate(
            find("get_issue").unwrap(),
            &json!({"project": "a/b", "iid": "3"}),
        )
        .unwrap_err();
        assert_eq!(e.field.as_deref(), Some("iid"));
    }

    #[test]
    fn output_helpers() {
        assert_eq!(
            o([
                ("a", json!(null)),
                ("b", json!("")),
                ("c", json!([])),
                ("d", json!(false)),
                ("x_at", json!("2026-01-02T03:04:05.678+02:00"))
            ]),
            json!({"d": false, "x_at": "2026-01-02T01:04:05Z"})
        );
        assert_eq!(cut("aé", 2), ("a", true));
        assert_eq!(counts("@@ -1 +1 @@\n-a\n+b\n+c\n context"), (2, 1));
        assert!(super::super::branch_allowed(&sets(&["llm/*"]), "llm/a/b"));
        assert!(!super::super::branch_allowed(&sets(&["llm/*"]), "main"));
        assert!(super::super::branch_allowed(&sets(&["main"]), "main"));
    }

    #[test]
    fn job_log_cleanup() {
        let r = &*LOG_RULES;
        assert_eq!(r.clean("\x1b[32;1mok\x1b[0m"), Some("ok".into()));
        assert_eq!(r.clean("section_start:1:build\r\x1b[0K"), None);
        assert_eq!(
            r.clean("section_start:1:build\r\x1b[0KStep 1"),
            Some("Step 1".into())
        );
        assert_eq!(r.clean("10%\r50%\r100%"), Some("100%".into()));
        assert_eq!(r.split("2026-01-01T00:00:00.1Z 00O+tail"), ("tail", true));
        assert_eq!(r.split("plain"), ("plain", false));
    }
}
