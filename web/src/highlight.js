import hljs from 'highlight.js/lib/core';

// Each grammar is its own lazily loaded chunk.
export const LANGS = {
  ada: () => import('highlight.js/lib/languages/ada'),
  apache: () => import('highlight.js/lib/languages/apache'),
  applescript: () => import('highlight.js/lib/languages/applescript'),
  asciidoc: () => import('highlight.js/lib/languages/asciidoc'),
  autohotkey: () => import('highlight.js/lib/languages/autohotkey'),
  awk: () => import('highlight.js/lib/languages/awk'),
  bash: () => import('highlight.js/lib/languages/bash'),
  c: () => import('highlight.js/lib/languages/c'),
  capnproto: () => import('highlight.js/lib/languages/capnproto'),
  clojure: () => import('highlight.js/lib/languages/clojure'),
  cmake: () => import('highlight.js/lib/languages/cmake'),
  coffeescript: () => import('highlight.js/lib/languages/coffeescript'),
  cpp: () => import('highlight.js/lib/languages/cpp'),
  crystal: () => import('highlight.js/lib/languages/crystal'),
  csharp: () => import('highlight.js/lib/languages/csharp'),
  css: () => import('highlight.js/lib/languages/css'),
  d: () => import('highlight.js/lib/languages/d'),
  dart: () => import('highlight.js/lib/languages/dart'),
  delphi: () => import('highlight.js/lib/languages/delphi'),
  diff: () => import('highlight.js/lib/languages/diff'),
  django: () => import('highlight.js/lib/languages/django'),
  dockerfile: () => import('highlight.js/lib/languages/dockerfile'),
  dos: () => import('highlight.js/lib/languages/dos'),
  dts: () => import('highlight.js/lib/languages/dts'),
  elixir: () => import('highlight.js/lib/languages/elixir'),
  elm: () => import('highlight.js/lib/languages/elm'),
  erb: () => import('highlight.js/lib/languages/erb'),
  erlang: () => import('highlight.js/lib/languages/erlang'),
  fortran: () => import('highlight.js/lib/languages/fortran'),
  fsharp: () => import('highlight.js/lib/languages/fsharp'),
  gherkin: () => import('highlight.js/lib/languages/gherkin'),
  glsl: () => import('highlight.js/lib/languages/glsl'),
  go: () => import('highlight.js/lib/languages/go'),
  graphql: () => import('highlight.js/lib/languages/graphql'),
  groovy: () => import('highlight.js/lib/languages/groovy'),
  haml: () => import('highlight.js/lib/languages/haml'),
  handlebars: () => import('highlight.js/lib/languages/handlebars'),
  haskell: () => import('highlight.js/lib/languages/haskell'),
  haxe: () => import('highlight.js/lib/languages/haxe'),
  http: () => import('highlight.js/lib/languages/http'),
  ini: () => import('highlight.js/lib/languages/ini').then((m) => ({ default: (h) => fixLiterals(m.default(h)) })),
  java: () => import('highlight.js/lib/languages/java'),
  javascript: () => import('highlight.js/lib/languages/javascript'),
  json: () => import('highlight.js/lib/languages/json'),
  julia: () => import('highlight.js/lib/languages/julia'),
  kotlin: () => import('highlight.js/lib/languages/kotlin'),
  latex: () => import('highlight.js/lib/languages/latex'),
  less: () => import('highlight.js/lib/languages/less'),
  lisp: () => import('highlight.js/lib/languages/lisp'),
  llvm: () => import('highlight.js/lib/languages/llvm'),
  lua: () => import('highlight.js/lib/languages/lua'),
  makefile: () => import('highlight.js/lib/languages/makefile'),
  markdown: () => import('highlight.js/lib/languages/markdown'),
  nginx: () => import('highlight.js/lib/languages/nginx'),
  nim: () => import('highlight.js/lib/languages/nim'),
  nix: () => import('highlight.js/lib/languages/nix'),
  nsis: () => import('highlight.js/lib/languages/nsis'),
  objectivec: () => import('highlight.js/lib/languages/objectivec'),
  ocaml: () => import('highlight.js/lib/languages/ocaml'),
  openscad: () => import('highlight.js/lib/languages/openscad'),
  perl: () => import('highlight.js/lib/languages/perl'),
  php: () => import('highlight.js/lib/languages/php'),
  powershell: () => import('highlight.js/lib/languages/powershell'),
  processing: () => import('highlight.js/lib/languages/processing'),
  properties: () => import('highlight.js/lib/languages/properties'),
  protobuf: () => import('highlight.js/lib/languages/protobuf'),
  puppet: () => import('highlight.js/lib/languages/puppet'),
  python: () => import('highlight.js/lib/languages/python'),
  qml: () => import('highlight.js/lib/languages/qml'),
  r: () => import('highlight.js/lib/languages/r'),
  reasonml: () => import('highlight.js/lib/languages/reasonml'),
  ruby: () => import('highlight.js/lib/languages/ruby'),
  rust: () => import('highlight.js/lib/languages/rust'),
  scala: () => import('highlight.js/lib/languages/scala'),
  scheme: () => import('highlight.js/lib/languages/scheme'),
  scss: () => import('highlight.js/lib/languages/scss'),
  sml: () => import('highlight.js/lib/languages/sml'),
  sql: () => import('highlight.js/lib/languages/sql'),
  stylus: () => import('highlight.js/lib/languages/stylus'),
  swift: () => import('highlight.js/lib/languages/swift'),
  tcl: () => import('highlight.js/lib/languages/tcl'),
  thrift: () => import('highlight.js/lib/languages/thrift'),
  twig: () => import('highlight.js/lib/languages/twig'),
  typescript: () => import('highlight.js/lib/languages/typescript'),
  uci: async () => ({ default: uci }),
  vala: () => import('highlight.js/lib/languages/vala'),
  vbnet: () => import('highlight.js/lib/languages/vbnet'),
  vbscript: () => import('highlight.js/lib/languages/vbscript'),
  verilog: () => import('highlight.js/lib/languages/verilog'),
  vhdl: () => import('highlight.js/lib/languages/vhdl'),
  vim: () => import('highlight.js/lib/languages/vim'),
  wasm: () => import('highlight.js/lib/languages/wasm'),
  x86asm: () => import('highlight.js/lib/languages/x86asm'),
  xml: () => import('highlight.js/lib/languages/xml'),
  xquery: () => import('highlight.js/lib/languages/xquery'),
  yaml: () => import('highlight.js/lib/languages/yaml'),
};

