// The symbol of @gitlab/svgs' file_icons sprite that suits a file name.
const NAMES = {
  dockerfile: 'docker', containerfile: 'docker', '.dockerignore': 'docker', '.containerignore': 'docker',
  'compose.yml': 'docker', 'compose.yaml': 'docker', 'docker-compose.yml': 'docker', 'docker-compose.yaml': 'docker',
  '.gitignore': 'git', '.gitattributes': 'git', '.gitmodules': 'git', '.gitkeep': 'git', '.mailmap': 'git',
  '.gitlab-ci.yml': 'gitlab', 'package.json': 'nodejs', 'package-lock.json': 'nodejs', '.nvmrc': 'nodejs',
  '.npmrc': 'npm', '.npmignore': 'npm', 'yarn.lock': 'yarn', '.yarnrc': 'yarn', 'cargo.toml': 'rust',
  'go.mod': 'go', 'go.sum': 'go', gemfile: 'ruby', rakefile: 'ruby', makefile: 'settings',
  gnumakefile: 'settings', justfile: 'settings', 'cmakelists.txt': 'cmake', jenkinsfile: 'jenkins',
  '.editorconfig': 'editorconfig', '.browserslistrc': 'browserlist', '.travis.yml': 'travis',
  'favicon.ico': 'favicon', procfile: 'heroku', 'firebase.json': 'firebase', authors: 'credits',
  credits: 'credits', codeowners: 'credits',
};
// Checked in order, on the lowercase name.
const PATTERNS = [
  [/^readme(\.|$)/, 'readme'], [/^(licen[sc]e|copying|notice)(\.|-|$)/, 'certificate'],
  [/^changelog(\.|$)/, 'changelog'], [/^contributing(\.|$)/, 'contributing'],
  [/^code_of_conduct(\.|$)/, 'conduct'], [/^todo(\.|$)/, 'todo'], [/^(docker|container)file\./, 'docker'],
  [/^\.env(\.|$)/, 'tune'], [/^\.?eslint/, 'eslint'], [/^\.?prettier/, 'prettier'],
  [/^(\.babelrc|babel\.config\.)/, 'babel'], [/^\.?stylelint/, 'stylelint'], [/^webpack\./, 'webpack'],
  [/^rollup\.config\./, 'rollup'], [/^postcss\.config\./, 'postcss'], [/^gulpfile\./, 'gulp'],
  [/\.d\.[cm]?ts$/, 'typescript-def'], [/\.(test|spec)\.[cm]?js$/, 'test-js'],
  [/\.(test|spec)\.[jt]sx$/, 'test-jsx'], [/\.(test|spec)\.[cm]?ts$/, 'test-ts'],
  [/\.js\.map$/, 'javascript-map'], [/\.css\.map$/, 'css-map'],
];
const EXT = {};
// Each symbol with the extensions it stands for.
Object.entries({
  rust: 'rs', go: 'go', python: 'py pyi pyw ipynb', javascript: 'js mjs cjs', react: 'jsx tsx',
  typescript: 'ts mts cts', vue: 'vue', html: 'html htm xhtml', css: 'css', sass: 'scss sass', less: 'less',
  stylus: 'styl', json: 'json jsonc json5 webmanifest geojson', yaml: 'yml yaml',
  settings: 'toml ini cfg conf properties service container timer socket network volume mount target pod kube desktop',
  tune: 'env', markdown: 'md markdown', mdx: 'mdx', document: 'txt rst adoc asciidoc', pdf: 'pdf',
  word: 'doc docx odt rtf', powerpoint: 'ppt pptx odp', table: 'xls xlsx ods csv tsv',
  image: 'png jpg jpeg gif webp bmp ico svg avif tif tiff', audio: 'mp3 wav flac ogg m4a opus',
  video: 'mp4 mkv mov webm avi', zip: 'zip tar gz tgz bz2 xz zst 7z rar jar war', font: 'ttf otf woff woff2 eot',
  console: 'sh bash zsh fish ksh bats bat cmd', powershell: 'ps1 psm1 psd1', c: 'c', h: 'h', cpp: 'cc cpp cxx',
  hpp: 'hpp hh hxx', csharp: 'cs', visualstudio: 'sln csproj vbproj fsproj', java: 'java class', kotlin: 'kt kts',
  swift: 'swift', ruby: 'rb erb gemspec rake', perl: 'pl pm', lua: 'lua', r: 'r', julia: 'jl', dart: 'dart',
  elixir: 'ex exs', erlang: 'erl hrl', haskell: 'hs', ocaml: 'ml mli', fsharp: 'fs fsi fsx',
  clojure: 'clj cljs cljc edn', elm: 'elm', nim: 'nim', nix: 'nix', crystal: 'cr', haxe: 'hx', solidity: 'sol',
  terraform: 'tf tfvars hcl', opentofu: 'tofu', database: 'sql sqlite db', graphql: 'graphql gql',
  xml: 'xml xsd xsl xslt plist', xaml: 'xaml', tex: 'tex sty cls bib', lock: 'lock', log: 'log',
  key: 'key pem pub gpg asc p12', certificate: 'crt cer', exe: 'exe dll msi bin', lib: 'so a o lib',
  gradle: 'gradle', groovy: 'groovy', cmake: 'cmake', coffee: 'coffee', handlebars: 'hbs handlebars mustache',
  twig: 'twig', haml: 'haml', pug: 'pug jade', slim: 'slim', astro: 'astro', verilog: 'v sv svh',
  assembly: 'asm s', arduino: 'ino', autohotkey: 'ahk', applescript: 'applescript', actionscript: 'as',
  http: 'http rest', url: 'url webloc', email: 'eml msg', cucumber: 'feature', robot: 'robot',
  mathematica: 'wl nb', cuda: 'cu cuh', puppet: 'pp', purescript: 'purs', reason: 're rei',
  livescript: 'ls', sbt: 'sbt', nunjucks: 'njk', smarty: 'tpl',
}).forEach(([icon, exts]) => exts.split(' ').forEach((e) => { EXT[e] = icon; }));

export const FILE_ICONS = new Set([...Object.values(NAMES), ...PATTERNS.map((p) => p[1]), ...Object.values(EXT), 'file']);

export function fileIcon(path) {
  const name = path.split('/').pop().toLowerCase();
  const pattern = PATTERNS.find(([re]) => re.test(name));
  // A name without a dot has no extension: `c` or `network` are not a C source or a unit file.
  return NAMES[name] || (pattern && pattern[1]) || (name.includes('.') && EXT[name.split('.').pop()]) || 'file';
}
