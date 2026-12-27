// Stops private data from entering the repository.
//
//   node scripts/check-private.mjs                    fails when a file has more hits than the baseline allows
//   node scripts/check-private.mjs --show             prints every hit (value shortened)
//   node scripts/check-private.mjs --update           writes the baseline again after hits were removed
//   node scripts/check-private.mjs --extra <file>     adds patterns from a file, one regular expression per line
//
// The baseline stores counts per file, never the values. It may only shrink.
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';

const root = path.resolve(import.meta.dirname, '..');
const baselineFile = path.join(root, 'scripts/private-baseline.json');
const args = process.argv.slice(2);

// Made-up people used in tests and examples.
const PLACEHOLDER = /^(me|you|u|a|o|z|x|zo|jo|jane|john|frank|meg|dev|user|username|name|someone|other|test|public|default|runner|vagrant|shared|all|admin|deploy|projects|linuxbrew|clp|herdsman|first)$/i;

const octets = (ip) => ip.split('.').map(Number);
/** Not reachable from the internet, reserved for documentation, or a well-known public resolver. */
function harmlessIp(ip) {
  const [a, b, c, d] = octets(ip);
  if ([a, b, c, d].some((n) => n > 255)) return true;
  if (a === 0 || a === 10 || a === 127 || a >= 224) return true;
  if ((a === 172 && b >= 16 && b < 32) || (a === 192 && b === 168) || (a === 169 && b === 254)) return true;
  if (a === 100 && b >= 64 && b < 128) return true;
  if ((a === 192 && b === 0) || (a === 198 && (b === 18 || b === 19)) || (a === 198 && b === 51 && c === 100) || (a === 203 && b === 0 && c === 113)) return true;
  return ['1.1.1.1', '1.0.0.1', '8.8.8.8', '8.8.4.4', '9.9.9.9', '1.2.3.4', '2.2.2.2', '12.34.56.78'].includes(ip);
}

// Versions with four numbers that catalogs, manifests and tests name.
const VERSIONS = {
  '21.0.13.1': 'Java', '21.0.9.10': 'Java', '21.0.10.7': 'Java', '17.0.17.10': 'Java', '25.0.1.8': 'Java', '25.0.5.1': 'Java', '28.5.0.9': 'Erlang', '2.4.54.2': 'Apache of WampServer', '3.8.10.2': 'SQLite', '1.5.1.3': 'WordPress',
};
/** Drawing numbers of an SVG path, or the number of a chapter in a standard. */
function notAnAddress({ input, index }) {
  const before = input.slice(Math.max(0, index - 20000), index);
  return /["'`]\s*[Mm][\d\s.,MmLlHhVvCcSsQqTtAaZz-]*$/.test(before) || /(?:§|section )$/i.test(before);
}
// Keys made for the tests. Nothing trusts them.
const TEST_KEYS = /^crates\/envkit-core\/tests\/fixtures\/electron[^/]*\//;

const RULES = {
  webhook: { re: /(?:discord(?:app)?\.com\/api\/webhooks\/\d+\/|hooks\.slack\.com\/services\/)[\w/-]+/g },
  token: { re: /\b(?:gh[pousr]_\w{30,}|github_pat_\w{30,}|sk-[\w-]{30,}|xox[abp]-[\w-]{20,}|AKIA[0-9A-Z]{16})\b/g, ok: (m) => /EXAMPLE|(.)\1{9}/.test(m[0]) },
  'private key': { re: /-----BEGIN [A-Z ]*PRIVATE KEY-----\s*(?:\\n)?[A-Za-z0-9+/=]{40,}/g, ok: (_, file) => TEST_KEYS.test(file) },
  'home folder': { re: /(?:[A-Za-z]:[\\/]+Users[\\/]+|\/Users\/|\/home\/)([A-Za-z][\w.-]*)/g, ok: (m) => PLACEHOLDER.test(m[1]) },
  // Four numbers after "v", "/" or a dash are nearly always a version, not an address.
  'public IP': { re: /(?<![\w./-])\d{1,3}(?:\.\d{1,3}){3}(?![\w.-])/g, ok: (m) => harmlessIp(m[0]) || Object.hasOwn(VERSIONS, m[0]) || notAnAddress(m) },
};
const extra = args.includes('--extra') ? readFileSync(args[args.indexOf('--extra') + 1], 'utf8') : '';
for (const line of extra.split(/\r?\n/).filter((l) => l && !l.startsWith('#'))) RULES[`extra: ${line}`] = { re: new RegExp(line, 'gi') };

const files = execFileSync('git', ['ls-files', '-co', '--exclude-standard', '-z'], { cwd: root, maxBuffer: 1 << 28 })
  .toString().split('\0').filter((f) => f && existsSync(path.join(root, f)));
const now = {};
for (const file of files) {
  const bytes = readFileSync(path.join(root, file));
  if (bytes.includes(0)) continue;
  const text = bytes.toString('utf8');
  for (const [rule, { re, ok }] of Object.entries(RULES)) {
    const hits = [...text.matchAll(re)].filter((m) => !ok?.(m, file));
    if (!hits.length) continue;
    now[`${rule} | ${file}`] = hits.length;
    if (args.includes('--show')) for (const m of hits) console.log(`${file}:${text.slice(0, m.index).split('\n').length}  ${rule}  ${m[0].slice(0, 24)}`);
  }
}

if (extra) {
  const found = Object.entries(now).filter(([k]) => k.startsWith('extra: '));
  for (const [k, n] of found) console.log(String(n).padStart(4), k.slice(7));
  console.log(`${found.length} files match the extra patterns.`);
  process.exit(found.length ? 1 : 0);
}
if (!existsSync(baselineFile) && !args.includes('--update')) {
  console.error('scripts/private-baseline.json is missing. Restore it, or run with --update');
  process.exit(1);
}
const known = existsSync(baselineFile) ? JSON.parse(readFileSync(baselineFile, 'utf8')) : null;
const worse = known ? Object.entries(now).filter(([k, n]) => n > (known[k] ?? 0)) : [];
const better = known ? Object.keys(known).filter((k) => (now[k] ?? 0) < known[k]) : [];
if (worse.length) {
  console.error(`Private data? Use an example value instead (example.com, 203.0.113.x, /home/me):\n${worse.map(([k, n]) => `  ${k}: ${n}, allowed ${known[k] ?? 0}`).join('\n')}`);
  process.exit(1);
}
if (!known || (better.length && args.includes('--update'))) {
  writeFileSync(baselineFile, `${JSON.stringify(Object.fromEntries(Object.entries(now).sort()), null, 2)}\n`);
  console.log(`Baseline written: ${Object.keys(now).length} entries.`);
} else if (better.length) {
  console.error(`Fewer hits than the baseline, good. Run with --update to lock it in:\n  ${better.join('\n  ')}`);
  process.exit(1);
} else console.log(`No new private data (${Object.keys(now).length} known entries to clean).`);
