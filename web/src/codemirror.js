// CodeMirror 6 behind components/CodeEditor.vue. Import this module lazily: it, and each language
// below, is its own chunk.
import { closeBrackets, closeBracketsKeymap } from '@codemirror/autocomplete';
import { defaultKeymap, history, historyKeymap, indentLess, indentMore } from '@codemirror/commands';
import {
  bracketMatching, foldGutter, foldKeymap, indentOnInput, indentUnit, StreamLanguage, syntaxHighlighting,
} from '@codemirror/language';
import { highlightSelectionMatches, searchKeymap } from '@codemirror/search';
import { Compartment, EditorState, Transaction } from '@codemirror/state';
import {
  crosshairCursor, drawSelection, EditorView, highlightActiveLine, highlightActiveLineGutter,
  highlightSpecialChars, keymap, lineNumbers, rectangularSelection,
} from '@codemirror/view';
import { tagHighlighter, tags as t } from '@lezer/highlight';

const mode = (load, name) => async () => StreamLanguage.define((await load())[name]);
const clike = (name) => mode(() => import('@codemirror/legacy-modes/mode/clike'), name);
const mllike = (name) => mode(() => import('@codemirror/legacy-modes/mode/mllike'), name);
const jinja = async () => (await import('@codemirror/lang-jinja')).jinja();
const cpp = async () => (await import('@codemirror/lang-cpp')).cpp();

