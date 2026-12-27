// Lists other people's work in EnvKit: the packages it is built from, and the files we include.
//
//   node scripts/third-party-notices.mjs                 writes THIRD_PARTY_NOTICES.md
//   node scripts/third-party-notices.mjs --check         fails when that file is out of date or a licence is not allowed
//   node scripts/third-party-notices.mjs --texts <file>  writes every licence text; the installers contain it (`resources` in packaging/*/tauri.*.json)
//
// Needs `cargo` and an installed node_modules.
import { execFileSync } from 'node:child_process';
import { existsSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';

const root = path.resolve(import.meta.dirname, '..');
const out = path.join(root, 'THIRD_PARTY_NOTICES.md');

// Work of others that is in this repository or in an installer and does not come from a package
// manager. Written by hand: add a line when you add such a file. `text` is its licence.
const FILES = [
  { name: 'SQL to ER Diagram', where: '`ui/public/erd`', licence: 'MIT', source: 'https://github.com/Masry2001/sqltoerdiagram', note: 'Built from commit 0a30f234 with our changes, see `NOTICE.txt` there', text: 'ui/public/erd/LICENSE.txt' },
  { name: 'dagre and graphlib', where: 'Inside SQL to ER Diagram', licence: 'MIT', source: 'https://github.com/dagrejs/dagre', text: 'packaging/licences/dagre.txt' },
  { name: 'Material Icon Theme', where: '`ui/src/assets/file-icons`', licence: 'MIT', source: 'https://github.com/material-extensions/vscode-material-icon-theme', note: 'Some of its icons, unchanged', text: 'ui/src/assets/file-icons/LICENSE.txt' },
  { name: 'Lucide', where: 'Some icons in `ui/src/components/Icon.tsx`', licence: 'ISC AND MIT', source: 'https://github.com/lucide-icons/lucide', text: 'packaging/licences/lucide.txt' },
  { name: 'Devicon', where: 'Some logos in `ui/src/assets/service-logos`', licence: 'MIT', source: 'https://github.com/devicons/devicon', note: '`SOURCES.md` there says which', text: 'packaging/licences/devicon.txt' },
  { name: 'SVG Logos', where: 'Some logos in `ui/src/assets/service-logos`', licence: 'CC0-1.0', source: 'https://github.com/gilbarbara/logos', note: '`SOURCES.md` there says which' },
  { name: 'pgAdmin logo', where: '`ui/src/assets/service-logos/pgadmin.png`', licence: 'PostgreSQL', source: 'https://github.com/pgadmin-org/pgadmin4', text: 'packaging/licences/pgadmin.txt' },
  { name: 'phpMyAdmin logo', where: '`ui/src/assets/service-logos/phpmyadmin.svg`', licence: 'GPL and CC-BY-SA-3.0, as its page says', source: 'https://commons.wikimedia.org/wiki/File:PhpMyAdmin_logo.svg', note: 'By Michael Keck, the phpMyAdmin Project. Changed: only the sails, without the name' },
  { name: 'Mercure logo', where: '`ui/src/assets/service-logos/mercure.svg`', licence: 'AGPL-3.0', source: 'https://github.com/dunglas/mercure', note: 'By Kévin Dunglas. Changed: only the mark, without the name', text: 'LICENSE' },
  { name: 'Noto Emoji animations by Google', where: '`ui/src/assets/anim/emoji`', licence: 'CC-BY-4.0', source: 'https://googlefonts.github.io/noto-emoji-animation/', note: 'Numbers rounded to make the files smaller. Licence: https://creativecommons.org/licenses/by/4.0/' },
  { name: 'Noto Kufi Arabic', where: '`ui/src/assets/fonts`', licence: 'OFL-1.1', source: 'https://github.com/notofonts/arabic', text: 'packaging/licences/noto-kufi.txt' },
  { name: 'nginx default configuration files', where: '`crates/envkit-core/data/nginx`', licence: 'BSD-2-Clause', source: 'https://github.com/nginx/nginx', text: 'packaging/licences/nginx.txt' },
  { name: 'WebView2 loader', where: 'The Windows app', licence: 'BSD-3-Clause', source: 'https://www.nuget.org/packages/Microsoft.Web.WebView2', text: 'packaging/licences/webview2.txt' },
  { name: 'WebView2 bootstrapper', where: 'The Windows installer', licence: "Microsoft's own terms", source: 'https://developer.microsoft.com/microsoft-edge/webview2/', note: 'Unchanged. Downloads the WebView2 Runtime from Microsoft when it is missing' },
  { name: 'NSIS', where: 'The Windows installer program', licence: 'Zlib, bzip2-1.0.6 and CPL-1.0', source: 'https://nsis.sourceforge.io', note: 'A separate program that unpacks EnvKit', text: 'packaging/licences/nsis.txt' },
];

// Licences we may combine with GPL-3.0. In "A OR B" one of them is enough; in "A AND B" all are needed.
const ALLOWED = new Set(['0BSD', 'Apache-2.0', 'Apache-2.0 WITH LLVM-exception', 'BSD-1-Clause', 'BSD-2-Clause', 'BSD-3-Clause', 'BSL-1.0', 'CC0-1.0', 'CDLA-Permissive-2.0', 'ISC', 'MIT', 'MIT-0', 'MPL-2.0', 'Unicode-3.0', 'Unicode-DFS-2016', 'Unlicense', 'WTFPL', 'Zlib', 'bzip2-1.0.6', 'OFL-1.1']);
function allowed(expression) {
  const s = expression.replaceAll('/', ' OR ').trim();
  const split = (word) => {
    let depth = 0;
    const parts = [''];
    for (const token of s.split(/(\(|\)|\s+)/)) {
      if (token === '(') depth++;
      if (token === ')') depth--;
      if (token === word && depth === 0) parts.push('');
      else parts[parts.length - 1] += token;
    }
    return parts.map((p) => p.trim());
  };
  const any = split('OR');
  if (any.length > 1) return any.some(allowed);
  const all = split('AND');
  if (all.length > 1) return all.every(allowed);
  if (s.startsWith('(') && s.endsWith(')')) return allowed(s.slice(1, -1));
  return ALLOWED.has(s);
}

if (!existsSync(path.join(root, 'node_modules'))) {
  console.error('node_modules is missing: run bun install --frozen-lockfile first');
  process.exit(1);
}

const packages = new Map();
const add = (kind, name, version, licence, dir, source, authors) => packages.set(`${kind} ${name} ${version}`, { kind, name, version, licence: licence || 'not stated', dir, source, authors });

for (const manifest of ['Cargo.toml', 'desktop/Cargo.toml']) {
  const meta = JSON.parse(execFileSync('cargo', ['metadata', '--format-version', '1', '--locked', '--manifest-path', path.join(root, manifest)], { maxBuffer: 1 << 30 }));
  // Only what ends up in a program: follow normal dependencies, not build or test ones.
  const nodes = new Map(meta.resolve.nodes.map((n) => [n.id, n]));
  const byId = new Map(meta.packages.map((p) => [p.id, p]));
  const queue = [...meta.workspace_members];
  const seen = new Set(queue);
  while (queue.length) {
    const id = queue.pop();
    const p = byId.get(id);
    if (p.source) add('Rust', p.name, p.version, p.license ?? (p.license_file && `file: ${p.license_file}`), path.dirname(p.manifest_path), p.repository ?? `https://crates.io/crates/${p.name}`, p.authors.join(', '));
    for (const d of nodes.get(id).deps) {
      if (d.dep_kinds.some((k) => k.kind === null) && !seen.has(d.pkg)) {
        seen.add(d.pkg);
        queue.push(d.pkg);
      }
    }
  }
}

// The UI packages are bundled by Vite, so they are all devDependencies. These only run at build time.
const BUILD_ONLY = /^(@types\/|@tailwindcss\/|@vitejs\/|typescript$|vite$|vitest$|tailwindcss$)/;
const pkg = JSON.parse(readFileSync(path.join(root, 'package.json'), 'utf8'));
const visit = (name, from) => {
  for (let dir = from; ; dir = path.dirname(dir)) {
    const file = path.join(dir, 'node_modules', name, 'package.json');
    if (existsSync(file)) {
      const p = JSON.parse(readFileSync(file, 'utf8'));
      const key = `UI ${p.name} ${p.version}`;
      if (packages.has(key) || name.startsWith('@types/')) return;
      add('UI', p.name, p.version, typeof p.license === 'object' ? p.license.type : p.license, path.dirname(file), `https://www.npmjs.com/package/${p.name}`, typeof p.author === 'object' ? p.author.name : p.author);
      for (const d of Object.keys(p.dependencies ?? {})) visit(d, path.dirname(file));
      return;
    }
    if (dir === path.dirname(dir)) return;
  }
};
for (const name of Object.keys({ ...pkg.dependencies, ...pkg.devDependencies })) if (!BUILD_ONLY.test(name)) visit(name, root);

const list = [...packages.values()].sort((a, b) => a.kind.localeCompare(b.kind, 'en') || (a.name < b.name ? -1 : a.name > b.name ? 1 : a.version < b.version ? -1 : 1));
const refused = list.filter((p) => !allowed(p.licence));

const read = (file) => readFileSync(file, 'utf8').replaceAll('\r\n', '\n').trim();
const standard = (id) => read(path.join(root, `packaging/licences/${id}.txt`));
/** For a package that has no licence file: the text of the licence it names. */
function namedLicence(p) {
  const id = ['Apache-2.0', 'MIT', 'BSD-3-Clause', 'BSL-1.0', 'MPL-2.0', 'Unlicense'].find((l) => p.licence.split(/[\s/()]+/).includes(l));
  if (!id) throw new Error(`no licence text for ${p.name} ${p.version} (${p.licence})`);
  const owner = p.authors || `the authors of ${p.name}`;
  return standard(id).replace(/<year> <(copyright holders|owner)>/, owner);
}

if (process.argv.includes('--texts')) {
  // A part of the official build that is not in this repository brings its own list (its `text` paths start at the root).
  const extensions = path.join(root, 'ui/src/extensions-private');
  for (const dir of existsSync(extensions) ? readdirSync(extensions) : []) {
    const list = path.join(extensions, dir, 'third-party.json');
    if (existsSync(list)) FILES.push(...JSON.parse(readFileSync(list, 'utf8')));
  }
  // Many packages carry the same text: print it once, under the names of all of them.
  const texts = new Map();
  const use = (text, who) => texts.set(text, [...(texts.get(text) ?? []), who]);
  for (const f of FILES) if (f.text) use(read(path.join(root, f.text)), f.name);
  for (const p of list) {
    const files = readdirSync(p.dir, { withFileTypes: true }).filter((f) => f.isFile() && /^(licen[cs]e|copying|notice|unlicense)/i.test(f.name));
    const who = `${p.name} ${p.version}`;
    if (files.length) for (const f of files) use(read(path.join(p.dir, f.name)), who);
    else use(namedLicence(p), who);
  }
  const line = '='.repeat(78);
  const entry = (name, licence, source) => `${name}  (${licence})\n    ${source}`;
  writeFileSync(process.argv[process.argv.indexOf('--texts') + 1], `Software by others in EnvKit

First the list, then the licence texts. Each text stands under the names it belongs to.

${FILES.map((f) => entry(f.name, f.licence, f.source)).join('\n')}
${list.map((p) => entry(`${p.name} ${p.version}`, p.licence, p.source)).join('\n')}

${[...texts].map(([text, who]) => `${line}\n${who.join(', ')}\n${line}\n\n${text}`).join('\n\n')}
`);
  console.log(`${list.length} packages, ${FILES.length} included works, ${texts.size} texts.`);
  process.exit();
}

const table = (kind) => {
  const rows = list.filter((p) => p.kind === kind);
  return `## ${kind} packages (${rows.length})\n\n| Package | Version | Licence |\n|---|---|---|\n${rows.map((p) => `| ${p.name} | ${p.version} | ${p.licence} |`).join('\n')}\n`;
};
const text = `# Third-party software

EnvKit contains the files and packages below. Written by \`node scripts/third-party-notices.mjs\`; do
not edit it by hand. Every installer contains the full licence
texts, in \`THIRD_PARTY_LICENSES.txt\`.

Services such as PHP or MySQL are not part of EnvKit. The app downloads them when you install them,
and each keeps its own licence.

## Files we include (${FILES.length})

| Work | Where | Licence | Note |
|---|---|---|---|
${FILES.map((f) => `| [${f.name}](${f.source}) | ${f.where} | ${f.licence} | ${f.note ?? ''} |`).join('\n')}

The names and logos of products and companies in the app belong to their owners. They show which
product is meant. The GPL does not cover them, and they do not mean that the owner supports EnvKit.
The \`SOURCES.md\` files in \`service-logos\` and \`stack-logos\` under
\`ui/src/assets\` say where each logo comes from. For some of them the source names no licence.

${table('Rust')}
${table('UI')}`;
if (refused.length) console.error(`Licence to check:\n${refused.map((p) => `  ${p.kind} ${p.name} ${p.version}: ${p.licence}`).join('\n')}`);
if (process.argv.includes('--check')) {
  const same = existsSync(out) && readFileSync(out, 'utf8').replaceAll('\r\n', '\n') === text;
  if (!same) console.error('THIRD_PARTY_NOTICES.md is out of date: run node scripts/third-party-notices.mjs');
  process.exit(same && !refused.length ? 0 : 1);
}
writeFileSync(out, text);
console.log(`${list.length} packages, ${refused.length} licences to check.`);
