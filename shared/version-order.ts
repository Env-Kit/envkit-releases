/**
 * Version order for the window, the same rules as envkitd's (crates/envkit-core/src/services/installer.rs
 * numeric_key) and the Tauri bridge's versionAbove (desktop/bridge/envkit-bridge.js):
 * the numbers first (trailing zeros ignored: 8.6 = 8.6.0), then the stage, then the suffix's numbers.
 * Stages: an unknown prerelease (`-dev`) < alpha < beta < RC < final, and a rebuild (`8.4.27-1`)
 * is final, above the plain release: 8.6.0alpha1 < 8.6.0beta2 < 8.6.0RC1 < 8.6.0 < 8.6.0-1 < 8.6.1.
 * A leading `v` is ignored.
 */

type Key = { nums: number[]; stage: number; rest: number[] };

function stageOf(rest: string): number {
  const r = rest.replace(/^[-._+]+/, '').toLowerCase();
  if (r === '' || (rest.startsWith('-') && /^\d+$/.test(r))) return 4;
  const starts = (word: string) => r.startsWith(word) && !/^[a-z]/.test(r.slice(word.length));
  if (starts('rc') || starts('c')) return 3;
  if (starts('beta') || starts('b')) return 2;
  if (starts('alpha') || starts('a')) return 1;
  return 0;
}

function keyOf(v: string): Key {
  const s = String(v).trim().replace(/^[vV]/, '');
  const m = /^[\d.]*/.exec(s);
  const head = m ? m[0] : '';
  const rest = s.slice(head.length);
  const nums = (t: string) => (t.match(/\d+/g) || []).map(Number);
  const main = nums(head);
  while (main.length && main[main.length - 1] === 0) main.pop();
  return { nums: main, stage: stageOf(rest), rest: nums(rest) };
}

function cmpList(a: number[], b: number[]): number {
  for (let i = 0; i < Math.max(a.length, b.length); i += 1) {
    if (i >= a.length) return -1;
    if (i >= b.length) return 1;
    if (a[i] !== b[i]) return a[i] < b[i] ? -1 : 1;
  }
  return 0;
}

/** Negative when `a` comes before `b`, positive after, 0 when equal (for Array.prototype.sort). */
export function compareVersions(a: string, b: string): number {
  const [x, y] = [keyOf(a), keyOf(b)];
  return cmpList(x.nums, y.nums) || x.stage - y.stage || cmpList(x.rest, y.rest);
}

/** Whether `a` is a newer version than `b`. */
export function versionAbove(a: string, b: string): boolean {
  // Not a number on either side (MinIO's 'latest', a dated RELEASE.… name): never above.
  const numeric = (v: string) => /^\s*[vV]?\d/.test(String(v ?? ''));
  return numeric(a) && numeric(b) && compareVersions(a, b) > 0;
}

/** Not a final release (alpha, beta, RC, -dev…); a `-N` rebuild is final. */
export function isPrerelease(v: string): boolean {
  return keyOf(v).stage < 4;
}
