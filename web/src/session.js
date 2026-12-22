import { reactive } from 'vue';
import { setAppearance } from './theme';

// Current user and CSRF token, from GET /-/session (refetched after login/logout).
export const session = reactive({
  loaded: false,
  error: '',
  user: null,
  csrf: '',
  mfaPending: false,
  mfaMethods: [],
  registrationOpen: false,
  oidcProviders: [],
  externalUrl: window.location.origin,
  version: '',
  mcpEnabled: false,
});

// What localStorage keeps of a user (drafts, recent searches, files viewed) belongs to them: the keys
// carry the user's id, another user signing in on this browser removes it, and so does signing out.
export const DRAFTS = 'gitrs-draft:';
export const RECENT = 'gitrs:recent:';
export const VIEWED = 'gitrs-viewed:';
export const privateKey = (prefix, key) => `${prefix}u${session.user ? session.user.id : 0}:${key}`;

export function dropPrivate(keepUser = null) {
  try {
    for (const key of Object.keys(localStorage)) {
      const prefix = [DRAFTS, RECENT, VIEWED].find((p) => key.startsWith(p));
      if (prefix && !(keepUser && key.startsWith(`${prefix}u${keepUser.id}:`))) localStorage.removeItem(key);
    }
  } catch {
    // storage disabled
  }
}

export async function loadSession() {
  const res = await fetch('/-/session', { credentials: 'same-origin', headers: { Accept: 'application/json' } });
  if (!res.ok) throw new Error(`${res.status} ${res.statusText}`);
  const s = await res.json();
  Object.assign(session, {
    loaded: true,
    error: '',
    user: s.user || null,
    csrf: s.csrf_token || '',
    mfaPending: Boolean(s.mfa_pending),
    mfaMethods: s.mfa_methods || [],
    registrationOpen: Boolean(s.registration_open),
    oidcProviders: s.oidc_providers || [],
    externalUrl: (s.external_url || window.location.origin).replace(/\/+$/, ''),
    version: s.version || '',
    mcpEnabled: Boolean(s.mcp_enabled),
  });
  // Signed-in users carry their appearance; anonymous visitors keep this browser's last choice.
  if (s.user) {
    setAppearance(s.user);
    dropPrivate(s.user);
  }
  return session;
}

// Header counters: pending todos, open issues assigned to me, open MRs assigned to me / to review.
export const counts = reactive({ todos: 0, issues: 0, mrsAssigned: 0, mrsReview: 0 });
let todosAt = 0;
const total = async (url) => {
  const res = await fetch(url, { credentials: 'same-origin' });
  return res.ok ? Number(res.headers.get('X-Total')) || 0 : undefined;
};
export async function refreshTodoCount(force = false) {
  if (!session.user || (!force && Date.now() - todosAt < 30000)) return;
  todosAt = Date.now();
  const me = encodeURIComponent(session.user.username);
  const mr = '/api/v4/merge_requests?state=opened&per_page=1';
  const set = (key) => (v) => {
    if (v !== undefined) counts[key] = v;
  };
  // Header badges only: failures keep the previous values.
  await Promise.all([
    total('/api/v4/todos?state=pending&per_page=1').then(set('todos')),
    // The global MR list defaults to scope=created_by_me, hence the explicit scopes.
    total(`${mr}&scope=assigned_to_me`).then(set('mrsAssigned')),
    total(`${mr}&scope=all&reviewer_username=${me}`).then(set('mrsReview')),
    fetch('/api/v4/issues_statistics?scope=assigned_to_me', { credentials: 'same-origin' })
      .then((r) => (r.ok ? r.json() : undefined))
      .then((s) => s && set('issues')(s.statistics.counts.opened)),
  ]).catch(() => {});
}
