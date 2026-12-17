import { groupUrl } from './paths';
import { session } from './session';

export const ACCESS = { NONE: 0, GUEST: 10, REPORTER: 20, DEVELOPER: 30, MAINTAINER: 40, OWNER: 50 };
export const ACCESS_NAMES = { 0: 'No one', 10: 'Guest', 20: 'Reporter', 30: 'Developer', 40: 'Maintainer', 50: 'Owner' };
export const MEMBER_LEVELS = [10, 20, 30, 40].map((v) => ({ value: v, text: ACCESS_NAMES[v] }));

// Access level of the current user in a project (spec §9); instance admins act as Owner.
export function accessLevel(project) {
  if (!session.user) return 0;
  if (session.user.is_admin) return ACCESS.OWNER;
  const p = project?.permissions || {};
  return Math.max(p.project_access?.access_level || 0, p.group_access?.access_level || 0);
}

// Any signed-in user can open issues and comment on projects they can see (Guest rights).
export const canParticipate = (project) =>
  Boolean(session.user) && (accessLevel(project) >= ACCESS.GUEST || project.visibility !== 'private');

// Encodes each path segment but keeps the slashes (for SPA URLs).
export const encSegments = (s) => String(s).split('/').map(encodeURIComponent).join('/');

export const projectUrl = (project, suffix = '') => `/${project.path_with_namespace}${suffix}`;
export const projectApi = (project, suffix = '') => `/projects/${project.id}${suffix}`;
export const groupApi = (group, suffix = '') => `/groups/${group.id}${suffix}`;

// The current user's role in a group (`access_level` from /-/namespaces/resolve); admins act as Owner.
export function groupLevel(group) {
  if (!session.user) return 0;
  if (session.user.is_admin) return ACCESS.OWNER;
  return group?.access_level || 0;
}

// Pages shared by projects and groups (issue lists, labels, milestones, members, CI/CD) get either a
// `project` or a `group` prop: their API base, page URL and the user's role.
export const scopeOf = ({ project, group }) =>
  group
    ? { api: (s = '') => groupApi(group, s), url: (s = '') => groupUrl(group, s), level: groupLevel(group) }
    : { api: (s = '') => projectApi(project, s), url: (s = '') => projectUrl(project, s), level: accessLevel(project) };
export const fileApi = (project, path, suffix = '') =>
  projectApi(project, `/repository/files/${encodeURIComponent(path)}${suffix}`);

export function refUrl(project, kind, ref, path) {
  return projectUrl(project, `/-/${kind}/${encSegments(ref)}${path ? `/${encSegments(path)}` : ''}`);
}

export const archiveUrl = (project, ref, format = 'zip') =>
  `/api/v4/projects/${project.id}/repository/archive.${format}?sha=${encodeURIComponent(ref)}`;

export const cloneUrl = (project) => `${session.externalUrl}/${project.path_with_namespace}.git`;

// Turns an absolute URL of this instance into an SPA path.
export function localPath(url) {
  if (!url) return '/';
  try {
    const u = new URL(url, window.location.origin);
    return `${u.pathname}${u.search}${u.hash}`;
  } catch {
    return '/';
  }
}

// Only same-site relative paths are accepted as post-login redirects.
export const safeRedirect = (r) => (typeof r === 'string' && /^\/(?![/\\])\S*$/.test(r) ? r : '/');

// Error codes of the server's redirects (auth/routes.rs). Only these texts are shown: the link that
// opens the page can carry anything.
const SIGN_IN_ERRORS = {
  expired: 'The sign-in expired or was started in another browser. Try again.',
  provider: 'Signing in with that provider failed. Try again, or ask an administrator.',
  linked: 'This identity is already linked to another account.',
  no_account: 'No account is linked to this identity.',
  blocked: 'Your account is blocked.',
};
export const signInError = (code) => (code ? (Object.hasOwn(SIGN_IN_ERRORS, code) && SIGN_IN_ERRORS[code]) || 'Sign in failed. Try again.' : '');

const rtf = new Intl.RelativeTimeFormat('en', { numeric: 'auto' });
const UNITS = [
  ['year', 31536000],
  ['month', 2592000],
  ['week', 604800],
  ['day', 86400],
  ['hour', 3600],
  ['minute', 60],
];
export function timeAgo(date) {
  if (!date) return '';
  const secs = (new Date(date).getTime() - Date.now()) / 1000;
  for (const [unit, s] of UNITS) {
    if (Math.abs(secs) >= s) return rtf.format(Math.round(secs / s), unit);
  }
  return 'just now';
}

export const formatDate = (date) => (date ? new Date(date).toLocaleString('en') : '');
export const formatDay = (date) =>
  date ? new Date(date).toLocaleDateString('en', { year: 'numeric', month: 'short', day: 'numeric' }) : '';

