// Self-checks for the pure parsers (run: npm test).
import assert from 'node:assert/strict';
import { parseDiff, rowLines, rowMatches } from '../src/diff.js';
import { capSegments, parseLog } from '../src/joblog.js';
import { EXT, INTERP, LANGS, NAMES, highlight, htmlToLines, languageFor } from '../src/highlight.js';
import { FILE_ICONS, fileIcon } from '../src/fileIcons.js';
import { hashId } from '../src/palette.js';
import { createRequire } from 'node:module';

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

// Lines made to send the parser's patterns to their end over and over.
{
  const t = performance.now();
  for (const part of ['\x1b]', '\x1b]x', 'section_start:1:a[', 'section_start:1:aaaaaaaa', '\x1b[1;1', '\r', '\x1b']) {
    const r = parseLog(`${part.repeat(400_000)}x\n`);
    assert.equal(r.lines.length, 1);
  }
  parseLog('section_start:1:a\r\x1b[0K\n'.repeat(60_000) + 'section_end:1:b\r\x1b[0K\n'.repeat(60_000));
  assert.ok(performance.now() - t < 10_000, 'crafted logs take too long');
  const many = capSegments(parseLog(`${'\x1b[1mx\x1b[0my'.repeat(60_000)}\n\x1b[31mred\x1b[0m plain\n`).lines);
  assert.deepEqual(many.map((l) => l.segs.length), [1, 2]);
  assert.equal(many[0].segs[0].t.length, 120_000);
}
console.log('crafted logs ok');

// highlight.js HTML -> per-line text segments (spans crossing newlines are split).
assert.deepEqual(
  htmlToLines('<span class="hljs-comment">/* a\nb */</span> x &lt; <span class="hljs-string">&quot;y&quot;</span>\n'),
  [[{ t: '/* a', c: 'hljs-comment' }], [{ t: 'b */', c: 'hljs-comment' }, { t: ' x < ', c: '' }, { t: '"y"', c: 'hljs-string' }], []],
);
console.log('highlight lines ok');

// Language from the name, else from what the text looks like.
for (const lang of new Set([EXT, NAMES, INTERP].flatMap(Object.values))) assert.ok(LANGS[lang], lang);
await Promise.all(Object.values(LANGS).map((load) => load()));
assert.equal(languageFor('src/main.rs', '[a]\nb=1\n'), 'rust');
assert.equal(languageFor('.config/x.container', '[Unit]\nDescription=PaperMC\nAfter=network-online.target\n\n[Container]\nImage=a:b\nPodmanArgs=--tty --stop-signal SIGTERM\n'), 'ini');
assert.equal(languageFor('Cargo.lock', '# generated\nversion = 4\n\n[[package]]\nname = "a"\ndependencies = [\n "b",\n]\n'), 'ini');
assert.equal(languageFor('x.container', 'HealthCmd=mc-health\nHealthRetries=20\n'), 'ini');
assert.equal(languageFor('bin/run', '#!/usr/bin/env -S python3.12 -u\nprint(1)\n'), 'python');
assert.equal(languageFor('hook', '#!/bin/sh\nexit 0\n'), 'bash');
assert.equal(languageFor('data', '{\n  "a": 1\n}\n'), 'json');
assert.equal(languageFor('.clang-format', '---\nBasedOnStyle: LLVM\nIndentWidth: 4\n'), 'yaml');
assert.equal(languageFor('Dockerfile.dev', '# dev\nFROM alpine\nRUN true\n'), 'dockerfile');
assert.equal(languageFor('Makefile.inc', 'all: a.o\n\tcc -o a a.o\n'), 'makefile');
assert.equal(languageFor('page', '<!DOCTYPE html>\n<html></html>\n'), 'xml');
assert.equal(languageFor('x.rej', '--- a\n+++ b\n'), 'diff');
assert.equal(languageFor('notes.txt', 'Just some prose.\nx = 1 is mentioned once.\nNothing else: really.\n'), null);
assert.equal(languageFor('LICENSE', ''), null);
assert.equal(languageFor('etc/config/dropbear', "config dropbear 'main'\n\toption enable '1'\n\tlist dns '1.1.1.1'\n"), 'uci');
assert.equal(languageFor('notes', 'config is easy\noption one\n'), null);
{
  const html = await highlight('Wants=network-online.target\nReadOnly=true\n', 'x.container');
  assert.ok(!html.includes('>on<') && html.includes('<span class="hljs-literal">true</span>'), html);
  const uci = await highlight("# ssh\nconfig dropbear 'main'\n\toption Port '22'\n\tlist dns 1.1.1.1\n", 'etc/config/dropbear');
  for (const part of ['<span class="hljs-comment"># ssh</span>', '<span class="hljs-keyword">config</span> <span class="hljs-section">dropbear</span>', '<span class="hljs-keyword">option</span> <span class="hljs-attr">Port</span>', "<span class=\"hljs-string\">&#x27;22&#x27;</span>"]) {
    assert.ok(uci.includes(part), `${part} in ${uci}`);
  }
}
console.log('language detection ok');

// File icons: every symbol the tables name is in the sprite.
{
  const sprite = createRequire(import.meta.url)('@gitlab/svgs/dist/file_icons/file_icons.json').icons;
  for (const icon of FILE_ICONS) assert.ok(sprite.includes(icon), icon);
  const icons = (...names) => names.map(fileIcon);
  assert.deepEqual(icons('src/main.rs', 'a/gitrs.container', 'x/Containerfile', 'cloudflare.env', '.gitignore', '.bashrc'), ['rust', 'settings', 'docker', 'tune', 'git', 'file']);
  assert.deepEqual(icons('etc/config/network', 'c', 'x/dropbear'), ['file', 'file', 'file']);
  assert.deepEqual(icons('README.md', 'LICENSE', 'Dockerfile.dev', 'a.test.js', 'types.d.ts', 'Cargo.lock', 'notes'), ['readme', 'certificate', 'docker', 'test-js', 'typescript-def', 'lock', 'file']);
}
console.log('file icons ok');

// Code editor: every mapped name is a viewer language, every loader yields a CodeMirror language.
{
  const { MODES, indentOf } = await import('../src/codemirror.js');
  for (const [name, load] of Object.entries(MODES)) {
    assert.ok(LANGS[name], name);
    for (const path of ['a', 'a.toml', 'a.html', 'a.tsx', 'a.sass']) assert.ok((await load(path)).extension, `${name} ${path}`);
  }
  assert.equal(indentOf('a:\n\tb\n', 8), '\t');
  assert.equal(indentOf('def f():\n    return 1\n', 8), '    ');
  assert.equal(indentOf('/**\n * doc\n */\nfn a() {\n  b();\n}\n', 8), '  ');
  assert.equal(indentOf('plain\ntext\n', 3), '   ');
}
console.log('code editor ok');

// Identicon seed (GlAvatar entity-id) for commit authors without an account: stable, case-insensitive,
// a non-negative 32-bit integer (a negative id would pick no background class).
{
  const long = hashId('a-very-long-author-name-that-overflows@users.noreply.example.com'.repeat(4));
  assert.ok(Number.isInteger(long) && long >= 0 && long < 2 ** 32);
  assert.equal(hashId('Ada@Example.com'), hashId('ada@example.com'));
  assert.notEqual(hashId('ada@example.com'), hashId('bob@example.com'));
  assert.equal(hashId(''), 0);
  assert.equal(hashId(null), 0);
}
console.log('author identicon ok');