// OpenWrt's UCI configuration (/etc/config/*), which highlight.js has no grammar for:
// `config <type> ['name']`, then `option <name> <value>` and `list <name> <value>` lines.
function uci(hljs) {
  return {
    name: 'UCI',
    contains: [
      hljs.HASH_COMMENT_MODE,
      { scope: 'string', begin: /'/, end: /'/ },
      { scope: 'string', begin: /"/, end: /"/, contains: [hljs.BACKSLASH_ESCAPE] },
      { match: [/^\s*/, /config|package/, /[ \t]+/, /[\w-]+/], scope: { 2: 'keyword', 4: 'section' } },
      { match: [/^\s*/, /option|list/, /[ \t]+/, /[\w-]+/], scope: { 2: 'keyword', 4: 'attr' } },
      { scope: 'number', match: /\b\d+\b/ },
    ],
  };
}

// highlight.js' INI literals lack a group (`\bon|off|…|no\b`): `on` matched inside `online`.
function fixLiterals(mode, seen = new Set()) {
  if (!mode || typeof mode !== 'object' || seen.has(mode)) return mode;
  seen.add(mode);
  if (mode.className === 'literal') mode.begin = /\b(on|off|true|false|yes|no)\b/;
  Object.values(mode).forEach((m) => fixLiterals(m, seen));
  return mode;
}

