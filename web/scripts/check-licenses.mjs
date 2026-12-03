// Fails when any installed package (production + dev tree) has a license outside the allow list.
// Dual/multi licenses pass when the SPDX expression is satisfiable with allowed licenses.
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';

const ALLOWED = new Set([
  'MIT', 'Apache-2.0', 'BSD-2-Clause', 'BSD-3-Clause', 'ISC', '0BSD', 'Zlib', 'MPL-2.0',
  'Unicode-3.0', 'Unicode-DFS-2016', 'CDLA-Permissive-2.0',
]);
// Packages that omit the license field; each entry states where the license comes from.
const UNDECLARED = {
  '@vue/compiler-sfc': 'MIT', // ships inside Vue 2.7 (vue is MIT), the field is just missing
};

// Evaluates an SPDX expression: OR needs one allowed side, AND needs both.
export function spdxAllowed(expr) {
  const tokens = expr.replace(/[()]/g, (m) => ` ${m} `).trim().split(/\s+/);
  let i = 0;
  const primary = () => {
    const t = tokens[i++];
    if (t === '(') {
      const v = orExpr();
      i++; // ')'
      return v;
    }
    if (tokens[i] === 'WITH') i += 2; // exceptions only widen a license
    return ALLOWED.has(t.replace(/\+$/, ''));
  };
  const andExpr = () => {
    let v = primary();
    while (tokens[i] === 'AND') { i++; v = primary() && v; }
    return v;
  };
  const orExpr = () => {
    let v = andExpr();
    while (tokens[i] === 'OR') { i++; v = andExpr() || v; }
    return v;
  };
  return orExpr() && i === tokens.length;
}

function licenseOf(pkg) {
  if (typeof pkg.license === 'string') return pkg.license;
  if (pkg.license?.type) return pkg.license.type;
  if (Array.isArray(pkg.licenses)) return pkg.licenses.map((l) => l.type || l).join(' OR ');
  return UNDECLARED[pkg.name] ?? null;
}

const seen = new Map();
const bad = [];
function walk(dir) {
  if (!existsSync(dir)) return;
  for (const name of readdirSync(dir)) {
    if (name.startsWith('.')) continue;
    const p = join(dir, name);
    if (name.startsWith('@')) { walk(p); continue; }
    const file = join(p, 'package.json');
    if (!existsSync(file)) continue;
    const pkg = JSON.parse(readFileSync(file, 'utf8'));
    const id = `${pkg.name}@${pkg.version}`;
    if (!seen.has(id)) {
      const lic = licenseOf(pkg);
      seen.set(id, lic);
      if (!lic || !spdxAllowed(lic)) bad.push(`${id}: ${lic ?? '(none)'}`);
    }
    walk(join(p, 'node_modules'));
  }
}

console.assert(spdxAllowed('(MPL-2.0 OR Apache-2.0)') && spdxAllowed('MIT AND ISC'));
console.assert(!spdxAllowed('GPL-3.0') && !spdxAllowed('MIT AND GPL-2.0') && spdxAllowed('GPL-2.0 OR MIT'));

walk(new URL('../node_modules', import.meta.url).pathname);
const counts = {};
for (const lic of seen.values()) counts[lic] = (counts[lic] || 0) + 1;
console.log(`check-licenses: ${seen.size} packages`, counts);
if (bad.length) {
  console.error(`Disallowed or missing licenses:\n  ${bad.join('\n  ')}`);
  process.exit(1);
}