// Markdown editor: autocomplete triggers, completion, toolbar transforms, quick actions, emoji search.
{
  const { applyCompletion, findTrigger, formatText, quickActions, refText, searchEmojis } = await import('../src/editor.js');
  assert.deepEqual(findTrigger('hi @al', 6), { char: '@', query: 'al', start: 3 });
  assert.deepEqual(findTrigger('#', 1), { char: '#', query: '', start: 0 });
  assert.deepEqual(findTrigger('x\n/lab', 6), { char: '/', query: 'lab', start: 2 });
  assert.deepEqual(findTrigger('/label ~prio::h', 15), { char: '~', query: 'prio::h', start: 7 });
  assert.deepEqual(findTrigger('(:tad', 5), { char: ':', query: 'tad', start: 1 });
  assert.equal(findTrigger('mail a@b', 8), null); // not after a space
  assert.equal(findTrigger('a /cmd', 6), null); // `/` only at line start
  assert.equal(findTrigger('note: ', 6), null);
  assert.equal(findTrigger('x :', 3), null); // bare colon
  assert.equal(findTrigger('@al ice', 7), null);
  const t = findTrigger('hi @al there', 6);
  assert.deepEqual(applyCompletion('hi @al there', t, 6, '@alice'), { text: 'hi @alice  there', caret: 10 });
  assert.equal(refText('~', 'needs review'), '~"needs review"');
  assert.equal(refText('%', 'v1.0'), '%v1.0');

  assert.deepEqual(formatText('a word b', 2, 6, 'bold'), { text: 'a **word** b', start: 4, end: 8 });
  assert.deepEqual(formatText('a **word** b', 4, 8, 'bold'), { text: 'a word b', start: 2, end: 6 });
  assert.deepEqual(formatText('x', 1, 1, 'italic'), { text: 'x__', start: 2, end: 2 });
  assert.deepEqual(formatText('a\nb', 0, 3, 'code'), { text: '```\na\nb\n```', start: 4, end: 7 });
  const link = formatText('see docs', 4, 8, 'link');
  assert.equal(link.text, 'see [docs](url)');
  assert.equal(link.text.slice(link.start, link.end), 'url');
  assert.deepEqual(formatText('one\ntwo\nthree', 1, 6, 'task'), { text: '- [ ] one\n- [ ] two\nthree', start: 0, end: 18 });
  assert.equal(formatText('q', 1, 1, 'quote').text, '> q');
  assert.ok(formatText('para', 4, 4, 'table').text.startsWith('para\n\n| header |'));

  assert.ok(quickActions('issues').some((a) => a.name === 'relate') && !quickActions('issues').some((a) => a.name === 'draft'));
  assert.deepEqual(quickActions('merge_requests', 'dr'), [{ name: 'draft', hint: '' }]);
  assert.deepEqual(quickActions('issues', 'lab'), [{ name: 'label', hint: '~label' }]);

  const list = [
    { name: '+1', aliases: ['thumbsup'], emoji: '👍' },
    { name: 'smile', aliases: [], emoji: '😄' },
    { name: 'grinning_face_with_smiling_eyes', aliases: ['grin'], emoji: '😁' },
  ];
  assert.deepEqual(searchEmojis(list, 'thumb'), [{ name: 'thumbsup', emoji: '👍' }]);
  assert.deepEqual(searchEmojis(list, 'smil').map((e) => e.name), ['smile', 'grinning_face_with_smiling_eyes']);
  assert.equal(searchEmojis(list, 's', 1).length, 1);
}
console.log('editor helpers ok');

// Issue page: award groups, issue references, branch names, activity sort/filter.
{
  const { activityView, branchName, groupAwards, parseIssueRefs } = await import('../src/issuable.js');
  const ada = { id: 1, name: 'Ada' };
  const bob = { id: 2, name: 'Bob' };
  const groups = groupAwards([
    { id: 10, name: 'tada', user: bob },
    { id: 11, name: 'thumbsup', user: ada },
    { id: 12, name: 'tada', user: ada },
  ], 1);
  assert.deepEqual(groups, [
    { name: 'tada', count: 2, users: ['Bob', 'Ada'], mine: 12 },
    { name: 'thumbsup', count: 1, users: ['Ada'], mine: 11 },
  ]);
  assert.equal(groupAwards([{ id: 10, name: 'tada', user: bob }], null)[0].mine, null);

  assert.deepEqual(parseIssueRefs('#3, grp/other#4 https://git.example.com/a/b/-/issues/5#note_9', 'me/proj'), [
    { project: 'me/proj', iid: 3 },
    { project: 'grp/other', iid: 4 },
    { project: 'a/b', iid: 5 },
  ]);
  assert.deepEqual(parseIssueRefs('/a/b/-/issues/7', 'x/y'), [{ project: 'a/b', iid: 7 }]);
  assert.equal(parseIssueRefs('#3 nope', 'x/y'), null);
  assert.equal(parseIssueRefs('a/b/-/merge_requests/1', 'x/y'), null);
  assert.deepEqual(parseIssueRefs('acme/tools/cli#2 https://git.example.com/acme/tools/cli/-/issues/8', 'x/y'), [
    { project: 'acme/tools/cli', iid: 2 },
    { project: 'acme/tools/cli', iid: 8 },
  ]);

  assert.equal(branchName(12, 'Fix: crash on ../.. paths!'), '12-fix-crash-on-paths');
  assert.equal(branchName(3, 'Perché non funziona?'), '3-perche-non-funziona');
  assert.equal(branchName(7, '!!!'), '7');
  const long = branchName(123, 'word '.repeat(50));
  assert.ok(long.length <= 100 && !long.endsWith('-'));

  const ds = [
    { id: 'a', notes: [{ system: true }] },
    { id: 'b', notes: [{ system: false }] },
    { id: 'c', notes: [{ system: false }] },
  ];
  assert.deepEqual(activityView(ds).map((d) => d.id), ['a', 'b', 'c']);
  assert.deepEqual(activityView(ds, { filter: 'comments', sort: 'desc' }).map((d) => d.id), ['c', 'b']);
  assert.deepEqual(activityView(ds, { filter: 'history' }).map((d) => d.id), ['a']);
  assert.equal(ds[0].id, 'a'); // input untouched
}
console.log('issuable helpers ok');

