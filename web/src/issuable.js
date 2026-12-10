// Pure helpers of the issue / MR pages; no imports, so `npm test` loads them in Node.

// The reaction picker's frequent row (GitLab's names), with glyphs for before /-/emojis has loaded.
export const FREQUENT_EMOJIS = [
  { name: 'thumbsup', emoji: '👍' },
  { name: 'thumbsdown', emoji: '👎' },
  { name: 'laughing', emoji: '😆' },
  { name: 'tada', emoji: '🎉' },
  { name: 'confused', emoji: '😕' },
  { name: 'heart', emoji: '❤️' },
  { name: 'rocket', emoji: '🚀' },
  { name: 'eyes', emoji: '👀' },
];

// Awards grouped by name in first-seen order: {name, count, users (names), mine (own award id or null)}.
export function groupAwards(awards, userId) {
  const groups = new Map();
  for (const a of awards) {
    const g = groups.get(a.name) || { name: a.name, count: 0, users: [], mine: null };
    g.count += 1;
    if (a.user) g.users.push(a.user.name || a.user.username);
    if (a.user && a.user.id === userId) g.mine = a.id;
    groups.set(a.name, g);
  }
  return [...groups.values()];
}

// Issue references for "Linked items": `#12`, `group/project#12` (any depth of subgroups) or an issue URL,
// separated by spaces or commas. Returns [{project, iid}] with `project` = path (or `here` for `#12`), or
// null if any is invalid.
export function parseIssueRefs(input, here) {
  const out = [];
  for (const tok of input.split(/[\s,]+/).filter(Boolean)) {
    const m = /^((?:[\w.-]+\/)+[\w.-]+)?#(\d+)$/.exec(tok) || /^(?:https?:\/\/[^/]+)?\/((?:[\w.-]+\/)+[\w.-]+)\/-\/issues\/(\d+)\/?(?:[?#].*)?$/.exec(tok);
    if (!m) return null;
    out.push({ project: m[1] || here, iid: Number(m[2]) });
  }
  return out;
}

// "Create merge request" branch name: `<iid>-<title-slug>` (git-safe, accents dropped, at most 100 chars).
export function branchName(iid, title) {
  const slug = String(title || '')
    .normalize('NFD')
    .replace(/[̀-ͯ]/g, '')
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+/, '')
    .slice(0, 100 - String(iid).length - 1)
    .replace(/-+$/, '');
  return slug ? `${iid}-${slug}` : String(iid);
}

// Issue activity: `filter` all | comments | history (system notes), `sort` asc | desc (by thread start).
export function activityView(discussions, { filter = 'all', sort = 'asc' } = {}) {
  const shown = discussions.filter((d) => {
    const system = Boolean(d.notes[0] && d.notes[0].system);
    return filter === 'all' || (filter === 'history') === system;
  });
  return sort === 'desc' ? shown.reverse() : shown;
}
