//! In-process reads with `gix`, for operations whose cost depends only on what is returned.
//! At most 4 repositories are kept open (4 MB object cache each), closed after 60 s idle.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{FixedOffset, TimeZone};
use gix::ObjectId;
use gix::bstr::ByteSlice;

use crate::error::{ApiError, ApiResult};

const MAX_OPEN: usize = 4;
const IDLE: Duration = Duration::from_secs(60);
const OBJECT_CACHE: usize = 4 << 20;

type Shared = Arc<Mutex<gix::Repository>>;

#[derive(Default)]
pub struct RepoCache {
    open: Mutex<Vec<(PathBuf, Instant, Shared)>>,
}

impl RepoCache {
    fn get(&self, path: &PathBuf) -> ApiResult<Shared> {
        let mut open = self.open.lock().unwrap();
        if let Some(e) = open.iter_mut().find(|e| &e.0 == path) {
            e.1 = Instant::now();
            return Ok(e.2.clone());
        }
        let mut repo = gix::open_opts(path, gix::open::Options::isolated())
            .map_err(|e| ApiError::internal(format!("open repo: {e}")))?;
        repo.object_cache_size(OBJECT_CACHE);
        let shared = Arc::new(Mutex::new(repo));
        if open.len() >= MAX_OPEN
            && let Some(i) = open
                .iter()
                .enumerate()
                .min_by_key(|(_, e)| e.1)
                .map(|(i, _)| i)
        {
            open.remove(i);
        }
        open.push((path.clone(), Instant::now(), shared.clone()));
        Ok(shared)
    }

    /// Runs `f` on the repository in a blocking thread.
    pub async fn with<T: Send + 'static>(
        self: &Arc<Self>,
        path: PathBuf,
        f: impl FnOnce(&gix::Repository) -> ApiResult<T> + Send + 'static,
    ) -> ApiResult<T> {
        let this = self.clone();
        tokio::task::spawn_blocking(move || {
            let shared = this.get(&path)?;
            let repo = shared.lock().unwrap();
            f(&repo)
        })
        .await
        .map_err(ApiError::internal)?
    }

    /// Drops repositories idle for more than 60 s; also called after pushes so refs are re-read.
    pub fn sweep(&self) {
        self.open.lock().unwrap().retain(|e| e.1.elapsed() < IDLE);
    }

    pub fn forget(&self, path: &PathBuf) {
        self.open.lock().unwrap().retain(|e| &e.0 != path);
    }
}

fn err(e: impl std::fmt::Display) -> ApiError {
    ApiError::internal(e)
}

#[derive(Debug, Clone)]
pub struct Signature {
    pub name: String,
    pub email: String,
    pub time: String,
}

#[derive(Debug, Clone)]
pub struct CommitInfo {
    pub id: String,
    pub tree: String,
    pub parents: Vec<String>,
    pub author: Signature,
    pub committer: Signature,
    pub message: String,
}

impl CommitInfo {
    pub fn title(&self) -> String {
        self.message.lines().next().unwrap_or("").to_string()
    }
    pub fn short_id(&self) -> String {
        self.id[..8.min(self.id.len())].to_string()
    }
}

fn sig(s: gix::actor::SignatureRef<'_>) -> Signature {
    let t = s.time().unwrap_or_default();
    let off = FixedOffset::east_opt(t.offset).unwrap_or(FixedOffset::east_opt(0).unwrap());
    let time = off
        .timestamp_opt(t.seconds, 0)
        .single()
        .map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::Millis, false))
        .unwrap_or_default();
    Signature {
        name: s.name.to_str_lossy().to_string(),
        email: s.email.to_str_lossy().to_string(),
        time,
    }
}

pub fn commit_info(repo: &gix::Repository, id: ObjectId) -> ApiResult<CommitInfo> {
    let c = repo
        .find_commit(id)
        .map_err(|_| ApiError::not_found("Commit"))?;
    let r = c.decode().map_err(err)?;
    Ok(CommitInfo {
        id: id.to_string(),
        tree: r.tree().to_string(),
        parents: r.parents().map(|p| p.to_string()).collect(),
        author: sig(r.author().map_err(err)?),
        committer: sig(r.committer().map_err(err)?),
        message: r.message.to_str_lossy().to_string(),
    })
}

