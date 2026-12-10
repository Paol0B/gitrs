// Pure helpers for the code features (spec §9): search highlighting, commit graph lanes, mirror
// URLs and Git LFS pointers. No imports, so scripts/selftest.mjs can load it in Node.

// The literal term of a code search: the backend drops filename:/path:/extension: filters and
// joins the remaining words with single spaces.
export const searchTerm = (query) =>
  String(query || '')
    .split(/\s+/)
    .filter((w) => w && !/^(filename|path|extension):/.test(w))
    .join(' ');

// `text` split around case-insensitive literal matches of `term`: [{t, m}] with m = matched.
// A regex keeps the original indices (lowercasing can change a string's length).
export function highlightParts(text, term) {
  if (!term) return [{ t: text, m: false }];
  const re = new RegExp(`(${term.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')})`, 'gi');
  return text.split(re).map((t, i) => ({ t, m: i % 2 === 1 })).filter((p) => p.t);
}

// Lanes of the commit graph. `commits` come newest first with every parent after all its
// children (git log --date-order). A lane waits for one parent; several lanes may wait for the
// same one and join at its row, in the leftmost of them. cols[i] is the column of commits[i]; an
// edge leaves (fromCol, from), runs down `lane` and enters (toCol, to); to = commits.length for a
// parent not loaded yet.
export function graphLayout(commits) {
  const row = new Map(commits.map((c, i) => [c.id, i]));
  const lanes = [];
  const cols = [];
  const edges = [];
  const free = () => {
    const k = lanes.indexOf(null);
    return k < 0 ? lanes.length : k;
  };
  commits.forEach((c, i) => {
    let col = lanes.indexOf(c.id);
    if (col < 0) col = free();
    lanes.forEach((s, k) => {
      if (s === c.id) lanes[k] = null;
    });
    lanes[col] = null;
    cols.push(col);
    (c.parent_ids || []).forEach((p, n) => {
      const waiting = lanes.indexOf(p);
      // The first parent continues the commit's line unless a lane to its left already waits.
      let lane = n === 0 && (waiting < 0 || waiting > col) ? col : waiting;
      if (lane < 0) lane = free();
      lanes[lane] = p;
      edges.push({ from: i, fromCol: col, lane, to: row.has(p) ? row.get(p) : commits.length });
    });
  });
  edges.forEach((e) => {
    e.toCol = e.to < commits.length ? cols[e.to] : e.lane;
  });
  return { cols, edges, width: Math.max(1, lanes.length) };
}

// SVG path of a graph edge; column/row centers at x(col), y(row). Vertical runs, S-curves
// between columns.
export function edgePath(e, x, y) {
  const pts = e.to === e.from + 1
    ? [[e.fromCol, e.from], [e.toCol, e.to]]
    : [[e.fromCol, e.from], [e.lane, e.from + 1], [e.lane, e.to - 1], [e.toCol, e.to]];
  let d = `M${x(pts[0][0])} ${y(pts[0][1])}`;
  for (let i = 1; i < pts.length; i += 1) {
    const [[c1, r1], [c2, r2]] = [pts[i - 1], pts[i]];
    if (c1 === c2) {
      if (r2 !== r1) d += `V${y(r2)}`;
    } else {
      const m = (y(r1) + y(r2)) / 2;
      d += `C${x(c1)} ${m} ${x(c2)} ${m} ${x(c2)} ${y(r2)}`;
    }
  }
  return d;
}

// Mirror URL with credentials: each part percent-encoded in full, because the URL setters leave
// `%` alone and the server decodes it.
export function mirrorUrl(url, username, password) {
  const raw = String(url || '').trim();
  if (!username && !password) return raw;
  try {
    const u = new URL(raw);
    u.username = encodeURIComponent(username || '');
    u.password = encodeURIComponent(password || '');
    return u.href;
  } catch {
    return raw; // the server rejects it with a message
  }
}

// {oid, size} of a Git LFS pointer file, else null (pointer files are under 1024 bytes).
export function parseLfsPointer(text) {
  if (!text || text.length >= 1024 || !text.startsWith('version https://git-lfs.github.com/spec/v1\n')) return null;
  const oid = /^oid sha256:([0-9a-f]{64})$/m.exec(text);
  const size = /^size (\d+)$/m.exec(text);
  return oid && size ? { oid: oid[1], size: Number(size[1]) } : null;
}
