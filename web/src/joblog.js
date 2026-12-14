// Job log parsing: ANSI SGR colors -> CSS classes, GitLab section markers -> collapsible sections.
// Output is plain data ({t: text, c: class}) rendered as text nodes, so no HTML is ever built.
// Every repetition is bounded: a job decides what is in its log, and a pattern that runs to the end of
// a long line from each of its starts would freeze the page.
const SECTION = /section_(start|end):(\d{1,20}):([A-Za-z0-9_.-]{1,255})(?:\[([^\]]{0,255})\])?\r?\x1b\[0K/g;
// eslint-disable-next-line no-control-regex
const ESC = /\x1b\[([0-9;?]{0,255})([A-Za-z])|\x1b\][^\x07\x1b]{0,1024}\x07|\x1b[()][A-Z0-9]|\r/g;
const MAX_NESTED = 50; // open sections followed
const MAX_SEGS = 100_000; // colored pieces drawn, each an element of the page
const COLORS = ['black', 'red', 'green', 'yellow', 'blue', 'magenta', 'cyan', 'white'];

function sgr(style, params) {
  const p = params === '' ? [0] : params.split(';').map(Number);
  for (let i = 0; i < p.length; i += 1) {
    const n = p[i];
    if (n === 0) Object.assign(style, { fg: null, bg: null, bold: false, italic: false, underline: false });
    else if (n === 1) style.bold = true;
    else if (n === 3) style.italic = true;
    else if (n === 4) style.underline = true;
    else if (n === 22) style.bold = false;
    else if (n === 23) style.italic = false;
    else if (n === 24) style.underline = false;
    else if (n >= 30 && n <= 37) style.fg = COLORS[n - 30];
    else if (n === 39) style.fg = null;
    else if (n >= 40 && n <= 47) style.bg = COLORS[n - 40];
    else if (n === 49) style.bg = null;
    else if (n >= 90 && n <= 97) style.fg = `l-${COLORS[n - 90]}`;
    else if (n >= 100 && n <= 107) style.bg = `l-${COLORS[n - 100]}`;
    else if (n === 38 || n === 48) {
      const key = n === 38 ? 'fg' : 'bg';
      if (p[i + 1] === 5) {
        const c = p[i + 2];
        if (c < 8) style[key] = COLORS[c];
        else if (c < 16) style[key] = `l-${COLORS[c - 8]}`;
        i += 2;
      } else if (p[i + 1] === 2) i += 4; // truecolor: not mapped
    }
  }
}

function classOf(s) {
  const c = [];
  if (s.fg) c.push(`term-fg-${s.fg}`);
  if (s.bg) c.push(`term-bg-${s.bg}`);
  if (s.bold) c.push('term-bold');
  if (s.italic) c.push('term-italic');
  if (s.underline) c.push('term-underline');
  return c.join(' ');
}

// gitlab-runner 18+ prefixes every log line with "<RFC3339 time> <2-hex stream><O|E><' '|'+'>",
// where '+' continues the previous line. Rebuild the classic log so sections parse as before.
const TS_LINE = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?Z [0-9a-f]{2}[OE]([ +])/;

export function stripTimestamps(text) {
  const raw = text.split('\n');
  if (!raw.some((l) => TS_LINE.test(l))) return text;
  const out = [];
  for (const l of raw) {
    const m = TS_LINE.exec(l);
    if (!m) {
      out.push(l);
      continue;
    }
    const body = l.slice(m[0].length);
    if (m[1] === '+' && out.length) out[out.length - 1] += body;
    else out.push(body);
  }
  return out.join('\n');
}

// Keeps the colors of the last lines that fit in `max` pieces; the others become one piece each.
export function capSegments(lines, max = MAX_SEGS) {
  let left = max;
  for (let i = lines.length - 1; i >= 0; i -= 1) {
    const l = lines[i];
    if (l.segs.length > 1 && l.segs.length > left) l.segs = [{ t: l.segs.map((s) => s.t).join(''), c: '' }];
    left -= l.segs.length;
  }
  return lines;
}

// Returns {lines: [{n, segs, owner, header}], sections: [{id, name, start, end, collapsed, parent}]}.
// `owner` is the innermost open section of a line; a header line is owned by its section's parent.
export function parseLog(text) {
  const lines = [];
  const sections = [];
  const stack = [];
  const style = { fg: null, bg: null, bold: false, italic: false, underline: false };
  const raw = stripTimestamps(text).split('\n');
  if (raw[raw.length - 1] === '') raw.pop();
  raw.forEach((input, idx) => {
    let end = input.length;
    while (input[end - 1] === '\r') end -= 1;
    const line = input.slice(0, end);
    let header = null;
    let hadMarker = false;
    let rest = '';
    let last = 0;
    SECTION.lastIndex = 0;
    for (let m = SECTION.exec(line); m; m = SECTION.exec(line)) {
      hadMarker = true;
      rest += line.slice(last, m.index);
      last = SECTION.lastIndex;
      const [, kind, ts, name, opts] = m;
      if (kind === 'start') {
        const s = { id: sections.length, name, start: Number(ts), end: null, collapsed: /collapsed=true/.test(opts || ''), parent: stack.length ? stack[stack.length - 1].id : null };
        sections.push(s);
        if (stack.length < MAX_NESTED) stack.push(s);
        header = s.id;
      } else {
        const at = stack.map((s) => s.name).lastIndexOf(name);
        if (at >= 0) {
          stack[at].end = Number(ts);
          stack.splice(at);
          if (header !== null && !stack.some((s) => s.id === header)) header = null;
        }
      }
    }
    rest += line.slice(last);

    let segs = [];
    let pos = 0;
    const push = (t) => {
      if (t) segs.push({ t, c: classOf(style) });
    };
    ESC.lastIndex = 0;
    for (let m = ESC.exec(rest); m; m = ESC.exec(rest)) {
      push(rest.slice(pos, m.index));
      pos = ESC.lastIndex;
      if (m[0] === '\r') segs = []; // carriage return: later text overwrites the line
      else if (m[2] === 'm') sgr(style, m[1]);
    }
    push(rest.slice(pos));

    if (hadMarker && !segs.length && header === null) return; // marker-only line
    if (header !== null && !segs.length) segs = [{ t: sections[header].name, c: 'term-bold' }];
    const owner = header !== null ? sections[header].parent : stack.length ? stack[stack.length - 1].id : null;
    lines.push({ n: idx + 1, segs, owner, header });
  });
  return { lines, sections };
}