/// Resolves a branch, tag (peeled to its commit) or (abbreviated) SHA to a commit id.
pub fn resolve_commit(repo: &gix::Repository, rev: &str) -> Option<ObjectId> {
    if rev.is_empty() || rev.starts_with('-') || rev.contains("..") {
        return None;
    }
    // A full name is exact: never a branch or tag that happens to be called `refs/...`.
    if rev.starts_with("refs/") {
        let id = repo
            .try_find_reference(rev)
            .ok()??
            .peel_to_id()
            .ok()?
            .detach();
        return Some(repo.find_object(id).ok()?.peel_to_commit().ok()?.id);
    }
    for name in [
        format!("refs/heads/{rev}"),
        format!("refs/tags/{rev}"),
        rev.to_string(),
    ] {
        if name.starts_with("refs/")
            && let Ok(Some(mut r)) = repo.try_find_reference(name.as_str())
            && let Ok(id) = r.peel_to_id()
            && let Ok(obj) = repo.find_object(id.detach())
            && let Ok(c) = obj.peel_to_commit()
        {
            return Some(c.id);
        }
    }
    let id = repo.rev_parse_single(rev).ok()?;
    let c = repo.find_object(id.detach()).ok()?.peel_to_commit().ok()?;
    Some(c.id)
}

pub fn is_empty(repo: &gix::Repository) -> bool {
    repo.references()
        .ok()
        .and_then(|r| r.all().ok().map(|mut i| i.next().is_none()))
        .unwrap_or(true)
}

pub struct RefInfo {
    pub name: String,
    pub target: String,
    /// For annotated tags: (tag message, tagger).
    pub annotation: Option<(String, Option<Signature>)>,
}