// Issue/MR filter bar: tokens <-> URL query (the URL uses the API parameter names).
{
  const { tokensToQuery, queryToTokens, normalizeTokens, sameFilters, filterQuery, describeTokens, sortDirection, TERM } = await import('../src/filters.js');
  const tok = (type, operator, data) => ({ type, value: { operator, data } });
  const q = tokensToQuery([
    tok('author', '=', 'root'),
    tok('assignee', '=', 'ada'),
    tok('assignee', '=', 'bob'),
    tok('assignee', '!=', 'None'),
    tok('label', '=', '"needs review"'),
    tok('label', '=', 'prio::high'),
    tok('label', '!=', 'wontfix'),
    tok('milestone', '=', 'Upcoming'),
    tok('reaction', '!=', 'thumbsup'),
    tok('author', '=', ''), // incomplete: ignored
    { type: TERM, value: { data: 'crash' } },
    { type: TERM, value: { data: 'on boot' } },
  ]);
  assert.deepEqual(q, {
    author_username: 'root',
    assignee_username: 'ada,bob',
    'not[assignee_id]': 'None',
    labels: 'needs review,prio::high',
    'not[labels]': 'wontfix',
    milestone_id: 'Upcoming',
    'not[my_reaction_emoji]': 'thumbsup',
    search: 'crash on boot',
  });
  // None/Any are never joined with names (the API only checks the first value).
  assert.deepEqual(tokensToQuery([tok('label', '=', 'bug'), tok('label', '=', 'None')]), { labels: 'None' });
  assert.deepEqual(tokensToQuery([tok('assignee', '=', 'Any')]), { assignee_id: 'Any' });
  assert.deepEqual(tokensToQuery([tok('milestone', '=', 'v1.0'), tok('milestone', '!=', 'None')]), { milestone: 'v1.0', 'not[milestone]': 'None' });
  // Round trip: query -> tokens -> query.
  assert.deepEqual(tokensToQuery(queryToTokens(q)), q);
  assert.deepEqual(queryToTokens({ labels: 'a,b', state: 'closed', search: 'x y' }), [tok('label', '=', 'a'), tok('label', '=', 'b'), 'x y']);
  assert.deepEqual(normalizeTokens([{ type: TERM, value: { data: ' ' } }, tok('label', '', 'x'), tok('label', '=', 'x'), { type: TERM, value: { data: 'foo' } }]), [tok('label', '=', 'x'), 'foo']);
  assert.deepEqual(filterQuery({ labels: 'a', state: 'opened', page: '2', 'not[labels]': 'b' }), { labels: 'a', 'not[labels]': 'b' });
  assert.ok(sameFilters({ labels: 'a', search: 's', page: '3' }, { search: 's', labels: 'a' }) && !sameFilters({ labels: 'a' }, { labels: 'b' }));
  assert.equal(describeTokens([tok('label', '!=', '"a b"'), 'text']), 'Label != a b text');
  assert.equal(describeTokens('legacy'), 'legacy');
  assert.equal(sortDirection('relative_position'), 'asc');
  assert.equal(sortDirection('priority'), 'asc');
  assert.equal(sortDirection('created_at'), 'desc');
  assert.equal(sortDirection('title', 'desc'), 'desc');
}
console.log('filters ok');

// To-dos: GitLab wording and snooze instants (local time, computed by the browser).
{
  const { todoAction, snoozeUntil } = await import('../src/todos.js');
  assert.deepEqual(todoAction({ action_name: 'assigned', author: { id: 2, name: 'Ada' } }, 1), { author: 'Ada', text: 'assigned you' });
  assert.deepEqual(todoAction({ action_name: 'assigned', author: { id: 1, name: 'Me' } }, 1), { author: 'You', text: 'assigned to yourself' });
  assert.deepEqual(todoAction({ action_name: 'build_failed', author: { id: 2 } }, 1), { author: null, text: 'The pipeline failed' });
  assert.equal(todoAction({ action_name: 'unmergeable' }, 1).text, 'Could not merge');
  assert.equal(todoAction({ action_name: 'review_requested', author: { id: 2, name: 'Ada' } }, 1).text, 'requested a review');
  const at = (h, m = 0) => new Date(2026, 11, 10, h, m);
  assert.equal(snoozeUntil('hour', at(9, 30)).getTime(), at(10, 30).getTime());
  assert.equal(snoozeUntil('today', at(9)).getTime(), at(17).getTime());
  assert.equal(snoozeUntil('today', at(17)).getTime(), at(21).getTime());
  assert.equal(snoozeUntil('today', at(22)).getTime(), new Date(2026, 11, 11, 2).getTime());
  assert.equal(snoozeUntil('tomorrow', at(23, 59)).getTime(), new Date(2026, 11, 11, 8).getTime());
  assert.equal(snoozeUntil('tomorrow', new Date(2026, 11, 31, 10)).getTime(), new Date(2027, 0, 1, 8).getTime());
  assert.throws(() => snoozeUntil('never'));
}
console.log('todos ok');

// Boards: columns, list queries, move payloads and reorder neighbours.
{
  const { boardColumns, listQuery, movePayload, reorderIds, newIssueBody } = await import('../src/board.js');
  const doing = { id: 7, list_type: 'label', label: { id: 1, name: 'Doing' }, position: 1 };
  const todo = { id: 6, list_type: 'label', label: { id: 2, name: 'To Do' }, position: 0 };
  const ada = { id: 8, list_type: 'assignee', assignee: { id: 20, username: 'ada', name: 'Ada' }, position: 2 };
  const bob = { id: 9, list_type: 'assignee', assignee: { id: 21, username: 'bob', name: 'Bob' }, position: 3 };
  const v1 = { id: 10, list_type: 'milestone', milestone: { id: 30, title: 'v1' }, position: 4 };
  const board = { lists: [doing, todo, ada, bob, v1], hide_backlog_list: false, hide_closed_list: false };
  const cols = boardColumns(board);
  assert.deepEqual(cols.map((c) => c.title), ['Open', 'To Do', 'Doing', 'Ada', 'Bob', 'v1', 'Closed']);
  assert.deepEqual(boardColumns({ ...board, hide_backlog_list: true, hide_closed_list: true }).map((c) => c.id), [6, 7, 8, 9, 10]);
  const [open, , , , , , closed] = cols;
  const base = { order_by: 'relative_position', sort: 'asc' };
  assert.deepEqual(listQuery(open, board, { 'not[labels]': 'wontfix', search: 'x' }), { ...base, state: 'opened', 'not[labels]': 'wontfix,Doing,To Do', search: 'x' });
  assert.deepEqual(listQuery(doing, board, { labels: 'bug' }), { ...base, state: 'opened', labels: 'bug,Doing' });
  assert.deepEqual(listQuery(doing, board, { labels: 'Any' }), { ...base, state: 'opened', labels: 'Doing' });
  assert.equal(listQuery(doing, board, { labels: 'None' }), null);
  assert.deepEqual(listQuery(ada, board, { assignee_username: 'bob' }), { ...base, state: 'opened', assignee_username: 'bob,ada' });
  assert.deepEqual(listQuery(v1, board, {}), { ...base, state: 'opened', milestone: 'v1' });
  assert.equal(listQuery(v1, board, { milestone: 'v2' }), null);
  assert.deepEqual(listQuery(closed, board, {}), { ...base, state: 'closed' });

  const issue = { labels: ['Doing', 'bug'], assignees: [{ id: 20 }, { id: 22 }] };
  assert.equal(movePayload(issue, doing, doing, board), null);
  assert.deepEqual(movePayload(issue, doing, todo, board), { remove_labels: 'Doing', add_labels: 'To Do' });
  assert.deepEqual(movePayload(issue, open, todo, board), { add_labels: 'To Do' });
  assert.deepEqual(movePayload(issue, doing, closed, board), { state_event: 'close', remove_labels: 'Doing' });
  assert.deepEqual(movePayload(issue, doing, open, board), { remove_labels: 'Doing' });
  // Reopened into Open: the board labels go, so the card really lands in Open.
  assert.deepEqual(movePayload(issue, closed, open, board), { state_event: 'reopen', remove_labels: 'Doing' });
  assert.deepEqual(movePayload({ labels: ['bug'] }, closed, todo, board), { state_event: 'reopen', add_labels: 'To Do' });
  assert.deepEqual(movePayload(issue, ada, bob, board), { assignee_ids: [22, 21] });
  assert.deepEqual(movePayload({ labels: [], assignees: [] }, open, ada, board), { assignee_ids: [20] });
  assert.deepEqual(movePayload(issue, ada, open, board), { remove_labels: 'Doing', assignee_ids: [22] });
  assert.deepEqual(movePayload({ labels: [], assignees: [{ id: 20 }] }, ada, closed, board), { state_event: 'close' });
  assert.deepEqual(movePayload({ labels: [] }, open, v1, board), { milestone_id: 30 });
  assert.deepEqual(movePayload({ labels: [] }, v1, open, board), { milestone_id: 0 });

  const items = [{ id: 1 }, { id: 2 }, { id: 3 }];
  assert.deepEqual(reorderIds(items, 0), { move_after_id: 2 });
  assert.deepEqual(reorderIds(items, 1), { move_before_id: 1, move_after_id: 3 });
  assert.deepEqual(reorderIds(items, 2), { move_before_id: 2 });
  assert.equal(reorderIds([{ id: 1 }], 0), null);
  assert.deepEqual(newIssueBody(doing, 'T'), { title: 'T', labels: 'Doing' });
  assert.deepEqual(newIssueBody(ada, 'T'), { title: 'T', assignee_ids: [20] });
  assert.deepEqual(newIssueBody(v1, 'T'), { title: 'T', milestone_id: 30 });
  assert.deepEqual(newIssueBody(open, 'T'), { title: 'T' });
}
console.log('board ok');