// highlight.js language name (languageFor in highlight.js) -> CodeMirror language. A name that is
// not listed has no CodeMirror grammar and edits as plain text.
export const MODES = {
  bash: mode(() => import('@codemirror/legacy-modes/mode/shell'), 'shell'),
  c: cpp,
  clojure: mode(() => import('@codemirror/legacy-modes/mode/clojure'), 'clojure'),
  cmake: mode(() => import('@codemirror/legacy-modes/mode/cmake'), 'cmake'),
  coffeescript: mode(() => import('@codemirror/legacy-modes/mode/coffeescript'), 'coffeeScript'),
  cpp,
  crystal: mode(() => import('@codemirror/legacy-modes/mode/crystal'), 'crystal'),
  csharp: clike('csharp'),
  css: async () => (await import('@codemirror/lang-css')).css(),
  d: mode(() => import('@codemirror/legacy-modes/mode/d'), 'd'),
  dart: clike('dart'),
  delphi: mode(() => import('@codemirror/legacy-modes/mode/pascal'), 'pascal'),
  diff: mode(() => import('@codemirror/legacy-modes/mode/diff'), 'diff'),
  django: jinja,
  dockerfile: mode(() => import('@codemirror/legacy-modes/mode/dockerfile'), 'dockerFile'),
  elm: mode(() => import('@codemirror/legacy-modes/mode/elm'), 'elm'),
  erlang: mode(() => import('@codemirror/legacy-modes/mode/erlang'), 'erlang'),
  fortran: mode(() => import('@codemirror/legacy-modes/mode/fortran'), 'fortran'),
  fsharp: mllike('fSharp'),
  gherkin: mode(() => import('@codemirror/legacy-modes/mode/gherkin'), 'gherkin'),
  glsl: clike('shader'),
  go: async () => (await import('@codemirror/lang-go')).go(),
  groovy: mode(() => import('@codemirror/legacy-modes/mode/groovy'), 'groovy'),
  haskell: mode(() => import('@codemirror/legacy-modes/mode/haskell'), 'haskell'),
  haxe: mode(() => import('@codemirror/legacy-modes/mode/haxe'), 'haxe'),
  http: mode(() => import('@codemirror/legacy-modes/mode/http'), 'http'),
  // highlight.js reads TOML with its ini grammar; CodeMirror has a mode for each.
  ini: (path) => (/\.toml$/i.test(path)
    ? mode(() => import('@codemirror/legacy-modes/mode/toml'), 'toml')
    : MODES.properties)(),
  java: async () => (await import('@codemirror/lang-java')).java(),
  javascript: async () => (await import('@codemirror/lang-javascript')).javascript({ jsx: true }),
  json: async () => (await import('@codemirror/lang-json')).json(),
  julia: mode(() => import('@codemirror/legacy-modes/mode/julia'), 'julia'),
  kotlin: clike('kotlin'),
  latex: mode(() => import('@codemirror/legacy-modes/mode/stex'), 'stex'),
  less: async () => (await import('@codemirror/lang-less')).less(),
  lisp: mode(() => import('@codemirror/legacy-modes/mode/commonlisp'), 'commonLisp'),
  lua: mode(() => import('@codemirror/legacy-modes/mode/lua'), 'lua'),
  markdown: async () => (await import('@codemirror/lang-markdown')).markdown(),
  nginx: mode(() => import('@codemirror/legacy-modes/mode/nginx'), 'nginx'),
  nsis: mode(() => import('@codemirror/legacy-modes/mode/nsis'), 'nsis'),
  objectivec: clike('objectiveC'),
  ocaml: mllike('oCaml'),
  perl: mode(() => import('@codemirror/legacy-modes/mode/perl'), 'perl'),
  php: async () => (await import('@codemirror/lang-php')).php(),
  powershell: mode(() => import('@codemirror/legacy-modes/mode/powershell'), 'powerShell'),
  properties: mode(() => import('@codemirror/legacy-modes/mode/properties'), 'properties'),
  protobuf: mode(() => import('@codemirror/legacy-modes/mode/protobuf'), 'protobuf'),
  puppet: mode(() => import('@codemirror/legacy-modes/mode/puppet'), 'puppet'),
  python: async () => (await import('@codemirror/lang-python')).python(),
  r: mode(() => import('@codemirror/legacy-modes/mode/r'), 'r'),
  ruby: mode(() => import('@codemirror/legacy-modes/mode/ruby'), 'ruby'),
  rust: async () => (await import('@codemirror/lang-rust')).rust(),
  scala: clike('scala'),
  scheme: mode(() => import('@codemirror/legacy-modes/mode/scheme'), 'scheme'),
  scss: async (path) => (await import('@codemirror/lang-sass')).sass({ indented: /\.sass$/i.test(path) }),
  sml: mllike('sml'),
  sql: async () => (await import('@codemirror/lang-sql')).sql(),
  stylus: mode(() => import('@codemirror/legacy-modes/mode/stylus'), 'stylus'),
  swift: mode(() => import('@codemirror/legacy-modes/mode/swift'), 'swift'),
  tcl: mode(() => import('@codemirror/legacy-modes/mode/tcl'), 'tcl'),
  twig: jinja,
  // .tsx only: with JSX on, `<T>value` casts of plain TypeScript do not parse.
  typescript: async (path) => (await import('@codemirror/lang-javascript')).javascript({ typescript: true, jsx: /x$/i.test(path) }),
  vbnet: mode(() => import('@codemirror/legacy-modes/mode/vb'), 'vb'),
  vbscript: mode(() => import('@codemirror/legacy-modes/mode/vbscript'), 'vbScript'),
  verilog: mode(() => import('@codemirror/legacy-modes/mode/verilog'), 'verilog'),
  vhdl: mode(() => import('@codemirror/legacy-modes/mode/vhdl'), 'vhdl'),
  wasm: async () => (await import('@codemirror/lang-wast')).wast(),
  // highlight.js reads HTML with its xml grammar.
  xml: async (path) => (/\.(x?html?|vue)$/i.test(path)
    ? (await import('@codemirror/lang-html')).html()
    : (await import('@codemirror/lang-xml')).xml()),
  xquery: mode(() => import('@codemirror/legacy-modes/mode/xquery'), 'xQuery'),
  yaml: async () => (await import('@codemirror/lang-yaml')).yaml(),
};