export const EXT = {
  sh: 'bash', bash: 'bash', zsh: 'bash', ksh: 'bash', fish: 'bash', bats: 'bash', ebuild: 'bash',
  c: 'c', h: 'c', clj: 'clojure', cljs: 'clojure', cljc: 'clojure', edn: 'clojure', cmake: 'cmake',
  cc: 'cpp', cpp: 'cpp', cxx: 'cpp', hpp: 'cpp', hh: 'cpp', hxx: 'cpp', inl: 'cpp', ipp: 'cpp', ino: 'cpp',
  cs: 'csharp', css: 'css', dart: 'dart', diff: 'diff', patch: 'diff', rej: 'diff', dockerfile: 'dockerfile',
  ex: 'elixir', exs: 'elixir', erl: 'erlang', hrl: 'erlang', go: 'go', graphql: 'graphql', gql: 'graphql',
  groovy: 'groovy', gradle: 'groovy', hs: 'haskell',
  ini: 'ini', toml: 'ini', cfg: 'ini', conf: 'ini', editorconfig: 'ini', java: 'java',
  js: 'javascript', mjs: 'javascript', cjs: 'javascript', jsx: 'javascript',
  json: 'json', jsonc: 'json', json5: 'json', geojson: 'json', webmanifest: 'json', ipynb: 'json', map: 'json',
  kt: 'kotlin', kts: 'kotlin', tex: 'latex', sty: 'latex', cls: 'latex', lua: 'lua',
  mk: 'makefile', mak: 'makefile', md: 'markdown', markdown: 'markdown', mdx: 'markdown',
  nix: 'nix', ml: 'ocaml', mli: 'ocaml', pl: 'perl', pm: 'perl', php: 'php',
  ps1: 'powershell', psm1: 'powershell', psd1: 'powershell', properties: 'properties', proto: 'protobuf',
  py: 'python', pyi: 'python', pyw: 'python', bzl: 'python', bazel: 'python',
  r: 'r', rb: 'ruby', rake: 'ruby', gemspec: 'ruby', podspec: 'ruby', ru: 'ruby', rs: 'rust',
  scala: 'scala', sc: 'scala', sbt: 'scala', scss: 'scss', sass: 'scss', sql: 'sql', psql: 'sql', ddl: 'sql',
  swift: 'swift', ts: 'typescript', tsx: 'typescript', mts: 'typescript', cts: 'typescript', vim: 'vim',
  html: 'xml', htm: 'xml', xhtml: 'xml', xml: 'xml', svg: 'xml', vue: 'xml', xsd: 'xml', xsl: 'xml',
  xslt: 'xml', xaml: 'xml', csproj: 'xml', plist: 'xml', yml: 'yaml', yaml: 'yaml',
  adb: 'ada', ads: 'ada', applescript: 'applescript', adoc: 'asciidoc', asciidoc: 'asciidoc',
  ahk: 'autohotkey', awk: 'awk', capnp: 'capnproto', coffee: 'coffeescript', cr: 'crystal', d: 'd',
  pas: 'delphi', dpr: 'delphi', jinja: 'django', jinja2: 'django', j2: 'django', bat: 'dos', cmd: 'dos',
  dts: 'dts', dtsi: 'dts', elm: 'elm', erb: 'erb', f: 'fortran', f90: 'fortran', f95: 'fortran',
  for: 'fortran', fs: 'fsharp', fsi: 'fsharp', fsx: 'fsharp', feature: 'gherkin', glsl: 'glsl',
  vert: 'glsl', frag: 'glsl', haml: 'haml', hbs: 'handlebars', handlebars: 'handlebars',
  mustache: 'handlebars', hx: 'haxe', http: 'http', jl: 'julia', less: 'less', lisp: 'lisp', cl: 'lisp',
  el: 'lisp', ll: 'llvm', nim: 'nim', nsi: 'nsis', nsh: 'nsis', m: 'objectivec', mm: 'objectivec',
  scad: 'openscad', pde: 'processing', pp: 'puppet', qml: 'qml', re: 'reasonml', rei: 'reasonml',
  scm: 'scheme', ss: 'scheme', rkt: 'scheme', sml: 'sml', styl: 'stylus', tcl: 'tcl', thrift: 'thrift',
  twig: 'twig', vala: 'vala', vb: 'vbnet', vbs: 'vbscript', v: 'verilog', sv: 'verilog', svh: 'verilog',
  vhd: 'vhdl', vhdl: 'vhdl', wat: 'wasm', asm: 'x86asm', s: 'x86asm', nasm: 'x86asm', xq: 'xquery',
  xquery: 'xquery',
};
export const NAMES = {
  dockerfile: 'dockerfile', containerfile: 'dockerfile', makefile: 'makefile', gnumakefile: 'makefile',
  justfile: 'makefile', 'cmakelists.txt': 'cmake', gemfile: 'ruby', rakefile: 'ruby', vagrantfile: 'ruby',
  brewfile: 'ruby', podfile: 'ruby', fastfile: 'ruby', jenkinsfile: 'groovy', tiltfile: 'python',
  '.bashrc': 'bash', '.bash_profile': 'bash', '.profile': 'bash', '.zshrc': 'bash', '.envrc': 'bash',
  pkgbuild: 'bash', apkbuild: 'bash', '.gitconfig': 'ini', '.gitmodules': 'ini', '.vimrc': 'vim',
  'nginx.conf': 'nginx', '.htaccess': 'apache', 'httpd.conf': 'apache', 'apache2.conf': 'apache',
};
// Interpreter of a `#!` line.
export const INTERP = {
  sh: 'bash', bash: 'bash', zsh: 'bash', ksh: 'bash', dash: 'bash', ash: 'bash', fish: 'bash',
  python: 'python', node: 'javascript', nodejs: 'javascript', bun: 'javascript', deno: 'typescript',
  ruby: 'ruby', perl: 'perl', php: 'php', lua: 'lua', rscript: 'r', pwsh: 'powershell', make: 'makefile',
  groovy: 'groovy', elixir: 'elixir', swift: 'swift', julia: 'julia', tclsh: 'tcl', awk: 'awk', gawk: 'awk',
};