// Identity (E2.1-E2.4): commit/public email options, signature texts and batch queries, status requests.
{
  const {
    commitEmailOptions, commitEmailSelection, publicEmailOptions, signatureInfo, signatureQueries,
    statusLength, statusRequest, clearsAt, CLEAR_STATUS_AFTER, statusEmoji, isBusy,
  } = await import('../src/identity.js');
  const emails = [
    { id: 1, email: 'ada@example.com', confirmed_at: '2026-01-01T00:00:00Z' },
    { id: 2, email: 'ada@work.example', confirmed_at: null },
    { id: 3, email: 'Ada@Home.example', confirmed_at: '2026-01-02T00:00:00Z' },
  ];
  const host = new URL('https://git.example.com:8443').hostname;
  const opts = commitEmailOptions(emails, { username: 'ada', host, publicEmail: '' });
  assert.deepEqual(opts.map((o) => o.value), [null, 0, 1, 3]);
  assert.ok(opts[0].text.includes('ada@users.noreply.git.example.com') && !opts[1].text.includes(':8443'));
  assert.ok(commitEmailOptions(emails, { username: 'ada', host, publicEmail: 'ada@example.com' })[0].text.includes('ada@example.com'));
  const user = (commit_email, public_email = '') => ({ username: 'ada', commit_email, public_email });
  assert.equal(commitEmailSelection(user('ada@users.noreply.git.example.com'), emails, host), null); // no public email: default
  assert.equal(commitEmailSelection(user('ada@users.noreply.git.example.com', 'ada@example.com'), emails, host), 0);
  assert.equal(commitEmailSelection(user('ada@example.com', 'ada@example.com'), emails, host), null);
  assert.equal(commitEmailSelection(user('ada@home.example', 'ada@example.com'), emails, host), 3);
  assert.equal(commitEmailSelection(user('ada@work.example'), emails, host), null); // unconfirmed: never selectable
  assert.equal(commitEmailSelection({ ...user('x@y'), commit_email_id: 0 }, emails, host), 0); // explicit field wins
  assert.deepEqual(publicEmailOptions(emails, '').map((o) => o.value), ['', 'ada@example.com', 'Ada@Home.example']);
  assert.equal(publicEmailOptions(emails, 'old@example.com').at(-1).value, 'old@example.com');
  assert.equal(publicEmailOptions(emails, 'ADA@example.com').length, 3);

  const ssh = signatureInfo({ signature_type: 'SSH', verification_status: 'verified', key_fingerprint_sha256: 'SHA256:abc' });
  assert.deepEqual([ssh.label, ssh.variant, ssh.key, ssh.keyLabel], ['Verified', 'success', 'SHA256:abc', 'SSH key fingerprint']);
  const pgp = signatureInfo({ signature_type: 'PGP', verification_status: 'other_user', gpg_key_primary_keyid: 'AAAA', gpg_key_subkey_id: 'BBBB' });
  assert.deepEqual([pgp.label, pgp.variant, pgp.key, pgp.keyLabel], ['Unverified', 'neutral', 'BBBB', 'GPG key ID']);
  assert.equal(signatureInfo({ signature_type: 'PGP', verification_status: 'unknown_key', gpg_key_primary_keyid: 'AAAA' }).key, 'AAAA');
  const texts = ['verified', 'same_user_different_email', 'other_user', 'unknown_key', 'unverified'].map((s) => signatureInfo({ signature_type: 'SSH', verification_status: s }).text);
  assert.equal(new Set(texts).size, 5);
  assert.equal(signatureInfo({ signature_type: 'SSH', verification_status: 'bogus' }).text, texts[4]);
  const shas = Array.from({ length: 150 }, (_, i) => i.toString(16).padStart(40, '0'));
  const qs = signatureQueries(shas);
  assert.equal(qs.length, 2);
  assert.deepEqual(new URLSearchParams(qs[0]).getAll('shas[]'), shas.slice(0, 100));
  assert.deepEqual(new URLSearchParams(qs[1]).getAll('shas[]'), shas.slice(100));
  assert.deepEqual(signatureQueries([]), []);

  assert.equal(statusLength(' 🎉 party '), 7);
  assert.equal(statusLength('x'.repeat(100)), 100);
  assert.deepEqual(statusRequest({ emoji: 'tada', message: ' hi ', busy: true, clearAfter: '' }), { method: 'PUT', body: { emoji: 'tada', message: 'hi', availability: 'busy' } });
  assert.deepEqual(statusRequest({ emoji: '', message: '', busy: false, clearAfter: '3_hours' }).body, { emoji: '', message: '', availability: 'not_set', clear_status_after: '3_hours' });
  assert.deepEqual(statusRequest({ emoji: 'x', message: 'm', busy: false, clearAfter: 'keep' }), { method: 'PATCH', body: { emoji: 'x', message: 'm', availability: 'not_set' } });
  const now = new Date(2026, 11, 10, 9, 0);
  assert.equal(clearsAt('30_minutes', now).getTime(), new Date(2026, 11, 10, 9, 30).getTime());
  assert.equal(clearsAt('1_day', now).getTime(), now.getTime() + 86400000);
  assert.equal(clearsAt('', now), null);
  assert.equal(clearsAt('keep', now), null);
  assert.deepEqual(CLEAR_STATUS_AFTER.map((p) => p.value).filter(Boolean), ['30_minutes', '3_hours', '8_hours', '1_day', '3_days', '7_days', '30_days']);
  assert.equal(statusEmoji({ emoji: 'tada', message: 'x' }), 'tada');
  assert.equal(statusEmoji({ emoji: null, message: 'x' }), 'speech_balloon');
  assert.equal(statusEmoji({ emoji: null, message: null }), '');
  assert.equal(statusEmoji(null), '');
  assert.ok(isBusy({ availability: 'busy' }) && !isBusy({ availability: 'not_set' }) && !isBusy(null));
}
{
  const { calendarWeeks } = await import('../src/identity.js');
  // Friday 18 Dec 2026: 52 full weeks and one of six days.
  const cal = calendarWeeks({ '2026-12-18': 8, '2026-12-17': 1, '2025-12-14': 4, '2025-12-13': 9 }, new Date(2026, 11, 18, 15, 30));
  assert.equal(cal.weeks.length, 53);
  assert.equal(cal.weeks[0][0].day, '2025-12-14');
  assert.deepEqual(cal.weeks[52].map((d) => `${d.day}:${d.count}:${d.level}`).slice(-2), ['2026-12-17:1:1', '2026-12-18:8:4']);
  assert.equal(cal.weeks[52].length, 6);
  assert.equal(cal.weeks[0][0].level, 2);
  assert.equal(cal.total, 13); // 13 Dec 2025 is before the first week
  assert.deepEqual(cal.months.slice(0, 2), [{ col: 0, label: 'Dec' }, { col: 3, label: 'Jan' }]);
  assert.equal(cal.months.length, 13);
  assert.equal(calendarWeeks({}, new Date(2026, 11, 18)).weeks[10][3].level, 0);
}
console.log('identity ok');

