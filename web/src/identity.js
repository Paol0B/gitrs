// Identity helpers (E2.1 emails, E2.3 signatures, E2.4 status). Pure: imported by scripts/selftest.mjs.

// ---------- Commit and public email (E2.1) ----------
export const noreplyEmail = (username, host) => `${username}@users.noreply.${host}`;
export const confirmedEmails = (emails) => emails.filter((e) => e.confirmed_at);

// Values of `commit_email_id`: null = default (public email, else noreply), 0 = noreply, else a confirmed email id.
// `host` is the external URL's hostname (no port), as the server builds the noreply address.
export function commitEmailOptions(emails, { username, host, publicEmail }) {
  const noreply = noreplyEmail(username, host);
  return [
    { value: null, text: `Default: public email, else private (now ${publicEmail || noreply})` },
    { value: 0, text: `Use a private email - ${noreply}` },
    ...confirmedEmails(emails).map((e) => ({ value: e.id, text: e.email })),
  ];
}

// GET /user carries the resulting address (`commit_email`), not `commit_email_id`: map it back,
// ambiguous cases (same effect today) to the default.
export function commitEmailSelection(user, emails, host) {
  if (user.commit_email_id !== undefined) return user.commit_email_id;
  const addr = (user.commit_email || '').toLowerCase();
  const pub = (user.public_email || '').toLowerCase();
  if (!addr || addr === pub) return null;
  if (addr === noreplyEmail(user.username, host).toLowerCase()) return pub ? 0 : null;
  const e = confirmedEmails(emails).find((x) => x.email.toLowerCase() === addr);
  return e ? e.id : null;
}

// The public email can only be a confirmed address (or none); a stored one that no longer is stays listed.
export function publicEmailOptions(emails, current) {
  const opts = [{ value: '', text: 'Do not show on profile' }, ...confirmedEmails(emails).map((e) => ({ value: e.email, text: e.email }))];
  if (current && !opts.some((o) => o.value.toLowerCase() === current.toLowerCase())) opts.push({ value: current, text: `${current} (not confirmed)` });
  return opts;
}

// ---------- Commit signatures (E2.3) ----------
const SIGNATURE_TEXT = {
  verified: 'This commit was signed with a verified signature and the committer email is verified to belong to the same user.',
  same_user_different_email: 'This commit was signed with a verified signature, but the committer email is not verified to belong to the same user.',
  other_user: "This commit was signed with another user's key: the committer email belongs to a different user.",
  unknown_key: 'This commit was signed with a key that is not registered to any user.',
  unverified: 'This commit was signed, but the signature is invalid or could not be checked.',
};

export function signatureInfo(sig) {
  const ssh = sig.signature_type === 'SSH';
  const verified = sig.verification_status === 'verified';
  return {
    verified,
    label: verified ? 'Verified' : 'Unverified',
    variant: verified ? 'success' : 'neutral',
    type: ssh ? 'SSH signature' : 'GPG signature',
    keyLabel: ssh ? 'SSH key fingerprint' : 'GPG key ID',
    key: (ssh ? sig.key_fingerprint_sha256 : sig.gpg_key_subkey_id || sig.gpg_key_primary_keyid) || '',
    text: SIGNATURE_TEXT[sig.verification_status] || SIGNATURE_TEXT.unverified,
  };
}

// Query strings for GET /-/projects/:id/commit_signatures: repeated `shas[]`, at most 100 per call.
export function signatureQueries(shas) {
  const out = [];
  for (let i = 0; i < shas.length; i += 100) {
    const qs = new URLSearchParams();
    shas.slice(i, i + 100).forEach((s) => qs.append('shas[]', s));
    out.push(qs.toString());
  }
  return out;
}

// ---------- Status (E2.4) ----------
export const STATUS_MAX = 100;
// The server counts characters, not UTF-16 units: an emoji in the message counts once.
export const statusLength = (message) => [...(message || '').trim()].length;

export const CLEAR_STATUS_AFTER = [
  { value: '', text: 'Never', seconds: 0 },
  { value: '30_minutes', text: '30 minutes', seconds: 1800 },
  { value: '3_hours', text: '3 hours', seconds: 3 * 3600 },
  { value: '8_hours', text: '8 hours', seconds: 8 * 3600 },
  { value: '1_day', text: '1 day', seconds: 86400 },
  { value: '3_days', text: '3 days', seconds: 3 * 86400 },
  { value: '7_days', text: '7 days', seconds: 7 * 86400 },
  { value: '30_days', text: '30 days', seconds: 30 * 86400 },
];

// When a preset would clear the status (null: never, or keep the current expiry).
export function clearsAt(preset, now = new Date()) {
  const p = CLEAR_STATUS_AFTER.find((x) => x.value === preset);
  return p && p.seconds ? new Date(now.getTime() + p.seconds * 1000) : null;
}

// Request that saves the status form. `clearAfter`: a preset, '' (never) or 'keep' (current expiry).
// PUT replaces everything (an omitted expiry means never); PATCH leaves the omitted expiry as it is.
export function statusRequest({ emoji, message, busy, clearAfter }) {
  const body = { emoji: emoji || '', message: (message || '').trim(), availability: busy ? 'busy' : 'not_set' };
  if (clearAfter === 'keep') return { method: 'PATCH', body };
  if (clearAfter) body.clear_status_after = clearAfter;
  return { method: 'PUT', body };
}

// Emoji shown for a status: its own, else a speech balloon for a message alone (as GitLab does).
export const statusEmoji = (s) => (s ? s.emoji || (s.message ? 'speech_balloon' : '') : '');
export const isBusy = (s) => Boolean(s && s.availability === 'busy');

// Contribution calendar: `weeks` full weeks (Sunday first) ending with today's, oldest first.
// `counts` maps YYYY-MM-DD to a number; levels 1-4 are quarters of the busiest day shown.
export function calendarWeeks(counts, today, weeks = 53) {
  const day = (offset) => new Date(today.getFullYear(), today.getMonth(), today.getDate() - today.getDay() - 7 * (weeks - 1) + offset);
  const iso = (d) => `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
  const grid = [];
  for (let w = 0; w < weeks; w += 1) {
    const days = [];
    for (let d = 0; d < 7 && (w < weeks - 1 || d <= today.getDay()); d += 1) {
      const date = day(w * 7 + d);
      days.push({ date, day: iso(date), count: counts[iso(date)] || 0 });
    }
    grid.push(days);
  }
  const all = grid.flat();
  const max = Math.max(1, ...all.map((d) => d.count));
  all.forEach((d) => { d.level = Math.ceil((d.count / max) * 4); });
  // A month is named above the first week that starts in it; the first column only if there is room.
  const months = grid
    .map((wk, col) => ({ col, m: wk[0].date.getMonth(), label: wk[0].date.toLocaleDateString('en', { month: 'short' }) }))
    .filter((x, i, a) => i === 0 || x.m !== a[i - 1].m);
  if (months.length > 1 && months[1].col < 3) months.shift();
  return { weeks: grid, months: months.map(({ col, label }) => ({ col, label })), total: all.reduce((n, d) => n + d.count, 0) };
}