// The format the start of the text shows, for names that say nothing: unit files, dotfiles, scripts
// without an extension. Also runs on diff hunks, which may hold a few lines only.
function sniff(code) {
  const head = code.slice(0, 4000);
  const bang = /^#!\s*(.*)/.exec(head);
  if (bang) {
    const cmd = bang[1].split(/\s+/).map((w) => w.split('/').pop()).find((w) => w && w !== 'env' && !w.startsWith('-'));
    return INTERP[(cmd || '').toLowerCase().replace(/[\d.]+$/, '')] || null;
  }
  if (/^\s*<\?php/.test(head)) return 'php';
  if (/^\s*<[?!a-zA-Z]/.test(head)) return 'xml';
  if (/^\s*[{[]/.test(head) && /(^|[{,[])\s*"[^"\n]*"\s*:/m.test(head)) return 'json';
  if (/^(diff --git |@@ -\d|--- .*\n\+\+\+ )/m.test(head)) return 'diff';
  if (/^FROM\s+\S/m.test(head) && /^(RUN|COPY|CMD|ENTRYPOINT|ADD|WORKDIR)\s/m.test(head)) return 'dockerfile';
  if (/^[\w.%/-]+:.*\n\t\S/m.test(head)) return 'makefile';
  const lines = head.split('\n').map((l) => l.trim()).filter((l) => l && !/^[#;]/.test(l));
  const share = (re) => lines.filter((l) => re.test(l)).length / lines.length;
  // Sections make it certain; without them (an env file, a hunk) nearly every line must assign.
  const sections = lines.some((l) => /^\[.+\]$/.test(l));
  if (share(/^(\[.+\]|[\w.-]+\s*=.*)$/) >= (sections ? 0.6 : 0.9)) return 'ini';
  if (share(/^(---|-( .*)?|[\w."'/-]+:(\s.*)?)$/) >= 0.8) return 'yaml';
  if (lines.some((l) => /^config\s+\S/.test(l)) && share(/^((config|package)\s+\S|(option|list)\s+\S+\s+\S)/) >= 0.8) return 'uci';
  return null;
}

export function languageFor(path, code = '') {
  const name = path.split('/').pop().toLowerCase();
  const ext = name.includes('.') ? name.split('.').pop() : '';
  return NAMES[name] || EXT[ext] || sniff(code);
}

// Highlighted HTML (escaped by highlight.js), or null when the language is unknown.
export async function highlight(code, path) {
  const lang = languageFor(path, code);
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