{
  const {
    suggestionInsert, splitSuggestions, suggestionDiff, suggestionBlocker, viewedFileKey, setViewed, viewedCount,
    resolveSections, hasConflictMarkers, ruleSummary, ruleApprovers, ruleBranches, reviewState, uniqueBranch,
  } = await import('../src/review.js');
  const F = '```';
  assert.equal(suggestionInsert('', '  let x = 1;'), `${F}suggestion:-0+0\n  let x = 1;\n${F}\n`);
  assert.equal(suggestionInsert('See:', 'a'), `\n${F}suggestion:-0+0\na\n${F}\n`);
  assert.equal(suggestionInsert('See:\n', 'a'), `${F}suggestion:-0+0\na\n${F}\n`);
  assert.deepEqual(splitSuggestions(`Try:\n${F}suggestion:-1+0\nnew\n${F}\nand\n ${F}suggestion\n${F}`), [{ text: 'Try:' }, { suggestion: 0 }, { text: 'and' }, { suggestion: 1 }]);
  assert.deepEqual(splitSuggestions(`x\n${F}suggestion\nopen`), [{ text: `x\n${F}suggestion\nopen` }]); // unclosed: text
  assert.deepEqual(splitSuggestions(`${F}js\ncode\n${F}`), [{ text: `${F}js\ncode\n${F}` }]);
  const sd = parseDiff(suggestionDiff({ from_line: 7, from_content: 'a\nb\n', to_content: 'c\n' }));
  assert.deepEqual(sd.map((r) => [r.type, r.oldLine ?? r.newLine, r.text ?? '']).slice(1), [['old', 7, 'a'], ['old', 8, 'b'], ['new', 7, 'c']]);
  assert.deepEqual(parseDiff(suggestionDiff({ from_line: 3, from_content: 'gone', to_content: '' })).map((r) => r.type), ['hunk', 'old']);
  const s = { applied: false, appliable: true };
  assert.equal(suggestionBlocker(s, { open: true, canApply: true }), '');
  assert.match(suggestionBlocker({ ...s, applied: true }, { open: false, canApply: false }), /already been applied/);
  assert.match(suggestionBlocker(s, { open: false, canApply: true }), /open/);
  assert.match(suggestionBlocker(s, { open: true, canApply: false }), /push/);
  assert.match(suggestionBlocker({ ...s, appliable: false }, { open: true, canApply: true }), /changed/);

  assert.equal(viewedFileKey({ new_path: 'a.rs' }, 'abc'), 'a.rs@abc');
  assert.equal(viewedFileKey({ new_path: 'a.rs', new_blob_id: 'f00' }, 'abc'), 'f00');
  const cur = ['a@2', 'b@2', 'c@2'];
  assert.deepEqual(setViewed(['a@1', 'b@2'], 'c@2', true, cur), ['b@2', 'c@2']); // stale a@1 dropped
  assert.deepEqual(setViewed(['b@2', 'c@2'], 'b@2', false, cur), ['c@2']);
  assert.equal(viewedCount(cur, ['a@1', 'b@2', 'c@2']), 2);

  const sections = [{ type: 'text', text: 'head\n' }, { type: 'conflict', ours: 'mine\n', theirs: 'theirs\n' }, { type: 'text', text: 'tail\n' }];
  assert.equal(resolveSections(sections, {}), null);
  assert.equal(resolveSections(sections, { 1: 'ours' }), 'head\nmine\ntail\n');
  assert.equal(resolveSections(sections, { 1: 'theirs' }), 'head\ntheirs\ntail\n');
  assert.ok(hasConflictMarkers('a\n<<<<<<< HEAD\nb\n=======\nc\n>>>>>>> main\n'));
  assert.ok(!hasConflictMarkers('Title\n=======\n<<<<<<<no space\n'));

  const owner = ruleSummary({ rule_type: 'code_owner', name: 'Backend', section: 'Backend', approvals_required: 2, approved_by: [{ id: 1 }], approved: false });
  assert.deepEqual(owner, { key: 'code_owner:Backend', name: 'Code owners: Backend', progress: '1 of 2', approved: false });
  assert.equal(ruleSummary({ rule_type: 'code_owner', name: 'codeowners', section: 'codeowners', approvals_required: 1, approved_by: [] }).name, 'Code owners');
  assert.equal(ruleSummary({ rule_type: 'regular', name: 'QA', approvals_required: 0, approved_by: [], approved: true }).progress, 'Optional');
  assert.equal(ruleSummary({ rule_type: 'regular', name: 'QA', approvals_required: 1, approved_by: [{}, {}], approved: true }).progress, '1 of 1');
  assert.equal(ruleApprovers({ rule_type: 'any_approver', users: [] }), 'Any eligible user');
  assert.equal(ruleApprovers({ rule_type: 'regular', users: [{ username: 'a' }, { username: 'b' }] }), '@a, @b');
  assert.equal(ruleBranches({ protected_branches: [] }), 'All branches');
  assert.equal(ruleBranches({ protected_branches: [{ name: 'main' }] }), 'main');
  assert.equal(reviewState('approved').icon, 'check-circle');
  assert.equal(reviewState('bogus').label, 'Awaiting review');
  assert.equal(uniqueBranch('revert-abc', ['revert-abc', 'revert-abc-2']), 'revert-abc-3');
  assert.equal(uniqueBranch('revert-abc', []), 'revert-abc');
}
console.log('review ok');

