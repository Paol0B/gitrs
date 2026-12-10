// Pure text helpers of the markdown editor (toolbar, autocomplete); no imports, so `npm test` loads them in Node.

// What may follow each trigger character while the popup stays open.
const QUERY = {
  '@': /^[\w.-]*$/,
  '#': /^[\w.-]*$/,
  '!': /^[\w.-]*$/,
  '~': /^[^\s~]*$/,
  '%': /^[^\s%]*$/,
  ':': /^[\w+-]+$/, // at least one character, so a plain colon opens nothing
};

// Autocomplete trigger ending at the caret: {char, query, start} (start = index of the trigger character)
// or null. `/` counts only at the start of a line; the others at the start or after a space or "(".
export function findTrigger(text, caret) {
  const before = text.slice(0, caret);
  const cmd = /(?:^|\n)\/(\w*)$/.exec(before);
  if (cmd) return { char: '/', query: cmd[1], start: caret - cmd[1].length - 1 };
  const m = /(?:^|[\s(])([@#!~%:])(\S*)$/.exec(before);
  if (!m || !QUERY[m[1]].test(m[2])) return null;
  return { char: m[1], query: m[2], start: caret - m[2].length - 1 };
}

// Replaces the trigger and its query with `replacement` plus a space; returns the new text and caret.
export function applyCompletion(text, trigger, caret, replacement) {
  const head = `${text.slice(0, trigger.start)}${replacement} `;
  return { text: head + text.slice(caret), caret: head.length };
}

// `~label` / `%milestone` reference, quoted when the name has spaces.
export const refText = (char, name) => (/\s/.test(name) ? `${char}"${name}"` : `${char}${name}`);

const WRAP = { bold: '**', italic: '_', code: '`' };
const PREFIX = { list: '- ', task: '- [ ] ', quote: '> ' };
const TABLE = '| header | header |\n| ------ | ------ |\n|        |        |\n';

// Toolbar action on the textarea selection [start, end): {text, start, end} with the new selection.
export function formatText(text, start, end, action) {
  const sel = text.slice(start, end);
  if (action === 'code' && sel.includes('\n')) {
    const block = `\`\`\`\n${sel}\n\`\`\``;
    return { text: text.slice(0, start) + block + text.slice(end), start: start + 4, end: start + 4 + sel.length };
  }
  if (WRAP[action]) {
    const m = WRAP[action];
    // Already wrapped: unwrap (the toolbar toggles).
    if (text.slice(start - m.length, start) === m && text.slice(end, end + m.length) === m) {
      return { text: text.slice(0, start - m.length) + sel + text.slice(end + m.length), start: start - m.length, end: end - m.length };
    }
    return { text: `${text.slice(0, start)}${m}${sel}${m}${text.slice(end)}`, start: start + m.length, end: end + m.length };
  }
  if (action === 'link') {
    const label = sel || 'text';
    const out = `${text.slice(0, start)}[${label}](url)`;
    return { text: out + text.slice(end), start: out.length - 4, end: out.length - 1 };
  }
  if (PREFIX[action]) {
    const from = text.lastIndexOf('\n', start - 1) + 1;
    const lines = text.slice(from, end).split('\n').map((l) => PREFIX[action] + l).join('\n');
    return { text: text.slice(0, from) + lines + text.slice(end), start: from, end: from + lines.length };
  }
  if (action === 'table') {
    const lead = start === 0 || text[start - 1] === '\n' ? '' : '\n\n';
    const out = text.slice(0, start) + lead + TABLE;
    return { text: out + text.slice(end), start: out.length, end: out.length };
  }
  return { text, start, end };
}

// Quick actions (E1.9) as "name hint"; `kind` is issues | merge_requests.
const COMMON = [
  'assign @user', 'unassign @user', 'reassign @user', 'label ~label', 'unlabel ~label', 'relabel ~label',
  'milestone %milestone', 'remove_milestone', 'close', 'reopen', 'title <title>', 'due <date>', 'remove_due_date',
  'todo', 'done', 'lock', 'unlock', 'react :emoji:',
];
const ONLY = {
  issues: ['relate #issue', 'unrelate #issue', 'blocks #issue', 'blocked_by #issue', 'duplicate #issue'],
  merge_requests: ['draft', 'ready', 'assign_reviewer @user', 'unassign_reviewer @user', 'approve', 'unapprove', 'target_branch <branch>'],
};
export function quickActions(kind, query = '') {
  return [...COMMON, ...(ONLY[kind] || [])]
    .map((s) => {
      const [name, hint = ''] = s.split(' ');
      return { name, hint };
    })
    .filter((a) => a.name.startsWith(query));
}

// Emoji whose shortcode (name or alias) matches `term`: prefix matches first, then substrings.
// Each result carries the matching shortcode, so searching "thumb" yields "thumbsup", not "+1".
export function searchEmojis(list, term, limit = 20) {
  const t = term.toLowerCase();
  const prefix = [];
  const inner = [];
  for (const e of list) {
    const names = [e.name, ...(e.aliases || [])];
    const p = names.find((n) => n.startsWith(t));
    if (p) prefix.push({ name: p, emoji: e.emoji });
    else if (inner.length < limit) {
      const s = names.find((n) => n.includes(t));
      if (s) inner.push({ name: s, emoji: e.emoji });
    }
    if (prefix.length >= limit) break;
  }
  return [...prefix, ...inner].slice(0, limit);
}
