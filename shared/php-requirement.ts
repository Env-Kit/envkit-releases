/**
 * Composer `require.php` constraint matching — pure, shared by engine + renderer.
 */
type Ver = [number, number, number];

function parseVer(v: string): Ver | null {
  const m = /^(\d+)(?:\.(\d+))?(?:\.(\d+))?/.exec(v.trim());
  if (!m) return null;
  return [Number(m[1]), Number(m[2] ?? 0), Number(m[3] ?? 0)];
}

function cmp(a: Ver, b: Ver): number {
  for (let i = 0; i < 3; i++) if (a[i] !== b[i]) return a[i] - b[i];
  return 0;
}

/** True when one composer-style constraint part (`^8.1`, `>=7.4`, `8.1.*`, `~8.1`, `8.2`) admits `v`. */
function partSatisfied(part: string, v: Ver): boolean | null {
  const p = part.trim();
  if (!p || p === '*') return true;
  let m: RegExpExecArray | null;
  if ((m = /^\^(\d+(?:\.\d+){0,2})$/.exec(p))) {
    const lo = parseVer(m[1])!;
    const hi: Ver = lo[0] === 0 ? [0, lo[1] + 1, 0] : [lo[0] + 1, 0, 0];
    return cmp(v, lo) >= 0 && cmp(v, hi) < 0;
  }
  if ((m = /^~(\d+(?:\.\d+){0,2})$/.exec(p))) {
    const parts = m[1].split('.').length;
    const lo = parseVer(m[1])!;
    const hi: Ver = parts >= 3 ? [lo[0], lo[1] + 1, 0] : [lo[0] + 1, 0, 0];
    return cmp(v, lo) >= 0 && cmp(v, hi) < 0;
  }
  if ((m = /^(\d+)(?:\.(\d+))?\.\*$/.exec(p))) {
    const lo: Ver = [Number(m[1]), Number(m[2] ?? 0), 0];
    const hi: Ver = m[2] !== undefined ? [lo[0], lo[1] + 1, 0] : [lo[0] + 1, 0, 0];
    return cmp(v, lo) >= 0 && cmp(v, hi) < 0;
  }
  if ((m = /^(>=|<=|>|<|=|==|!=)\s*(\d+(?:\.\d+){0,2})$/.exec(p))) {
    const target = parseVer(m[2])!;
    const c = cmp(v, target);
    switch (m[1]) {
      case '>=': return c >= 0;
      case '<=': return c <= 0;
      case '>': return c > 0;
      case '<': return c < 0;
      case '!=': return c !== 0;
      default: return c === 0;
    }
  }
  if ((m = /^(\d+(?:\.\d+){0,2})$/.exec(p))) {
    // Bare "8.1" means 8.1.* in practice; "8" means 8.*.
    const lo = parseVer(m[1])!;
    const parts = m[1].split('.').length;
    const hi: Ver = parts === 1 ? [lo[0] + 1, 0, 0] : parts === 2 ? [lo[0], lo[1] + 1, 0] : [lo[0], lo[1], lo[2] + 1];
    return cmp(v, lo) >= 0 && cmp(v, hi) < 0;
  }
  return null; // unknown syntax → don't judge
}

/**
 * Does PHP `version` satisfy a composer `require.php` constraint?
 * Returns null when the constraint uses syntax we do not parse (never warn on
 * a guess). Handles `||` alternatives and space/comma-separated ANDs.
 */
export function phpRequirementSatisfied(constraint: string | undefined, version: string | undefined): boolean | null {
  if (!constraint || !version) return null;
  const v = parseVer(version);
  if (!v) return null;
  const alternatives = constraint.split(/\s*\|\|?\s*/).filter(Boolean);
  let sawUnknown = false;
  for (const alt of alternatives) {
    // Hyphen ranges: "7.4 - 8.2"
    const hy = /^(\d+(?:\.\d+){0,2})\s+-\s+(\d+(?:\.\d+){0,2})$/.exec(alt.trim());
    if (hy) {
      const lo = parseVer(hy[1])!;
      const hiBase = parseVer(hy[2])!;
      const parts = hy[2].split('.').length;
      const hi: Ver = parts === 1 ? [hiBase[0] + 1, 0, 0] : parts === 2 ? [hiBase[0], hiBase[1] + 1, 0] : [hiBase[0], hiBase[1], hiBase[2] + 1];
      if (cmp(v, lo) >= 0 && cmp(v, hi) < 0) return true;
      continue;
    }
    const parts = alt.split(/[\s,]+/).filter(Boolean);
    let ok = true;
    for (const part of parts) {
      const r = partSatisfied(part, v);
      if (r === null) { sawUnknown = true; ok = false; break; }
      if (!r) { ok = false; break; }
    }
    if (ok) return true;
  }
  return sawUnknown ? null : false;
}
