import { session } from './session';

export class ApiError extends Error {
  constructor(status, message, body) {
    super(message);
    this.status = status;
    this.body = body;
  }
}

let unauthorizedHandler = null;
export function onUnauthorized(fn) {
  unauthorizedHandler = fn;
}

// Asks the user to prove who they are again; resolves true when they did (see reauth.js).
let reauthHandler = null;
export function onReauth(fn) {
  reauthHandler = fn;
}

// GitLab errors: {message: "..."} or {message: {field: ["err"]}} or {error: "..."}.
function errorText(body) {
  const m = body?.message ?? body?.error;
  if (!m) return '';
  if (typeof m === 'string') return m;
  if (Array.isArray(m)) return m.join(', ');
  return Object.entries(m)
    .map(([k, v]) => `${k} ${[].concat(v).join(', ')}`)
    .join('; ');
}

export function apiUrl(path, query) {
  const base = path.startsWith('/-/') ? path : `/api/v4${path}`;
  const qs = new URLSearchParams();
  for (const [k, v] of Object.entries(query || {})) {
    if (v !== undefined && v !== null && v !== '') qs.append(k, v);
  }
  const s = qs.toString();
  return s ? `${base}?${s}` : base;
}

// Paths starting with /-/ go to internal endpoints, everything else to /api/v4.
export async function request(method, path, { query, body, raw = false, again = false } = {}) {
  const headers = { Accept: 'application/json' };
  if (method !== 'GET') headers['X-CSRF-Token'] = session.csrf;
  let payload;
  if (body instanceof FormData) payload = body;
  else if (body !== undefined && body !== null) {
    headers['Content-Type'] = 'application/json';
    payload = JSON.stringify(body);
  }
  const res = await fetch(apiUrl(path, query), { method, headers, body: payload, credentials: 'same-origin' });
  if (!res.ok) {
    let data = null;
    try {
      data = await res.json();
    } catch {
      // non-JSON error body
    }
    // Changing credentials needs a recent sign-in: confirm it, then repeat the request once.
    if (data?.error === 'reauth_required' && !again && reauthHandler && (await reauthHandler())) {
      return request(method, path, { query, body, raw, again: true });
    }
    // A 401 of these is about the proof given, not about the session.
    const proof = path.startsWith('/-/auth/') || path === '/-/profile/reauth';
    if (res.status === 401 && !proof && unauthorizedHandler) unauthorizedHandler(method);
    throw new ApiError(res.status, errorText(data) || `${res.status} ${res.statusText}`, data);
  }
  if (raw) return res;
  const text = await res.text();
  return text ? JSON.parse(text) : null;
}

const int = (v) => (v === null || v === '' ? null : Number(v));

// GitLab pagination headers; commits have no X-Total, only X-Next-Page.
export function pageInfo(headers) {
  return {
    page: int(headers.get('X-Page')) || 1,
    perPage: int(headers.get('X-Per-Page')) || 20,
    total: int(headers.get('X-Total')),
    totalPages: int(headers.get('X-Total-Pages')),
    nextPage: int(headers.get('X-Next-Page')),
    prevPage: int(headers.get('X-Prev-Page')),
  };
}

// XHR instead of fetch: only XHR reports upload progress, as onProgress(loaded, total).
function upload(path, form, onProgress) {
  return new Promise((resolve, reject) => {
    const xhr = new XMLHttpRequest();
    xhr.open('POST', apiUrl(path));
    xhr.setRequestHeader('Accept', 'application/json');
    xhr.setRequestHeader('X-CSRF-Token', session.csrf);
    if (onProgress) xhr.upload.onprogress = (e) => onProgress(e.loaded, e.total);
    xhr.onload = () => {
      let data = null;
      try {
        data = JSON.parse(xhr.responseText);
      } catch {
        // non-JSON body
      }
      if (xhr.status >= 200 && xhr.status < 300) return resolve(data);
      if (xhr.status === 401 && unauthorizedHandler) unauthorizedHandler('POST');
      return reject(new ApiError(xhr.status, errorText(data) || `${xhr.status} ${xhr.statusText}`, data));
    };
    xhr.onerror = () => reject(new ApiError(0, 'Network error', null));
    xhr.send(form);
  });
}

export const api = {
  upload,
  get: (path, query) => request('GET', path, { query }),
  post: (path, body, query) => request('POST', path, { body, query }),
  put: (path, body, query) => request('PUT', path, { body, query }),
  patch: (path, body, query) => request('PATCH', path, { body, query }),
  del: (path, query) => request('DELETE', path, { query }),
  async text(path, query) {
    return (await request('GET', path, { query, raw: true })).text();
  },
  async page(path, query) {
    const res = await request('GET', path, { query, raw: true });
    const text = await res.text();
    return { items: text ? JSON.parse(text) : [], ...pageInfo(res.headers) };
  },
  // Follows X-Next-Page; `max` caps the number of items fetched.
  async all(path, query = {}, max = 1000) {
    let items = [];
    let page = 1;
    while (page && items.length < max) {
      const r = await api.page(path, { ...query, per_page: 100, page });
      items = items.concat(r.items);
      page = r.nextPage;
    }
    return items;
  },
};