// Token classes are highlight.js' own, so the syntax theme of the viewer (theme.js) colors the
// editor too.
const hljsClasses = tagHighlighter([
  { tag: t.comment, class: 'hljs-comment' },
  { tag: t.meta, class: 'hljs-meta' },
  { tag: t.keyword, class: 'hljs-keyword' },
  { tag: [t.atom, t.bool, t.null], class: 'hljs-literal' },
  { tag: [t.number, t.unit, t.color], class: 'hljs-number' },
  { tag: t.string, class: 'hljs-string' },
  { tag: [t.regexp, t.special(t.string)], class: 'hljs-regexp' },
  { tag: t.escape, class: 'hljs-char escape_' },
  { tag: t.operator, class: 'hljs-operator' },
  { tag: t.punctuation, class: 'hljs-punctuation' },
  { tag: t.typeName, class: 'hljs-type' },
  { tag: t.className, class: 'hljs-title class_' },
  { tag: [t.function(t.variableName), t.function(t.propertyName)], class: 'hljs-title function_' },
  { tag: [t.standard(t.name), t.macroName], class: 'hljs-built_in' },
  { tag: t.special(t.variableName), class: 'hljs-variable' },
  { tag: t.labelName, class: 'hljs-symbol' },
  { tag: [t.propertyName, t.attributeName], class: 'hljs-attr' },
  { tag: t.tagName, class: 'hljs-name' },
  { tag: t.heading, class: 'hljs-section' },
  { tag: t.quote, class: 'hljs-quote' },
  { tag: t.emphasis, class: 'hljs-emphasis' },
  { tag: t.strong, class: 'hljs-strong' },
  { tag: [t.link, t.url], class: 'hljs-link' },
  { tag: t.monospace, class: 'hljs-code' },
  { tag: t.inserted, class: 'hljs-addition' },
  { tag: t.deleted, class: 'hljs-deletion' },
]);

// Indent like the file does: with a tab, or by its first step of spaces. A file that shows
// neither uses `width` spaces.
export function indentOf(text, width) {
  if (/^\t/m.test(text)) return '\t';
  const step = /^\S.*\n( {1,8})[^\s*]/m.exec(text);
  return ' '.repeat(step ? step[1].length : width);
}

const languageConf = new Compartment();
const labelConf = new Compartment();
const labelled = (text) => EditorView.contentAttributes.of({ 'aria-label': text });

// Tab indents the selected lines, or inserts one indent at the cursor. Esc then Tab leaves the
// editor (built into CodeMirror).
const tab = {
  key: 'Tab',
  run(view) {
    if (view.state.selection.ranges.some((r) => !r.empty)) return indentMore(view);
    view.dispatch(view.state.replaceSelection(view.state.facet(indentUnit)), { scrollIntoView: true, userEvent: 'input' });
    return true;
  },
  shift: indentLess,
};

// `onChange(text)` runs for edits made in the editor, not for setDoc; `onHelp()` on F1.
export function createEditor({ parent, doc, selection, label, tabWidth, onChange, onHelp }) {
  return new EditorView({
    parent,
    state: EditorState.create({
      doc,
      selection,
      extensions: [
        lineNumbers(),
        highlightActiveLineGutter(),
        highlightSpecialChars(),
        history(),
        foldGutter(),
        drawSelection(),
        EditorState.allowMultipleSelections.of(true),
        indentOnInput(),
        syntaxHighlighting(hljsClasses),
        bracketMatching(),
        closeBrackets(),
        rectangularSelection(),
        crosshairCursor(),
        highlightActiveLine(),
        highlightSelectionMatches(),
        EditorState.tabSize.of(tabWidth),
        indentUnit.of(indentOf(doc, tabWidth)),
        keymap.of([tab, { key: 'F1', run: () => (onHelp(), true) }, ...closeBracketsKeymap, ...defaultKeymap, ...searchKeymap, ...historyKeymap, ...foldKeymap]),
        languageConf.of([]),
        labelConf.of(labelled(label)),
        EditorView.updateListener.of((u) => {
          if (u.docChanged && !u.transactions.some((tr) => tr.annotation(Transaction.remote))) onChange(u.state.doc.toString());
        }),
      ],
    }),
  });
}

// Replaces the text from outside: not an edit, so it is not reported and cannot be undone.
export function setDoc(view, text) {
  view.dispatch({
    changes: { from: 0, to: view.state.doc.length, insert: text },
    annotations: [Transaction.remote.of(true), Transaction.addToHistory.of(false)],
  });
}

export const setLabel = (view, text) => view.dispatch({ effects: labelConf.reconfigure(labelled(text)) });

// `name` is a highlight.js language name, or null for plain text.
export const loadLanguage = async (name, path) => (MODES[name] ? MODES[name](path) : []);
export const setLanguage = (view, lang) => view.dispatch({ effects: languageConf.reconfigure(lang) });