{
  const { searchTerm, highlightParts, graphLayout, edgePath, mirrorUrl, parseLfsPointer } = await import('../src/code.js');
  assert.equal(searchTerm('  hello   world filename:main.rs path:src/ extension:.py '), 'hello world');
  assert.deepEqual(highlightParts('Foo foo.bar', 'FOO'), [{ t: 'Foo', m: true }, { t: ' ', m: false }, { t: 'foo', m: true }, { t: '.bar', m: false }]);
  assert.deepEqual(highlightParts('a.b axb', '.'), [{ t: 'a', m: false }, { t: '.', m: true }, { t: 'b axb', m: false }]); // literal, not a regex
  assert.deepEqual(highlightParts('İx', 'x'), [{ t: 'İ', m: false }, { t: 'x', m: true }]);
  assert.deepEqual(highlightParts('abc', ''), [{ t: 'abc', m: false }]);

  const c = (id, ...parent_ids) => ({ id, parent_ids });
  const linear = graphLayout([c('c', 'b'), c('b', 'a'), c('a')]);
  assert.deepEqual(linear.cols, [0, 0, 0]);
  assert.equal(linear.width, 1);
  assert.deepEqual(linear.edges, [{ from: 0, fromCol: 0, lane: 0, to: 1, toCol: 0 }, { from: 1, fromCol: 0, lane: 0, to: 2, toCol: 0 }]);
  // m merges feature f into main: f gets its own lane and rejoins main at the fork point a.
  const merge = graphLayout([c('m', 'b', 'f'), c('f', 'a'), c('b', 'a'), c('a')]);
  assert.deepEqual(merge.cols, [0, 1, 0, 0]);
  assert.equal(merge.width, 2);
  const toF = merge.edges.find((e) => e.from === 0 && e.to === 1);
  const fToA = merge.edges.find((e) => e.from === 1);
  assert.deepEqual(toF, { from: 0, fromCol: 0, lane: 1, to: 1, toCol: 1 });
  assert.deepEqual(fToA, { from: 1, fromCol: 1, lane: 1, to: 3, toCol: 0 });
  const x = (col) => col * 10 + 5;
  const y = (r) => r * 20 + 10;
  assert.equal(edgePath(toF, x, y), 'M5 10C5 20 15 20 15 30');
  assert.equal(edgePath(fToA, x, y), 'M15 30V50C15 60 5 60 5 70');
  assert.equal(edgePath(linear.edges[0], x, y), 'M5 10V30');
  // Two branch tips; a parent beyond the loaded page runs to the bottom.
  const tips = graphLayout([c('x', 'p'), c('y', 'q')]);
  assert.deepEqual(tips.cols, [0, 1]);
  assert.deepEqual(tips.edges.map((e) => e.to), [2, 2]);
  assert.deepEqual(graphLayout([]), { cols: [], edges: [], width: 1 });

  const url = mirrorUrl(' https://git.example.com/a/b.git ', 'me@x', 'p@:/%#?w');
  assert.equal(url, 'https://me%40x:p%40%3A%2F%25%23%3Fw@git.example.com/a/b.git');
  assert.equal(decodeURIComponent(new URL(url).password), 'p@:/%#?w');
  assert.equal(decodeURIComponent(new URL(url).username), 'me@x');
  assert.equal(new URL(url).host, 'git.example.com');
  assert.equal(mirrorUrl('https://git.example.com/a.git ', '', ''), 'https://git.example.com/a.git');
  assert.equal(mirrorUrl('not a url', 'u', 'p'), 'not a url');

  const oid = 'a'.repeat(64);
  assert.deepEqual(parseLfsPointer(`version https://git-lfs.github.com/spec/v1\noid sha256:${oid}\nsize 12345\n`), { oid, size: 12345 });
  assert.equal(parseLfsPointer(`version https://git-lfs.github.com/spec/v1\noid sha256:${oid}\n`), null);
  assert.equal(parseLfsPointer('hello\n'), null);
  assert.equal(parseLfsPointer(`version https://git-lfs.github.com/spec/v1\noid sha256:${oid}\nsize 1\n${'x'.repeat(1024)}`), null);

  const { blameAges, fuzzyFind, fileTree, treeRows } = await import('../src/code.js');
  assert.deepEqual(blameAges(['2026-01-01T00:00:00Z', '2026-01-11T00:00:00Z', '2026-01-06T00:00:00Z']), [15, 100, 58]);
  assert.deepEqual(blameAges(['2026-01-01T00:00:00Z']), [100]);
  assert.deepEqual(fuzzyFind(['src/main.rs', 'docs/main.md', 'x.txt'], ' M rs '), ['src/main.rs']);
  assert.deepEqual(fuzzyFind(['a', 'b', 'c'], '', 2), ['a', 'b']);
  const nodes = fileTree(['src/b.rs', 'README.md', 'src/api/mod.rs', 'src/a.rs']);
  assert.deepEqual(treeRows(nodes, {}).map((r) => r.path), ['src', 'README.md']);
  assert.deepEqual(
    treeRows(nodes, { src: true, 'src/a.rs': true }).map((r) => `${r.depth}:${r.path}:${r.dir}:${r.open}`),
    ['0:src:true:true', '1:src/api:true:false', '1:src/a.rs:false:false', '1:src/b.rs:false:false', '0:README.md:false:false'],
  );
}
console.log('code ok');

{
  const {
    cronPreset, timeZones, scheduleVarOps, pipelineStages, downstreamLink, successRate, testTime, sortCases, testSummaryText, envFolders, pathCrumbs, safeHttpUrl,
  } = await import('../src/ci.js');
  assert.equal(cronPreset('0 0 * * *'), 'daily');
  assert.equal(cronPreset(' 0  0 * * 0 '), 'weekly');
  assert.equal(cronPreset('0 0 1 * *'), 'monthly');
  assert.equal(cronPreset('*/5 * * * *'), 'custom');
  assert.equal(cronPreset(''), 'custom');
  const tz = timeZones('Asia/Calcutta', '');
  assert.ok(tz.includes('UTC') && tz.includes('Asia/Calcutta') && !tz.includes(''));
  assert.equal(tz.length, new Set(tz).size);

  const before = [{ key: 'A', value: '1', variable_type: 'env_var' }, { key: 'B', value: '2', variable_type: 'env_var' }, { key: 'C', value: '3', variable_type: 'file' }];
  const after = [
    { key: 'A', value: '1', variable_type: 'env_var' }, // unchanged
    { key: 'B', value: '2', variable_type: 'file' }, // type changed
    { key: ' D ', value: '3', variable_type: 'file' }, // C renamed to D (trimmed)
    { key: '  ', value: 'x', variable_type: 'env_var' }, // empty row
  ];
  assert.deepEqual(scheduleVarOps(before, after), [
    { method: 'del', key: 'C' },
    { method: 'put', key: 'B', body: { value: '2', variable_type: 'file' } },
    { method: 'post', key: 'D', body: { key: 'D', value: '3', variable_type: 'file' } },
  ]);
  assert.deepEqual(scheduleVarOps([], []), []);

  const st = pipelineStages(
    [{ id: 3, stage: 'test', name: 't' }, { id: 1, stage: 'build', name: 'b' }, { id: 6, stage: 'deploy', name: 'd' }],
    [{ id: 4, stage: 'test', name: 'child' }, { id: 7, stage: 'downstream', name: 'x' }],
  );
  assert.deepEqual(st.map((s) => s.name), ['build', 'test', 'deploy', 'downstream']);
  assert.deepEqual(st[1].jobs.map((j) => [j.name, Boolean(j.bridge)]), [['t', false], ['child', true]]);
  assert.deepEqual(pipelineStages([], []), []);

  assert.deepEqual(downstreamLink({ project_id: 1, web_url: 'https://git.example.com/a/b/-/pipelines/9' }, 1), { to: '/a/b/-/pipelines/9', project: null });
  assert.deepEqual(downstreamLink({ project_id: 2, web_url: 'https://git.example.com/g/sub/other/-/pipelines/5' }, 1), { to: '/g/sub/other/-/pipelines/5', project: 'g/sub/other' });

  assert.equal(successRate(10, 7, 2), 87.5);
  assert.equal(successRate(3, 1, 0), 33.33);
  assert.equal(successRate(2, 0, 2), 0);
  assert.equal(successRate(0, 0, 0), 0);
  assert.equal(testTime(0), '0ms');
  assert.equal(testTime(0.0042), '4ms');
  assert.equal(testTime(1.234), '1.23s');
  assert.equal(testTime(125.9), '2m 5s');
  const cases = sortCases([{ n: 1, status: 'success' }, { n: 2, status: 'skipped' }, { n: 3, status: 'error' }, { n: 4, status: 'failed' }, { n: 5, status: 'success' }]);
  assert.deepEqual(cases.map((c) => c.n), [4, 3, 2, 1, 5]);

  const f = (name) => ({ suite: 's', classname: 'c', name });
  assert.equal(testSummaryText({ new_failures: [f(1), f(2)], resolved_failures: [f(3)], existing_failures: [f(4), f(5), f(6)] }), '2 new failures, 1 fixed, 3 existing');
  assert.equal(testSummaryText({ new_failures: [f(1)], resolved_failures: [], existing_failures: [] }), '1 new failure');
  assert.equal(testSummaryText({ new_failures: [], resolved_failures: [], existing_failures: [] }), 'no changed test results');

  const envs = ['production', 'review/a', 'review/b', 'staging', 'review2/x/y'].map((name) => ({ name }));
  assert.deepEqual(envFolders(envs).map((r) => (r.folder ? `${r.folder}:${r.envs.map((e) => e.name).join(',')}` : r.env.name)), [
    'production', 'review:review/a,review/b', 'staging', 'review2:review2/x/y',
  ]);
  assert.deepEqual(pathCrumbs('/out/sub/'), [{ name: 'out', path: 'out' }, { name: 'sub', path: 'out/sub' }]);
  assert.deepEqual(pathCrumbs(''), []);
  assert.equal(safeHttpUrl('https://x.example'), 'https://x.example');
  assert.equal(safeHttpUrl('HTTP://x'), 'HTTP://x');
  assert.equal(safeHttpUrl('javascript:alert(1)'), null);
  assert.equal(safeHttpUrl(null), null);
}
console.log('ci ok');

