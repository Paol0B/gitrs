// Issue and merge request list filters (spec E1.11): GlFilteredSearch tokens <-> URL query. The URL
// uses the API parameter names, so URL -> API is the identity and links like ?labels=bug keep working.
// Pure module (no imports): it is checked by scripts/selftest.mjs under Node.

export const TERM = 'filtered-search-term';

export const TOKEN_TITLES = {
  author: 'Author',
  assignee: 'Assignee',
  reviewer: 'Reviewer',
  label: 'Label',
  milestone: 'Milestone',
  reaction: 'My reaction',
};

const KEYS = {
  author: 'author_username',
  assignee: 'assignee_username',
  reviewer: 'reviewer_username',
  label: 'labels',
  milestone: 'milestone',
  reaction: 'my_reaction_emoji',
};
// Comma-separated lists: every value must match for "=", none of them for "!=".
const MULTI = ['assignee', 'label'];
// Values the API takes under another parameter (assignee_username has no None/Any).
const SPECIAL = {
  assignee: { key: 'assignee_id', values: ['None', 'Any'] },
  milestone: { key: 'milestone_id', values: ['Upcoming', 'Started'] },
};
const NONE_ANY = ['None', 'Any'];

export const FILTER_KEYS = [...Object.values(KEYS), 'assignee_id', 'milestone_id']
  .flatMap((k) => [k, `not[${k}]`])
  .concat('search');

const unquote = (s) => String(s ?? '').trim().replace(/^(["'])(.*)\1$/, '$2');
const isTerm = (t) => typeof t === 'string' || t.type === TERM;
const termText = (t) => (typeof t === 'string' ? t : t.value?.data || '');

export function tokensToQuery(tokens) {
  const q = {};
  for (const t of tokens) {
    if (isTerm(t)) continue;
    const data = unquote(t.value?.data);
    const op = t.value?.operator;
    if (!data || !op || !KEYS[t.type]) continue;
    const special = SPECIAL[t.type];
    const base = special && special.values.includes(data) ? special.key : KEYS[t.type];
    const key = op === '!=' ? `not[${base}]` : base;
    const prev = q[key];
    // None/Any replace a list instead of joining it: the API only looks at the first value then.
    const join = MULTI.includes(t.type) && base === KEYS[t.type] && prev && !NONE_ANY.includes(prev) && !NONE_ANY.includes(data);
    q[key] = join ? `${prev},${data}` : data;
  }
  const search = tokens.filter(isTerm).map(termText).map((s) => s.trim()).filter(Boolean).join(' ');
  if (search) q.search = search;
  return q;
}

export function queryToTokens(query) {
  const tokens = [];
  const push = (type, operator, v) => {
    const values = MULTI.includes(type) ? String(v).split(',') : [String(v)];
    values.map((s) => s.trim()).filter(Boolean).forEach((data) => tokens.push({ type, value: { operator, data } }));
  };
  for (const [type, base] of Object.entries(KEYS)) {
    for (const key of [base, SPECIAL[type]?.key].filter(Boolean)) {
      if (query[key]) push(type, '=', query[key]);
      if (query[`not[${key}]`]) push(type, '!=', query[`not[${key}]`]);
    }
  }
  if (query.search) tokens.push(String(query.search));
  return tokens;
}

// The filter part of a route query (no state, sort or page).
export function filterQuery(query) {
  return Object.fromEntries(FILTER_KEYS.filter((k) => query[k]).map((k) => [k, String(query[k])]));
}

export function sameFilters(a, b) {
  const key = (q) => JSON.stringify(Object.entries(filterQuery(q)).sort());
  return key(a) === key(b);
}

// Complete tokens only (operator and value set), free text merged into one trailing string.
export function normalizeTokens(tokens) {
  const out = tokens
    .filter((t) => !isTerm(t) && t.value?.operator && unquote(t.value.data))
    .map((t) => ({ type: t.type, value: { operator: t.value.operator, data: t.value.data } }));
  const text = tokens.filter(isTerm).map(termText).map((s) => s.trim()).filter(Boolean).join(' ');
  return text ? [...out, text] : out;
}

// "Author = root Label != bug some text" (recent searches).
export const describeTokens = (tokens) =>
  [].concat(tokens).map((t) => (typeof t === 'string' ? t : `${TOKEN_TITLES[t.type] || t.type} ${t.value.operator} ${unquote(t.value.data)}`)).join(' ');

// Orderings that read naturally ascending (the API's own default when `sort` is absent).
const ASC_SORTS = ['priority', 'label_priority', 'milestone_due', 'due_date', 'relative_position', 'title'];
export const sortDirection = (orderBy, sort) => sort || (ASC_SORTS.includes(orderBy) ? 'asc' : 'desc');
