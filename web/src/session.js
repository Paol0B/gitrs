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
  if (s.user) setAppearance(s.user);
  return session;
}

// Pending todo count shown in the header.
export const counts = reactive({ todos: 0 });
let todosAt = 0;
export async function refreshTodoCount(force = false) {
  if (!session.user || (!force && Date.now() - todosAt < 30000)) return;
  todosAt = Date.now();
  try {
    const res = await fetch('/api/v4/todos?state=pending&per_page=1', { credentials: 'same-origin' });
    if (res.ok) counts.todos = Number(res.headers.get('X-Total')) || 0;
  } catch {
    // header badge only
  }
}
