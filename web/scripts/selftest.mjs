// Self-checks for the pure parsers (run: npm test).
import assert from 'node:assert/strict';
import { parseDiff, rowLines, rowMatches } from '../src/diff.js';
import { parseLog } from '../src/joblog.js';
import { htmlToLines } from '../src/highlight.js';

const rows = parseDiff('@@ -1,3 +1,3 @@\n a\n-b\n+c\n d\n\\ No newline at end of file\n');
assert.deepEqual(rows.map((r) => r.type), ['hunk', 'context', 'old', 'new', 'context', 'meta']);
assert.deepEqual(rowLines(rows[2]), { old_line: 2, new_line: null });
assert.deepEqual(rowLines(rows[3]), { old_line: null, new_line: 2 });
assert.deepEqual(rowLines(rows[4]), { old_line: 3, new_line: 3 });
assert.ok(rowMatches(rows[3], { old_line: null, new_line: 2 }) && !rowMatches(rows[2], { new_line: 2 }));

const log = [
  'Running with gitlab-runner',
  'section_start:1700000000:prepare[collapsed=true]\r\x1b[0K\x1b[0;m\x1b[36;1mPreparing\x1b[0;m',
  'inside \x1b[31mred\x1b[0m text',
  'section_end:1700000005:prepare\r\x1b[0K',
  '10%\r50%\r100%',
  'crlf line\r',
].join('\n');
const { lines, sections } = parseLog(log);
assert.equal(sections.length, 1);
assert.deepEqual(sections[0], { id: 0, name: 'prepare', start: 1700000000, end: 1700000005, collapsed: true, parent: null });
assert.equal(lines.length, 5);
assert.equal(lines[1].header, 0);
assert.equal(lines[1].owner, null);
assert.deepEqual(lines[1].segs, [{ t: 'Preparing', c: 'term-fg-cyan term-bold' }]);
assert.equal(lines[2].owner, 0);
assert.deepEqual(lines[2].segs.map((s) => s.c), ['', 'term-fg-red', '']);
assert.equal(lines[3].segs.map((s) => s.t).join(''), '100%');
assert.equal(lines[4].segs[0].t, 'crlf line');
console.log('selftest: ok');

// gitlab-runner 18+ timestamped format: '+' continues the previous line.
{
  const ts = [
    '2026-12-02T12:14:28.091547Z 00O section_start:1796213668:prepare_script\x1b[0K',
    '2026-12-02T12:14:28.091550Z 00O+\x1b[0KPreparing environment',
    '2026-12-02T12:14:28.091601Z 01O Running on host...',
    '2026-12-02T12:14:28.091700Z 00O section_end:1796213668:prepare_script\x1b[0K',
    '2026-12-02T12:14:28.346739Z 01O $ cat out/result.txt',
    '2026-12-02T12:14:28.348498Z 01E hello',
    '',
  ].join('\n');
  const r = parseLog(ts);
  assert.equal(r.sections.length, 1);
  assert.equal(r.sections[0].name, 'prepare_script');
  const text = r.lines.map((l) => l.segs.map((s) => s.t).join('')).filter(Boolean);
  assert.deepEqual(text, ['Preparing environment', 'Running on host...', '$ cat out/result.txt', 'hello']);
  assert.ok(!text.some((t) => /2026-12-02T/.test(t)));
}
console.log('timestamped log ok');

// highlight.js HTML -> per-line text segments (spans crossing newlines are split).
assert.deepEqual(
  htmlToLines('<span class="hljs-comment">/* a\nb */</span> x &lt; <span class="hljs-string">&quot;y&quot;</span>\n'),
  [[{ t: '/* a', c: 'hljs-comment' }], [{ t: 'b */', c: 'hljs-comment' }, { t: ' x < ', c: '' }, { t: '"y"', c: 'hljs-string' }], []],
);
console.log('highlight lines ok');