export function formatDuration(seconds) {
  if (seconds === null || seconds === undefined) return '';
  const s = Math.round(seconds);
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const parts = [];
  if (h) parts.push(`${h}h`);
  if (m) parts.push(`${m}m`);
  parts.push(`${s % 60}s`);
  return parts.join(' ');
}

export function formatSize(bytes) {
  if (bytes === null || bytes === undefined) return '';
  const units = ['B', 'KiB', 'MiB', 'GiB'];
  let v = bytes;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i += 1;
  }
  return `${i ? v.toFixed(1) : v} ${units[i]}`;
}

const VISIBILITY = {
  public: { icon: 'earth', text: 'Public' },
  internal: { icon: 'shield', text: 'Internal' },
  private: { icon: 'lock', text: 'Private' },
};
// Icon and label of a project's, group's or snippet's visibility.
export const visibilityOf = (x) => VISIBILITY[x.visibility] || VISIBILITY.private;
export const VISIBILITY_LEVELS = ['private', 'internal', 'public'];

export const slugify = (s) =>
  s
    .toLowerCase()
    .trim()
    .replace(/[^a-z0-9_.-]+/g, '-')
    .replace(/^[-.]+|[-.]+$/g, '');

// CI statuses → badge variant and @gitlab/svgs icon.
const STATUS = {
  success: ['success', 'status_success', 'passed'],
  failed: ['danger', 'status_failed', 'failed'],
  running: ['info', 'status_running', 'running'],
  pending: ['warning', 'status_pending', 'pending'],
  created: ['neutral', 'status_created', 'created'],
  canceled: ['neutral', 'status_canceled', 'canceled'],
  canceling: ['neutral', 'status_canceled', 'canceling'],
  skipped: ['neutral', 'status_skipped', 'skipped'],
  manual: ['neutral', 'status_manual', 'manual'],
  scheduled: ['info', 'status_scheduled', 'scheduled'],
  preparing: ['warning', 'status_preparing', 'preparing'],
  waiting_for_resource: ['warning', 'status_pending', 'waiting'],
};
export function ciStatus(status) {
  const [variant, icon, text] = STATUS[status] || ['neutral', 'status_notfound', status || 'unknown'];
  return { variant, icon, text };
}
export const ACTIVE_STATUSES = ['created', 'pending', 'running', 'preparing', 'waiting_for_resource', 'canceling'];
export const isActive = (status) => ACTIVE_STATUSES.includes(status);
const SOURCES = { merge_request_event: 'merge request', parent_pipeline: 'child pipeline', pipeline: 'multi-project' };
export const pipelineSource = (source) => SOURCES[source] || source;

export function download(filename, text) {
  const url = URL.createObjectURL(new Blob([text], { type: 'text/plain' }));
  const a = document.createElement('a');
  a.href = url;
  a.download = filename;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

// Copy of a plain object with null/undefined/'' removed (for optional query or body fields).
export const compact = (o) =>
  Object.fromEntries(Object.entries(o).filter(([, v]) => v !== undefined && v !== null && v !== ''));

export const base64Bytes = (b64) => Uint8Array.from(atob(b64 || ''), (c) => c.charCodeAt(0));
export const isBinary = (bytes) => bytes.subarray(0, 8000).includes(0);
export const utf8 = (bytes) => new TextDecoder().decode(bytes);
// Spec §13 default of limits.max_blob_render_size: bigger files are download-only.
export const MAX_RENDER = 1024 * 1024;
const IMAGE_TYPES = { png: 'image/png', jpg: 'image/jpeg', jpeg: 'image/jpeg', gif: 'image/gif', webp: 'image/webp', bmp: 'image/bmp', ico: 'image/x-icon', avif: 'image/avif', svg: 'image/svg+xml' };
export const imageType = (path) => IMAGE_TYPES[path.split('.').pop().toLowerCase()] || null;
export const isMarkdown = (path) => /\.(md|markdown|mdown|mkd)$/i.test(path);

// Avatar URLs come back absolute with the instance's external URL; images are served by this
// same server, so use the path (the CSP only allows same-origin images). Others: no image.
export function avatarSrc(url) {
  if (!url) return null;
  try {
    const u = new URL(url, window.location.href);
    const ext = new URL(session.externalUrl);
    if (u.origin === window.location.origin || u.origin === ext.origin) return `${u.pathname}${u.search}`;
  } catch {
    // malformed URL
  }
  return null;
}

// True while the user types in a field: single-key shortcuts must not fire.
export const typing = (el) => Boolean(el) && (el.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(el.tagName));

// Per-browser UI state (sidebar, file tree) in localStorage; losing it is harmless.
export function readLocal(key, fallback) {
  try {
    const v = JSON.parse(localStorage.getItem(key));
    return v === null ? fallback : v;
  } catch {
    return fallback;
  }
}
export function writeLocal(key, v) {
  try {
    localStorage.setItem(key, JSON.stringify(v));
  } catch {
    // per-browser convenience only
  }
}
