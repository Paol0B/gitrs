import { reactive, set } from 'vue';
import { api } from './api';
import { session } from './session';

// Statuses by user id (GET /users/:id/status), fetched once per user per page load; null if unreadable.
// Nested so that reading `state.byId` makes renders depend on keys added later with set().
const state = reactive({ byId: {} });
const requested = new Set();

export const statusOf = (id) => state.byId[id];

export function loadStatus(id) {
  // The endpoint needs a signed-in caller.
  if (!session.user || !id || requested.has(id)) return;
  requested.add(id);
  api.get(`/users/${id}/status`).then((s) => set(state.byId, id, s), () => set(state.byId, id, null));
}

export function setStatus(id, status) {
  requested.add(id);
  set(state.byId, id, status);
}