pub fn branches(repo: &gix::Repository) -> ApiResult<Vec<RefInfo>> {
    let platform = repo.references().map_err(err)?;
    let mut out = vec![];
    for r in platform.local_branches().map_err(err)? {
        let mut r = r.map_err(err)?;
        let name = r.name().shorten().to_string();
        if let Ok(id) = r.peel_to_id() {
            out.push(RefInfo {
                name,
                target: id.to_string(),
                annotation: None,
            });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

pub fn tags(repo: &gix::Repository) -> ApiResult<Vec<RefInfo>> {
    let platform = repo.references().map_err(err)?;
    let mut out = vec![];
    for r in platform.tags().map_err(err)? {
        let mut r = r.map_err(err)?;
        let name = r.name().shorten().to_string();
        let direct = r.target().try_id().map(|i| i.to_owned());
        let mut annotation = None;
        if let Some(direct) = direct
            && let Ok(obj) = repo.find_object(direct)
            && obj.kind == gix::object::Kind::Tag
            && let Ok(tag) = obj.try_into_tag()
            && let Ok(t) = tag.decode()
        {
            annotation = Some((
                t.message.to_str_lossy().to_string(),
                t.tagger().ok().flatten().map(sig),
            ));
        }
        let Ok(id) = r.peel_to_id() else { continue };
        out.push(RefInfo {
            name,
            target: id.to_string(),
            annotation,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// One page of `git log <start>` in commit-time order (skips `skip` commits).
pub fn log(
    repo: &gix::Repository,
    start: ObjectId,
    skip: usize,
    limit: usize,
    until: Option<i64>,
    since: Option<i64>,
) -> ApiResult<Vec<CommitInfo>> {
    let walk = repo
        .rev_walk([start])
        .sorting(gix::revision::walk::Sorting::ByCommitTime(
            Default::default(),
        ))
        .all()
        .map_err(err)?;
    let mut out = vec![];
    let mut skipped = 0;
    for info in walk {
        let info = info.map_err(err)?;
        let t = info.commit_time.unwrap_or_default();
        if until.is_some_and(|u| t > u) {
            continue;
        }
        if since.is_some_and(|s| t < s) {
            continue;
        }
        if skipped < skip {
            skipped += 1;
            continue;
        }
        out.push(commit_info(repo, info.id)?);
        if out.len() >= limit {
            break;
        }
    }
    Ok(out)
}

/// Commits reachable from `head` but not from `base` (newest first), capped.
pub fn commits_between(
    repo: &gix::Repository,
    base: Option<ObjectId>,
    head: ObjectId,
    cap: usize,
) -> ApiResult<Vec<CommitInfo>> {
    let mut platform = repo
        .rev_walk([head])
        .sorting(gix::revision::walk::Sorting::ByCommitTime(
            Default::default(),
        ));
    if let Some(b) = base {
        platform = platform.with_hidden([b]);
    }
    let mut out = vec![];
    for info in platform.all().map_err(err)? {
        let info = info.map_err(err)?;
        out.push(commit_info(repo, info.id)?);
        if out.len() >= cap {
            break;
        }
    }
    Ok(out)
}

pub fn merge_base(repo: &gix::Repository, a: ObjectId, b: ObjectId) -> ApiResult<Option<ObjectId>> {
    Ok(repo.merge_base(a, b).ok().flatten().map(|i| i.detach()))
}

pub fn is_ancestor(repo: &gix::Repository, ancestor: ObjectId, of: ObjectId) -> ApiResult<bool> {
    if ancestor == of {
        return Ok(true);
    }
    Ok(merge_base(repo, ancestor, of)? == Some(ancestor))
}

#[derive(Debug, Clone)]
pub struct TreeEntry {
    pub id: String,
    pub name: String,
    pub path: String,
    pub kind: &'static str,
    pub mode: String,
}

fn kind_of(mode: gix::object::tree::EntryMode) -> &'static str {
    if mode.is_tree() {
        "tree"
    } else if mode.is_commit() {
        "commit"
    } else {
        "blob"
    }
}

fn mode_str(mode: gix::object::tree::EntryMode) -> String {
    format!("{:06o}", mode.value())
}

/// Bytes of path strings a recursive listing may build: each level repeats the path above it.
const MAX_TREE_BYTES: usize = 32 << 20;
/// The longest path followed (Linux' PATH_MAX): no checkout could hold a longer one.
const MAX_TREE_PATH: usize = 4096;

/// Lists a directory (optionally recursive) at `commit:path`. None if the path is not a tree. A
/// recursive listing stops after 100,000 entries or `MAX_TREE_BYTES`.
pub fn tree(
    repo: &gix::Repository,
    commit: ObjectId,
    path: &str,
    recursive: bool,
) -> ApiResult<Option<Vec<TreeEntry>>> {
    let c = repo.find_commit(commit).map_err(err)?;
    let root = c.tree().map_err(err)?;
    let path = path.trim_matches('/');
    let tree = if path.is_empty() {
        root
    } else {
        match root.lookup_entry_by_path(path).map_err(err)? {
            Some(e) if e.mode().is_tree() => repo.find_tree(e.object_id()).map_err(err)?,
            _ => return Ok(None),
        }
    };
    let mut out = vec![];
    let mut bytes = 0;
    let mut stack = vec![(tree.id, path.to_string())];
    'walk: while let Some((tid, prefix)) = stack.pop() {
        let t = repo.find_tree(tid).map_err(err)?;
        let decoded = t.decode().map_err(err)?;
        for e in decoded.entries.iter() {
            bytes += prefix.len() + 2 * e.filename.len();
            if recursive && (bytes > MAX_TREE_BYTES || out.len() >= 100_000) {
                break 'walk;
            }
            let name = e.filename.to_str_lossy().to_string();
            let full = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            if recursive && e.mode.is_tree() && full.len() <= MAX_TREE_PATH {
                stack.push((e.oid.to_owned(), full.clone()));
            }
            out.push(TreeEntry {
                id: e.oid.to_string(),
                name,
                path: full,
                kind: kind_of(e.mode),
                mode: mode_str(e.mode),
            });
        }
    }
    // GitLab order: trees first, then by name.
    out.sort_by(|a, b| {
        (a.kind != "tree")
            .cmp(&(b.kind != "tree"))
            .then_with(|| a.path.cmp(&b.path))
    });
    Ok(Some(out))
}

pub struct BlobMeta {
    pub id: ObjectId,
    pub mode: String,
    pub size: u64,
}

/// Finds a blob at `commit:path`.
pub fn blob_meta(
    repo: &gix::Repository,
    commit: ObjectId,
    path: &str,
) -> ApiResult<Option<BlobMeta>> {
    let c = repo.find_commit(commit).map_err(err)?;
    let root = c.tree().map_err(err)?;
    let Some(e) = root
        .lookup_entry_by_path(path.trim_matches('/'))
        .map_err(err)?
    else {
        return Ok(None);
    };
    if !e.mode().is_blob_or_symlink() {
        return Ok(None);
    }
    let id = e.object_id();
    let size = repo.find_header(id).map_err(err)?.size();
    Ok(Some(BlobMeta {
        id,
        mode: mode_str(e.mode()),
        size,
    }))
}

pub fn blob_size(repo: &gix::Repository, id: ObjectId) -> ApiResult<Option<u64>> {
    match repo.find_header(id) {
        Ok(h) if h.kind() == gix::object::Kind::Blob => Ok(Some(h.size())),
        _ => Ok(None),
    }
}

pub fn read_blob(repo: &gix::Repository, id: ObjectId) -> ApiResult<Vec<u8>> {
    Ok(repo
        .find_blob(id)
        .map_err(|_| ApiError::not_found("Blob"))?
        .data
        .clone())
}

pub fn is_binary(data: &[u8]) -> bool {
    data.iter().take(8000).any(|b| *b == 0)
}

#[derive(Debug, Clone)]
pub struct DiffFile {
    pub old_path: String,
    pub new_path: String,
    pub a_mode: String,
    pub b_mode: String,
    pub new_file: bool,
    pub renamed_file: bool,
    pub deleted_file: bool,
    pub diff: String,
    pub too_large: bool,
    pub collapsed: bool,
    pub binary: bool,
    pub additions: usize,
    pub deletions: usize,
}

pub struct DiffLimits {
    pub max_files: usize,
    pub max_lines: usize,
    pub max_bytes: u64,
}

/// Diff between two commits' trees (old = None means the empty tree), with rename detection.
/// Returns (files, overflow) where overflow means more files than `max_files` changed.
pub fn diff(
    repo: &gix::Repository,
    old: Option<ObjectId>,
    new: ObjectId,
    limits: &DiffLimits,
) -> ApiResult<(Vec<DiffFile>, bool)> {
    let new_tree = repo.find_commit(new).map_err(err)?.tree().map_err(err)?;
    let old_tree = match old {
        Some(o) => Some(repo.find_commit(o).map_err(err)?.tree().map_err(err)?),
        None => None,
    };
    let opts = gix::diff::Options::default().with_rewrites(Some(gix::diff::Rewrites::default()));
    let changes = repo
        .diff_tree_to_tree(old_tree.as_ref(), Some(&new_tree), Some(opts))
        .map_err(err)?;
    use gix::object::tree::diff::ChangeDetached as C;
    let mut files = vec![];
    let mut overflow = false;
    for ch in changes {
        let (old_path, new_path, a_mode, b_mode, a_id, b_id, kind) = match ch {
            C::Addition {
                location,
                entry_mode,
                id,
                ..
            } => {
                if entry_mode.is_tree() {
                    continue;
                }
                let p = location.to_str_lossy().to_string();
                (p.clone(), p, None, Some(entry_mode), None, Some(id), 'A')
            }
            C::Deletion {
                location,
                entry_mode,
                id,
                ..
            } => {
                if entry_mode.is_tree() {
                    continue;
                }
                let p = location.to_str_lossy().to_string();
                (p.clone(), p, Some(entry_mode), None, Some(id), None, 'D')
            }
            C::Modification {
                location,
                previous_entry_mode,
                previous_id,
                entry_mode,
                id,
            } => {
                if entry_mode.is_tree() {
                    continue;
                }
                let p = location.to_str_lossy().to_string();
                (
                    p.clone(),
                    p,
                    Some(previous_entry_mode),
                    Some(entry_mode),
                    Some(previous_id),
                    Some(id),
                    'M',
                )
            }
            C::Rewrite {
                source_location,
                source_entry_mode,
                source_id,
                entry_mode,
                id,
                location,
                copy,
                ..
            } => {
                if entry_mode.is_tree() {
                    continue;
                }
                let k = if copy { 'A' } else { 'R' };
                (
                    source_location.to_str_lossy().to_string(),
                    location.to_str_lossy().to_string(),
                    if copy { None } else { Some(source_entry_mode) },
                    Some(entry_mode),
                    if copy { None } else { Some(source_id) },
                    Some(id),
                    k,
                )
            }
        };
        if files.len() >= limits.max_files {
            overflow = true;
            break;
        }
        let mut f = DiffFile {
            old_path: if kind == 'A' && a_id.is_none() {
                new_path.clone()
            } else {
                old_path
            },
            new_path,
            a_mode: a_mode.map(mode_str).unwrap_or_else(|| "0".into()),
            b_mode: b_mode.map(mode_str).unwrap_or_else(|| "0".into()),
            new_file: a_id.is_none(),
            renamed_file: kind == 'R',
            deleted_file: b_id.is_none(),
            diff: String::new(),
            too_large: false,
            collapsed: false,
            binary: false,
            additions: 0,
            deletions: 0,
        };
        let size = |id: Option<ObjectId>| {
            id.and_then(|i| repo.find_header(i).ok())
                .map(|h| h.size())
                .unwrap_or(0)
        };
        if size(a_id) > limits.max_bytes || size(b_id) > limits.max_bytes {
            f.too_large = true;
            f.collapsed = true;
            files.push(f);
            continue;
        }
        let read = |id: Option<ObjectId>| -> ApiResult<Vec<u8>> {
            match id {
                Some(i)
                    if a_mode.map(|m| m.is_commit()).unwrap_or(false)
                        || b_mode.map(|m| m.is_commit()).unwrap_or(false) =>
                {
                    Ok(format!("Subproject commit {i}\n").into_bytes())
                }
                Some(i) => read_blob(repo, i),
                None => Ok(vec![]),
            }
        };
        let (a, b) = (read(a_id)?, read(b_id)?);
        if is_binary(&a) || is_binary(&b) {
            f.binary = true;
            if a != b {
                f.diff = format!(
                    "Binary files a/{} and b/{} differ\n",
                    f.old_path, f.new_path
                );
            }
            files.push(f);
            continue;
        }
        let (text, adds, dels) =
            unified(&String::from_utf8_lossy(&a), &String::from_utf8_lossy(&b));
        if adds + dels > limits.max_lines {
            f.too_large = true;
            f.collapsed = true;
        } else {
            f.diff = text;
        }
        f.additions = adds;
        f.deletions = dels;
        files.push(f);
    }
    Ok((files, overflow))
}

/// Every path a change touches, both sides of a rename included, whatever the display limits.
pub fn touched_paths(
    repo: &gix::Repository,
    old: ObjectId,
    new: ObjectId,
) -> ApiResult<Vec<String>> {
    let new_tree = repo.find_commit(new).map_err(err)?.tree().map_err(err)?;
    let old_tree = repo.find_commit(old).map_err(err)?.tree().map_err(err)?;
    let opts = gix::diff::Options::default().with_rewrites(None);
    let changes = repo
        .diff_tree_to_tree(Some(&old_tree), Some(&new_tree), Some(opts))
        .map_err(err)?;
    use gix::object::tree::diff::ChangeDetached as C;
    Ok(changes
        .into_iter()
        .filter_map(|ch| match ch {
            C::Addition {
                location,
                entry_mode,
                ..
            }
            | C::Deletion {
                location,
                entry_mode,
                ..
            }
            | C::Modification {
                location,
                entry_mode,
                ..
            }
            | C::Rewrite {
                location,
                entry_mode,
                ..
            } => (!entry_mode.is_tree()).then(|| location.to_str_lossy().to_string()),
        })
        .collect())
}

/// Paths that differ between two commits (no rename detection), for `rules:changes`.
pub fn changed_paths(
    repo: &gix::Repository,
    old: ObjectId,
    new: ObjectId,
) -> ApiResult<Vec<String>> {
    let new_tree = repo.find_commit(new).map_err(err)?.tree().map_err(err)?;
    let old_tree = repo.find_commit(old).map_err(err)?.tree().map_err(err)?;
    let changes = repo
        .diff_tree_to_tree(Some(&old_tree), Some(&new_tree), None)
        .map_err(err)?;
    use gix::object::tree::diff::ChangeDetached as C;
    Ok(changes
        .into_iter()
        .filter_map(|ch| match ch {
            C::Addition {
                location,
                entry_mode,
                ..
            }
            | C::Deletion {
                location,
                entry_mode,
                ..
            }
            | C::Modification {
                location,
                entry_mode,
                ..
            } => (!entry_mode.is_tree()).then(|| location.to_str_lossy().to_string()),
            C::Rewrite { location, .. } => Some(location.to_str_lossy().to_string()),
        })
        .collect())
}

/// Unified diff hunks (3 lines of context), GitLab style (no file header lines).
pub fn unified(a: &str, b: &str) -> (String, usize, usize) {
    use gix::diff::blob::{Algorithm, Diff, InternedInput};
    let input = InternedInput::new(a, b);
    let mut d = Diff::compute(Algorithm::Histogram, &input);
    d.postprocess_lines(&input);
    let before: Vec<&str> = a.split_inclusive('\n').collect();
    let after: Vec<&str> = b.split_inclusive('\n').collect();
    const CTX: u32 = 3;
    let hunks: Vec<_> = d.hunks().collect();
    let mut out = String::new();
    let (mut adds, mut dels) = (0, 0);
    let mut i = 0;
    while i < hunks.len() {
        // Group hunks whose context overlaps.
        let mut j = i;
        while j + 1 < hunks.len() && hunks[j + 1].before.start <= hunks[j].before.end + 2 * CTX {
            j += 1;
        }
        let first = &hunks[i];
        let last = &hunks[j];
        let b_start = first.before.start.saturating_sub(CTX);
        let a_start = first
            .after
            .start
            .saturating_sub(first.before.start - b_start);
        let b_end = (last.before.end + CTX).min(before.len() as u32);
        let a_end = (last.after.end + (b_end - last.before.end)).min(after.len() as u32);
        let fmt_range = |start: u32, end: u32| {
            let len = end - start;
            let s = if len == 0 { start } else { start + 1 };
            if len == 1 {
                format!("{s}")
            } else {
                format!("{s},{len}")
            }
        };
        out.push_str(&format!(
            "@@ -{} +{} @@\n",
            fmt_range(b_start, b_end),
            fmt_range(a_start, a_end)
        ));
        let mut push = |prefix: char, line: &str| {
            out.push(prefix);
            out.push_str(line);
            if !line.ends_with('\n') {
                out.push_str("\n\\ No newline at end of file\n");
            }
        };
        let mut bpos = b_start;
        for h in &hunks[i..=j] {
            for k in bpos..h.before.start {
                push(' ', before[k as usize]);
            }
            for k in h.before.clone() {
                push('-', before[k as usize]);
                dels += 1;
            }
            for k in h.after.clone() {
                push('+', after[k as usize]);
                adds += 1;
            }
            bpos = h.before.end;
        }
        for k in bpos..b_end {
            push(' ', before[k as usize]);
        }
        i = j + 1;
    }
    (out, adds, dels)
}

#[cfg(test)]
mod tests {
    use super::unified;

    #[test]
    fn unified_hunks() {
        let a = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n";
        let b = "1\n2\n3\n4\nfive\n6\n7\n8\n9\n10\n11\n";
        let (d, adds, dels) = unified(a, b);
        assert_eq!(adds, 2);
        assert_eq!(dels, 1);
        assert_eq!(
            d,
            "@@ -2,9 +2,10 @@\n 2\n 3\n 4\n-5\n+five\n 6\n 7\n 8\n 9\n 10\n+11\n"
        );
        let (d, _, _) = unified("", "a\n");
        assert_eq!(d, "@@ -0,0 +1 @@\n+a\n");
        let (d, _, _) = unified("a", "b");
        assert_eq!(
            d,
            "@@ -1 +1 @@\n-a\n\\ No newline at end of file\n+b\n\\ No newline at end of file\n"
        );
    }
}