// Groups (E6.1): breadcrumbs of nested namespaces; wiki (E6.2) slugs, uploads, page tree; snippet (E6.3) file actions.
{
  const { GROUP_ROUTE, PROJECT_ROUTE, groupCrumbs, groupUrl, namespaceCrumbs } = await import('../src/paths.js');
  // The route patterns, matched by vue-router itself (router.js needs Vite, so a reduced table in its order).
  const require = createRequire(import.meta.url);
  const Vue = require('vue');
  const VueRouter = require('vue-router');
  Vue.use(VueRouter);
  const C = (name) => ({ name, render: () => null });
  const router = new VueRouter({
    mode: 'abstract',
    routes: [
      { path: '/groups/new', component: C('group-new') },
      { path: GROUP_ROUTE, component: C('group'), children: [{ path: '', component: C('overview') }, { path: '-/milestones/:iid(\\d+)', component: C('milestone') }, { path: '*', component: C('404') }] },
      { path: '/:user', component: C('user') },
      {
        path: PROJECT_ROUTE,
        component: C('project'),
        children: [
          { path: '', component: C('overview') },
          { path: '-/tree/:refpath(.*)', component: C('tree') },
          { path: '-/wikis/:slug(.+)/edit', component: C('wiki-edit') },
          { path: '-/wikis/:slug(.+)', component: C('wiki') },
          { path: '*', component: C('404') },
        ],
      },
    ],
  });
  const route = (path) => {
    const m = router.match(path);
    return [m.matched.map((r) => r.components.default.name).join('>'), { ...m.params }];
  };
  assert.deepEqual(route('/alice'), ['user', { user: 'alice' }]);
  assert.deepEqual(route('/alice/demo-app'), ['project>overview', { namespace: 'alice', project: 'demo-app' }]);
  assert.deepEqual(route('/acme/tools/cli'), ['project>overview', { namespace: 'acme/tools', project: 'cli' }]);
  assert.deepEqual(route('/acme/tools/cli/-/tree/main/src/a.rs'), ['project>tree', { namespace: 'acme/tools', project: 'cli', refpath: 'main/src/a.rs' }]);
  assert.deepEqual(route('/a/b/c/d/e/f/g/h/p/-/wikis/docs/Setup/edit'), ['project>wiki-edit', { namespace: 'a/b/c/d/e/f/g/h', project: 'p', slug: 'docs/Setup' }]);
  assert.deepEqual(route('/acme/tools/cli/-/wikis/docs/Setup'), ['project>wiki', { namespace: 'acme/tools', project: 'cli', slug: 'docs/Setup' }]);
  assert.deepEqual(route('/acme/tools/cli/-/nope'), ['project>404', { namespace: 'acme/tools', project: 'cli', pathMatch: '-/nope' }]);
  assert.deepEqual(route('/groups/acme/tools'), ['group>overview', { group: 'acme/tools' }]);
  assert.deepEqual(route('/groups/acme/tools/-/milestones/3'), ['group>milestone', { group: 'acme/tools', iid: '3' }]);
  assert.deepEqual(route('/groups/new'), ['group-new', {}]);

  assert.equal(groupUrl({ full_path: 'acme/tools' }, '/-/issues'), '/groups/acme/tools/-/issues');
  assert.deepEqual(groupCrumbs('acme/tools', 'Acme / Dev Tools'), [{ text: 'Acme', to: '/groups/acme' }, { text: 'Dev Tools', to: '/groups/acme/tools' }]);
  assert.deepEqual(groupCrumbs('acme/tools', 'Acme'), [{ text: 'acme', to: '/groups/acme' }, { text: 'tools', to: '/groups/acme/tools' }]);
  const nested = { path_with_namespace: 'acme/tools/cli', name_with_namespace: 'Acme / Tools / CLI', namespace: { kind: 'group', full_path: 'acme/tools' } };
  assert.deepEqual(namespaceCrumbs(nested), [{ text: 'Acme', to: '/groups/acme' }, { text: 'Tools', to: '/groups/acme/tools' }]);
  assert.deepEqual(namespaceCrumbs({ path_with_namespace: 'alice/demo', name_with_namespace: 'Alice / demo', namespace: { kind: 'user', full_path: 'alice' } }), [{ text: 'alice', to: '/alice' }]);
  assert.deepEqual(namespaceCrumbs({ path_with_namespace: 'alice/demo' }), [{ text: 'alice', to: '/alice' }]);

  const { wikiApi, wikiSlug, wikiTitle, wikiUploads, wikiTree, wikiUrl } = await import('../src/wiki.js');
  const proj = { id: 7, path_with_namespace: 'acme/tools/cli' };
  assert.equal(wikiApi(proj, 'docs/My page'), '/projects/7/wikis/docs%2FMy%20page');
  assert.equal(wikiApi(proj), '/projects/7/wikis');
  assert.equal(wikiUrl(proj, 'docs/a#b', '/edit'), '/acme/tools/cli/-/wikis/docs/a%23b/edit');
  assert.equal(wikiSlug(' docs/Getting Started '), 'docs/Getting-Started');
  assert.equal(wikiSlug('/home/'), 'home');
  assert.equal(wikiTitle('docs/Getting-Started'), 'Getting Started');
  assert.equal(wikiSlug('docs/Getting-Started'.replace(/-/g, ' ')), 'docs/Getting-Started'); // the edit form's title round-trips
  const base = '/-/projects/7/wikis/-/raw/';
  assert.equal(
    wikiUploads('<p><img src="uploads/ab/x.png" alt="x"> <a href="./uploads/cd/f.pdf">f</a> <a href="/uploads/z">s</a> <a href="https://e.x/uploads/q">e</a></p>', base),
    '<p><img src="/-/projects/7/wikis/-/raw/uploads/ab/x.png" alt="x"> <a href="/-/projects/7/wikis/-/raw/uploads/cd/f.pdf">f</a> <a href="/uploads/z">s</a> <a href="https://e.x/uploads/q">e</a></p>',
  );
  assert.deepEqual(wikiTree(['home', 'docs/Setup', 'docs', 'Docs-old', 'a/b/c']).map((r) => [r.depth, r.title, r.slug, r.dir]), [
    [0, 'a', null, true], [1, 'b', null, true], [2, 'c', 'a/b/c', false],
    [0, 'docs', 'docs', true], [1, 'Setup', 'docs/Setup', false],
    [0, 'Docs old', 'Docs-old', false],
    [0, 'home', 'home', false],
  ]);
  assert.deepEqual(wikiTree([]), []);

  const { snippetApi, snippetFileActions, snippetFileApi, snippetUrl } = await import('../src/snippets.js');
  assert.equal(snippetApi(null, 3, '/raw'), '/snippets/3/raw');
  assert.equal(snippetApi(proj), '/projects/7/snippets');
  assert.equal(snippetUrl(proj, 4, '/edit'), '/acme/tools/cli/-/snippets/4/edit');
  assert.equal(snippetUrl(null), '/-/snippets');
  assert.equal(snippetFileApi(proj, 4, 'src/a b.rs'), '/projects/7/snippets/4/files/main/src%2Fa%20b.rs/raw');
  const loaded = [{ path: 'a.rs', content: 'A' }, { path: 'b.md', content: 'B' }, { path: 'c.txt', content: 'C' }];
  assert.deepEqual(snippetFileActions(loaded, loaded.map((f) => ({ ...f, original: f.path }))), []);
  assert.deepEqual(
    snippetFileActions(loaded, [
      { path: 'a2.rs', content: 'A', original: 'a.rs' }, // renamed only
      { path: 'b.md', content: 'B2', original: 'b.md' }, // edited
      { path: 'a.rs', content: 'new', original: null }, // new file with the old name of a renamed one
      { path: 'c.txt', content: 'C', original: null }, // c.txt deleted and created again
    ]),
    [
      { action: 'delete', file_path: 'c.txt' },
      { action: 'move', previous_path: 'a.rs', file_path: 'a2.rs' },
      { action: 'update', file_path: 'b.md', content: 'B2' },
      { action: 'create', file_path: 'a.rs', content: 'new' },
      { action: 'create', file_path: 'c.txt', content: 'C' },
    ],
  );
  assert.deepEqual(snippetFileActions([{ path: 'x', content: '1' }], [{ path: 'y', content: '2', original: 'x' }]), [{ action: 'move', previous_path: 'x', file_path: 'y', content: '2' }]);
}
console.log('groups, wiki, snippets ok');

