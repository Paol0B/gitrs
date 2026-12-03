import hljs from 'highlight.js/lib/core';

// Each grammar is its own lazily loaded chunk.
const LANGS = {
  bash: () => import('highlight.js/lib/languages/bash'),
  c: () => import('highlight.js/lib/languages/c'),
  clojure: () => import('highlight.js/lib/languages/clojure'),
  cmake: () => import('highlight.js/lib/languages/cmake'),
  cpp: () => import('highlight.js/lib/languages/cpp'),
  csharp: () => import('highlight.js/lib/languages/csharp'),
  css: () => import('highlight.js/lib/languages/css'),
  dart: () => import('highlight.js/lib/languages/dart'),
  diff: () => import('highlight.js/lib/languages/diff'),
  dockerfile: () => import('highlight.js/lib/languages/dockerfile'),
  elixir: () => import('highlight.js/lib/languages/elixir'),
  erlang: () => import('highlight.js/lib/languages/erlang'),
  go: () => import('highlight.js/lib/languages/go'),
  graphql: () => import('highlight.js/lib/languages/graphql'),
  groovy: () => import('highlight.js/lib/languages/groovy'),
  haskell: () => import('highlight.js/lib/languages/haskell'),
  ini: () => import('highlight.js/lib/languages/ini'),
  java: () => import('highlight.js/lib/languages/java'),
  javascript: () => import('highlight.js/lib/languages/javascript'),
  json: () => import('highlight.js/lib/languages/json'),
  kotlin: () => import('highlight.js/lib/languages/kotlin'),
  latex: () => import('highlight.js/lib/languages/latex'),
  lua: () => import('highlight.js/lib/languages/lua'),
  makefile: () => import('highlight.js/lib/languages/makefile'),
  markdown: () => import('highlight.js/lib/languages/markdown'),
  nginx: () => import('highlight.js/lib/languages/nginx'),
  nix: () => import('highlight.js/lib/languages/nix'),
  ocaml: () => import('highlight.js/lib/languages/ocaml'),
  perl: () => import('highlight.js/lib/languages/perl'),
  php: () => import('highlight.js/lib/languages/php'),
  powershell: () => import('highlight.js/lib/languages/powershell'),
  properties: () => import('highlight.js/lib/languages/properties'),
  protobuf: () => import('highlight.js/lib/languages/protobuf'),
  python: () => import('highlight.js/lib/languages/python'),
  r: () => import('highlight.js/lib/languages/r'),
  ruby: () => import('highlight.js/lib/languages/ruby'),
  rust: () => import('highlight.js/lib/languages/rust'),
  scala: () => import('highlight.js/lib/languages/scala'),
  scss: () => import('highlight.js/lib/languages/scss'),
  sql: () => import('highlight.js/lib/languages/sql'),
  swift: () => import('highlight.js/lib/languages/swift'),
  typescript: () => import('highlight.js/lib/languages/typescript'),
  vim: () => import('highlight.js/lib/languages/vim'),
  xml: () => import('highlight.js/lib/languages/xml'),
  yaml: () => import('highlight.js/lib/languages/yaml'),
};

const EXT = {
  sh: 'bash', bash: 'bash', zsh: 'bash', ksh: 'bash', c: 'c', h: 'c', clj: 'clojure', cljs: 'clojure',
  cmake: 'cmake', cc: 'cpp', cpp: 'cpp', cxx: 'cpp', hpp: 'cpp', hh: 'cpp', cs: 'csharp', css: 'css',
  dart: 'dart', diff: 'diff', patch: 'diff', ex: 'elixir', exs: 'elixir', erl: 'erlang', hrl: 'erlang',
  go: 'go', graphql: 'graphql', gql: 'graphql', groovy: 'groovy', gradle: 'groovy', hs: 'haskell',
  ini: 'ini', toml: 'ini', cfg: 'ini', conf: 'ini', editorconfig: 'ini', java: 'java',
  js: 'javascript', mjs: 'javascript', cjs: 'javascript', jsx: 'javascript', json: 'json',
  kt: 'kotlin', kts: 'kotlin', tex: 'latex', lua: 'lua', mk: 'makefile', md: 'markdown',
  markdown: 'markdown', nix: 'nix', ml: 'ocaml', mli: 'ocaml', pl: 'perl', pm: 'perl', php: 'php',
  ps1: 'powershell', properties: 'properties', proto: 'protobuf', py: 'python', pyi: 'python',
  r: 'r', rb: 'ruby', rake: 'ruby', gemspec: 'ruby', rs: 'rust', scala: 'scala', scss: 'scss',
  sql: 'sql', swift: 'swift', ts: 'typescript', tsx: 'typescript', mts: 'typescript', vim: 'vim',
  html: 'xml', htm: 'xml', xml: 'xml', svg: 'xml', vue: 'xml', xsd: 'xml', plist: 'xml',
  yml: 'yaml', yaml: 'yaml',
};
const NAMES = {
  dockerfile: 'dockerfile', containerfile: 'dockerfile', makefile: 'makefile', gnumakefile: 'makefile',
  'cmakelists.txt': 'cmake', gemfile: 'ruby', rakefile: 'ruby', jenkinsfile: 'groovy', '.bashrc': 'bash',
  '.profile': 'bash', '.gitconfig': 'ini', '.gitmodules': 'ini', 'nginx.conf': 'nginx',
};

export function languageFor(path) {
  const name = path.split('/').pop().toLowerCase();
  if (NAMES[name]) return NAMES[name];
  const ext = name.includes('.') ? name.split('.').pop() : '';
  return EXT[ext] || null;
}

// Highlighted HTML (escaped by highlight.js), or null when the language is unknown.
export async function highlight(code, path) {
  const lang = languageFor(path);
  if (!lang) return null;
  if (!hljs.getLanguage(lang)) hljs.registerLanguage(lang, (await LANGS[lang]()).default);
  return hljs.highlight(code, { language: lang, ignoreIllegals: true }).value;
}

const ENTITIES = { amp: '&', lt: '<', gt: '>', quot: '"', '#x27': "'", '#39': "'" };

// Splits highlight.js HTML (only <span class>, </span> and escaped text) into lines of
// {t: text, c: classes} segments, so code can be rendered as text nodes without v-html.
export function htmlToLines(html) {
  const lines = [[]];
  const stack = [];
  for (const m of html.matchAll(/<span class="([^"]*)">|<\/span>|([^<]+)/g)) {
    if (m[1] !== undefined) stack.push(m[1]);
    else if (m[2] === undefined) stack.pop();
    else {
      const text = m[2].replace(/&(amp|lt|gt|quot|#x27|#39);/g, (_, e) => ENTITIES[e]);
      text.split('\n').forEach((part, i) => {
        if (i) lines.push([]);
        if (part) lines[lines.length - 1].push({ t: part, c: stack.join(' ') });
      });
    }
  }
  return lines;
}

// Highlighted segments per line of `code`, or null when the language is unknown.
export async function highlightLines(code, path) {
  try {
    const html = await highlight(code, path);
    return html === null ? null : htmlToLines(html);
  } catch {
    return null;
  }
}
