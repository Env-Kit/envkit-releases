// Checks the direction of dependencies described in ARCHITECTURE.md.
//
//   node scripts/check-layers.mjs            fails on a wrong-way link that is not in the baseline
//   node scripts/check-layers.mjs --update   writes the baseline again (only when it got shorter)
//   node scripts/check-layers.mjs --table    prints lines and wrong-way links per area
//
// The baseline holds the wrong-way links we inherited. It may only shrink.
import { existsSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';

const root = path.resolve(import.meta.dirname, '..');
const baselineFile = path.join(root, 'scripts/layers-baseline.json');

// Lower number = lower layer. A folder may use lower layers and itself. Equal numbers are siblings
// that must not use each other.
const CORE = {
  base: 0, os: 1, settings: 2, services: 3,
  databases: 4, sites: 4, importing: 4, sharing: 4, remote: 4, ai: 4, app: 4,
  engine: 5, api: 6,
};
const UI = { shared: 0, lib: 1, components: 2, pages: 3 };

const walk = (dir) =>
  readdirSync(dir, { withFileTypes: true }).flatMap((e) => {
    const p = path.join(dir, e.name);
    return e.isDirectory() ? walk(p) : [p];
  });
const rel = (p) => path.relative(root, p).replaceAll('\\', '/');

/** Rust without comments, strings and test modules; line breaks stay. */
function rustCode(text) {
  const blank = (m) => '\n'.repeat(m.split('\n').length - 1) + ' ';
  const t = text.replace(/\/\/[^\n]*|\/\*[\s\S]*?\*\/|r(#+)"[\s\S]*?"\1|r"[^"]*"|"(?:\\[\s\S]|[^"\\])*"|'(?:\\[^']+|[^'\\\n])'/g, blank);
  const test = /#\[cfg\((?:all\()?test\b[^\]]*\]\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))? )?mod \w+\s*\{/g;
  let out = '';
  let from = 0;
  for (const m of t.matchAll(test)) {
    if (m.index < from) continue;
    out += t.slice(from, m.index);
    let depth = 1;
    let i = m.index + m[0].length;
    for (; depth && i < t.length; i++) depth += t[i] === '{' ? 1 : t[i] === '}' ? -1 : 0;
    from = i;
  }
  return out + t.slice(from);
}

const links = new Set();
const lines = {};

const coreSrc = path.join(root, 'crates/envkit-core/src');
for (const file of walk(coreSrc)) {
  if (!file.endsWith('.rs') || /(?:tests?|_live)\.rs$/.test(file)) continue; // tests
  const parts = path.relative(coreSrc, file).split(path.sep);
  const area = parts[0];
  if (parts.length === 1 || area === 'extensions_private') continue; // lib.rs; not in this repository
  if (!(area in CORE)) throw new Error(`${rel(file)}: folder "${area}" has no layer in scripts/check-layers.mjs`);
  const code = rustCode(readFileSync(file, 'utf8'));
  lines[area] = (lines[area] ?? 0) + code.split('\n').length;
  const from = parts[1].replace(/\.rs$/, '');
  for (const m of code.matchAll(/\bcrate::(?:(\w+)::(\w+)|Engine\b)/g)) {
    const [to, module] = m[1] ? [m[1], m[2]] : ['engine', 'Engine'];
    if (!(to in CORE) || to === area) continue;
    if (CORE[to] >= CORE[area]) links.add(`core: ${area}/${from} -> ${to}/${to === 'engine' ? 'Engine' : module}`);
  }
}

const uiSrc = path.join(root, 'ui/src');
const uiArea = (p) => {
  const r = rel(p);
  if (r.startsWith('shared/')) return 'shared';
  const top = r.replace('ui/src/', '').split('/')[0];
  return top in UI ? top : null;
};
for (const file of [...walk(uiSrc), ...walk(path.join(root, 'shared'))]) {
  if (!/\.tsx?$/.test(file) || file.includes('__tests__')) continue;
  const area = uiArea(file);
  if (!area) continue;
  for (const m of readFileSync(file, 'utf8').matchAll(/(?:from|import|import\()\s*\(?['"]([^'"]+)['"]/g)) {
    const s = m[1];
    const to = s.startsWith('@shared/') ? path.join(root, 'shared', s.slice(8)) : s.startsWith('@/') ? path.join(uiSrc, s.slice(2)) : s.startsWith('.') ? path.resolve(path.dirname(file), s) : null;
    const target = to && uiArea(to);
    if (target && UI[target] > UI[area]) links.add(`ui: ${rel(file)} -> ${rel(to)}`);
  }
}

const now = [...links].sort();
if (process.argv.includes('--table')) {
  for (const a of Object.keys(CORE)) console.log(a.padEnd(10), String(lines[a] ?? 0).padStart(7), String(now.filter((l) => l.startsWith(`core: ${a}/`)).length).padStart(5));
}
if (!existsSync(baselineFile) && !process.argv.includes('--update')) {
  console.error('scripts/layers-baseline.json is missing. Restore it, or run with --update');
  process.exit(1);
}
const known = existsSync(baselineFile) ? JSON.parse(readFileSync(baselineFile, 'utf8')) : null;
const added = known ? now.filter((l) => !known.includes(l)) : [];
const fixed = known ? known.filter((l) => !links.has(l)) : [];
const counts = `${now.filter((l) => l.startsWith('core')).length} in envkit-core, ${now.filter((l) => l.startsWith('ui')).length} in the UI`;

if (added.length) {
  console.error(`New wrong-way links (see "Who may use whom" in ARCHITECTURE.md):\n  ${added.join('\n  ')}`);
  process.exit(1);
}
if (!known || (fixed.length && process.argv.includes('--update'))) {
  writeFileSync(baselineFile, `${JSON.stringify(now, null, 2)}\n`);
  console.log(`Baseline written: ${counts}`);
} else if (fixed.length) {
  console.error(`These links are gone, good. Run with --update so they cannot come back:\n  ${fixed.join('\n  ')}`);
  process.exit(1);
} else console.log(`No new wrong-way links (known: ${counts}).`);