// Package and container registry (E6.4, E6.5): download links and usage instructions per type.
{
  const { packageFileUrl, packageInstructions, packageTypeName, registryCommands } = await import('../src/packages.js');
  const npm = { package_type: 'npm', name: '@acme/hello', version: '1.0.0' };
  assert.equal(packageFileUrl(7, npm, 'hello-1.0.0.tgz'), '/api/v4/projects/7/packages/npm/%40acme%2Fhello/-/hello-1.0.0.tgz');
  assert.equal(packageFileUrl(7, { package_type: 'generic', name: 'tool', version: '1.2' }, 'a b.bin'), '/api/v4/projects/7/packages/generic/tool/1.2/a%20b.bin');
  assert.equal(packageFileUrl(7, { package_type: 'nuget', name: 'My.Lib', version: '1.0.0-Beta' }, 'my.lib.1.0.0-beta.nupkg'), '/api/v4/projects/7/packages/nuget/download/my.lib/1.0.0-beta/my.lib.1.0.0-beta.nupkg');
  assert.equal(packageFileUrl(7, { package_type: 'cargo', name: 'demo', version: '0.1.0' }, 'demo-0.1.0.crate'), '/api/v4/projects/7/packages/cargo/api/v1/crates/demo/0.1.0/download');
  assert.equal(packageFileUrl(7, { package_type: 'maven', name: 'x', version: '1' }, 'x'), null);
  assert.equal(packageTypeName('nuget'), 'NuGet');
  const at = { origin: 'https://git.example.com:8443', projectId: 7, rootNamespace: 'acme', username: 'alice' };
  const [npmrc, install] = packageInstructions('npm', at, npm);
  assert.equal(npmrc.code, '@acme:registry=https://git.example.com:8443/api/v4/projects/7/packages/npm/\n//git.example.com:8443/api/v4/projects/7/packages/npm/:_authToken=<token>');
  assert.equal(install.code, 'npm install @acme/hello@1.0.0');
  assert.ok(packageInstructions('npm', at, { ...npm, name: 'plain' })[0].code.startsWith('@acme:registry=')); // unscoped: the root namespace
  assert.equal(packageInstructions('generic', { ...at, fileName: 'f.bin' }, { name: 'tool', version: '1.2' })[0].code, 'curl --header "PRIVATE-TOKEN: <token>" --upload-file f.bin "https://git.example.com:8443/api/v4/projects/7/packages/generic/tool/1.2/f.bin"');
  assert.ok(packageInstructions('generic', at)[1].code.endsWith('/generic/<name>/<version>/file.bin"')); // empty state: placeholders
  assert.equal(packageInstructions('nuget', at, { name: 'My.Lib', version: '1.0.0' })[0].code, 'dotnet nuget add source "https://git.example.com:8443/api/v4/projects/7/packages/nuget/index.json" --name gitrs --username alice --password <token>');
  const cargo = packageInstructions('cargo', at, { name: 'demo', version: '0.1.0' });
  assert.ok(cargo[0].code.includes('index = "sparse+https://git.example.com:8443/api/v4/projects/7/packages/cargo/"') && cargo[0].code.includes('global-credential-providers = ["cargo:token"]'));
  assert.equal(cargo[2].code, 'cargo add demo@0.1.0 --registry gitrs');
  assert.deepEqual(packageInstructions('maven', at), []);
  const docker = registryCommands('registry.example.com:5050/acme/tools/cli');
  assert.equal(docker[0].code, 'docker login registry.example.com:5050');
  assert.equal(docker[1].code, 'docker build -t registry.example.com:5050/acme/tools/cli .\ndocker push registry.example.com:5050/acme/tools/cli');
}
console.log('packages ok');
