// WCAG contrast check of every theme preset x color mode (run by `npm test`).
// Also checks that the default palette still matches the installed @gitlab/ui tokens.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { contrast, derive, NEUTRAL, textPairs, THEMES } from '../src/palette.js';

const ui = (p) => new URL(`../node_modules/@gitlab/ui/${p}`, import.meta.url);

// 1. Source of truth: @gitlab/ui's ui-neutral scale and link/indicator tokens.
const css = readFileSync(ui('dist/index.css'), 'utf8');
const scope = /\.ui-neutral-scope,:root\.ui-neutral\{([^}]*)\}/.exec(css)[1];
for (const m of scope.matchAll(/--gl-color-neutral-(\d+):(#[0-9a-f]+)/g)) {
  const hex = m[2].length === 4 ? `#${[...m[2].slice(1)].map((c) => c + c).join('')}` : m[2];
  assert.equal(NEUTRAL[m[1]].toLowerCase(), hex, `neutral-${m[1]} differs from @gitlab/ui`);
}
const token = (file, name) => new RegExp(`const ${name} = '([^']+)'`).exec(readFileSync(ui(`dist/tokens/build/js/${file}`), 'utf8'))[1];
const def = THEMES.find((t) => t.id === 3);
assert.equal(def.light.link, token('tokens.js', 'GL_TEXT_COLOR_LINK'));
assert.equal(def.dark.link, token('tokens.dark.js', 'GL_TEXT_COLOR_LINK'));
assert.equal(def.light.accent, token('tokens.js', 'GL_NAV_ITEM_SELECTED_INDICATOR_COLOR'));
assert.equal(def.dark.accent, token('tokens.dark.js', 'GL_NAV_ITEM_SELECTED_INDICATOR_COLOR'));

// 2. Every preset in both modes, plus custom themes where only backgrounds are chosen.
const failures = [];
const check = (label, tokens) => {
  for (const [name, fg, bg, min] of textPairs(tokens)) {
    const ratio = contrast(fg, bg);
    if (ratio < min) failures.push(`${label}: ${name} ${fg} on ${bg} = ${ratio.toFixed(2)} < ${min}`);
  }
};
let count = 0;
for (const theme of THEMES) {
  for (const mode of ['light', 'dark']) {
    check(`${theme.name} ${mode}`, derive(theme, mode));
    count += 1;
  }
}
const custom = THEMES.find((t) => t.id === 100);
const samples = [
  { sidebar: '#ff0000', accent: '#ffff00' },
  { sidebar: '#000080', accent: '#00ff00', background: '#101010', surface: '#202020' },
  { sidebar: '#ffffff', topbar: '#123456', accent: '#777777', link: '#8899aa' },
  { sidebar: '#808080', background: '#fafafa', border: '#eeeeee', accent: '#0000ff' },
];
for (const c of samples) {
  for (const mode of ['light', 'dark']) {
    check(`Custom ${JSON.stringify(c)} ${mode}`, derive(custom, mode, c));
    count += 1;
  }
}
if (failures.length) {
  console.error(failures.join('\n'));
  process.exit(1);
}
console.log(`contrast: ${count} theme/mode combinations pass`);
