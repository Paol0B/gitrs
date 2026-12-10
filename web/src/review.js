// Pure helpers of the merge request review features (SPEC-EVOLUTIVA §8): suggestions, viewed files,
// conflict resolution, approval rules and reviewer states. No imports, so `npm test` loads it in Node.

// ---- Suggestions (E3.1) ----

const FENCE = '```';

// Text the "Insert suggestion" button puts at the caret: a block replacing the commented line with
// itself, on a line of its own.
export const suggestionInsert = (before, line) =>
  `${before && !before.endsWith('\n') ? '\n' : ''}${FENCE}suggestion:-0+0\n${line}\n${FENCE}\n`;

// A comment split as the server parses it: [{text} | {suggestion: n}], n = the block's order (the
// index in note.suggestions). An unclosed block stays text; blank text parts are dropped.
export function splitSuggestions(body) {
  const parts = [];
  let text = [];
  let block = null;
  let n = 0;
  for (const line of (body || '').split('\n')) {
    if (block === null) {
      if (line.trim().startsWith(`${FENCE}suggestion`)) block = [line];
      else text.push(line);
    } else if (line.trim() === FENCE) {
      parts.push({ text: text.join('\n') }, { suggestion: n });
      n += 1;
      text = [];
      block = null;
    } else block.push(line);
  }
  if (block) text.push(...block);
  parts.push({ text: text.join('\n') });
  return parts.filter((p) => p.text === undefined || p.text.trim());
}

const lines = (t) => (t ? t.replace(/\n$/, '').split('\n') : []);

// A suggestion as a unified diff (from_content → to_content) for DiffFile.
export function suggestionDiff(s) {
  const a = lines(s.from_content);
  const b = lines(s.to_content);
  return [`@@ -${s.from_line},${a.length} +${s.from_line},${b.length} @@`, ...a.map((l) => `-${l}`), ...b.map((l) => `+${l}`)].join('\n');
}

// Why a suggestion cannot be applied ('' when it can).
export function suggestionBlocker(s, { open, canApply }) {
  if (s.applied) return 'This suggestion has already been applied.';
  if (!open) return 'Suggestions can only be applied while the merge request is open.';
  if (!canApply) return 'Only users who can push to the source branch can apply suggestions.';
  if (!s.appliable) return 'The lines changed since this suggestion was made.';
  return '';
}

// ---- Viewed files (E3.2) ----

export const viewedStorageKey = (projectId, iid) => `gitrs-viewed:${projectId}:${iid}`;

// A file's identity for "Viewed": its blob id when the diff has one, else path at the head commit
// (then any push to the MR resets it).
export const viewedFileKey = (file, headSha) => file.new_blob_id || `${file.new_path}@${headSha}`;

// The viewed keys after (un)marking `key`, keeping only keys of the current files so entries of
// older versions do not pile up.
export function setViewed(viewed, key, on, current) {
  const set = new Set(viewed.filter((k) => current.includes(k) && k !== key));
  if (on) set.add(key);
  return [...set];
}

export const viewedCount = (current, viewed) => current.filter((k) => viewed.includes(k)).length;

// ---- Conflicts (E3.3) ----

// The file once every conflict section has a choice ('ours' | 'theirs', indexed like sections), else null.
export function resolveSections(sections, choices) {
  let out = '';
  for (const [i, s] of sections.entries()) {
    if (s.type === 'text') out += s.text;
    else if (choices[i] === 'ours' || choices[i] === 'theirs') out += s[choices[i]];
    else return null;
  }
  return out;
}

// Markers the server refuses in a resolved file.
export const hasConflictMarkers = (text) => /^(<{7}|>{7}) /m.test(text);

// ---- Approvals and reviewers (E3.2, E3.4) ----

// The CODEOWNERS section of the lines before any [Section] header.
export const DEFAULT_OWNERS_SECTION = 'codeowners';

// A rule of GET MR/approval_state as the merge widget lists it (code owner rules have no id).
export function ruleSummary(rule) {
  const got = (rule.approved_by || []).length;
  const need = rule.approvals_required || 0;
  const section = rule.section || rule.name;
  return {
    key: `${rule.rule_type}:${section}`,
    name: rule.rule_type === 'code_owner' ? `Code owners${section === DEFAULT_OWNERS_SECTION ? '' : `: ${section}`}` : rule.name,
    progress: need ? `${Math.min(got, need)} of ${need}` : 'Optional',
    approved: Boolean(rule.approved),
  };
}

// Approvers and branches of a project rule (Settings), as text.
export const ruleApprovers = (rule) =>
  rule.rule_type === 'any_approver' ? 'Any eligible user' : (rule.users || []).map((u) => `@${u.username}`).join(', ') || 'None';
export const ruleBranches = (rule) => (rule.protected_branches || []).map((b) => b.name).join(', ') || 'All branches';

export const REVIEW_STATES = {
  unreviewed: { icon: 'dash-circle', label: 'Awaiting review', variant: 'subtle' },
  review_started: { icon: 'comment-dots', label: 'Review started', variant: 'info' },
  reviewed: { icon: 'comment-lines', label: 'Reviewed', variant: 'info' },
  requested_changes: { icon: 'error', label: 'Requested changes', variant: 'danger' },
  approved: { icon: 'check-circle', label: 'Approved', variant: 'success' },
};
export const reviewState = (state) => REVIEW_STATES[state] || REVIEW_STATES.unreviewed;

// ---- Cherry-pick / revert (E3.3) ----

// `base`, or `base-2`, `base-3`… when taken.
export function uniqueBranch(base, existing) {
  let name = base;
  for (let n = 2; existing.includes(name); n += 1) name = `${base}-${n}`;
  return name;
}
