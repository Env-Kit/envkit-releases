/**
 * Minimal standard 5-field cron expression engine (no dependency):
 *   minute hour day-of-month month day-of-week
 * Supports wildcards, step values (slash-N), ranges (a-b), range steps, comma
 * lists, and single values. Day-of-week accepts 0-7 (0 and 7 = Sunday). Enough
 * for the common cases (incl. Laravel's every-minute scheduler) without pulling
 * in a cron library.
 */

export interface CronError {
  message: string;
}

interface Field {
  min: number;
  max: number;
}

const FIELDS: Field[] = [
  { min: 0, max: 59 }, // minute
  { min: 0, max: 23 }, // hour
  { min: 1, max: 31 }, // day of month
  { min: 1, max: 12 }, // month
  { min: 0, max: 6 }, // day of week (after normalizing 7→0)
];

/** Parse one field into the explicit set of matching values, or null on error. */
function parseField(spec: string, idx: number): Set<number> | null {
  const { min, max } = FIELDS[idx];
  const out = new Set<number>();
  for (const part of spec.split(',')) {
    const piece = part.trim();
    if (!piece) return null;
    let range = piece;
    let step = 1;
    const slash = piece.split('/');
    if (slash.length === 2) {
      range = slash[0];
      step = Number(slash[1]);
      if (!Number.isInteger(step) || step < 1) return null;
    } else if (slash.length > 2) {
      return null;
    }

    let lo = min;
    let hi = max;
    if (range !== '*') {
      const bounds = range.split('-');
      if (bounds.length === 1) {
        if (bounds[0] === '') return null;
        const v = Number(bounds[0]);
        if (!Number.isInteger(v)) return null;
        lo = hi = v;
      } else if (bounds.length === 2) {
        if (bounds[0] === '' || bounds[1] === '') return null; // reject "-5", "5-"
        lo = Number(bounds[0]);
        hi = Number(bounds[1]);
        if (!Number.isInteger(lo) || !Number.isInteger(hi)) return null;
      } else {
        return null;
      }
    }
    // Day-of-week accepts 0-7 with BOTH 0 and 7 meaning Sunday. Validate against 7,
    // then fold 7→0 per value — so ranges like 1-7 and 0-7 expand to every day
    // (folding the bounds first would make 1-7 → 1..0 = empty/invalid).
    const upper = idx === 4 ? 7 : max;
    if (lo < min || hi > upper || lo > hi) return null;
    for (let v = lo; v <= hi; v += step) out.add(idx === 4 ? v % 7 : v);
  }
  return out.size ? out : null;
}

export interface ParsedCron {
  minute: Set<number>;
  hour: Set<number>;
  dom: Set<number>;
  month: Set<number>;
  dow: Set<number>;
  /** True when the field was an unrestricted `*` (matters for dom/dow semantics). */
  domAny: boolean;
  dowAny: boolean;
}

/** Parse a 5-field cron expression, or return a CronError. */
export function parseCron(expr: string): ParsedCron | CronError {
  const parts = expr.trim().split(/\s+/);
  if (parts.length !== 5) {
    return { message: 'Cron expression must have 5 fields: minute hour day month weekday.' };
  }
  const sets = parts.map((p, i) => parseField(p, i));
  if (sets.some((s) => s === null)) {
    return { message: `Invalid cron expression: "${expr}".` };
  }
  const [minute, hour, dom, month, dow] = sets as Set<number>[];
  return {
    minute,
    hour,
    dom,
    month,
    dow,
    domAny: parts[2].trim() === '*',
    dowAny: parts[4].trim() === '*',
  };
}

/** Does `date` (local time) satisfy the cron expression at minute granularity? */
export function cronMatches(parsed: ParsedCron, date: Date): boolean {
  if (!parsed.minute.has(date.getMinutes())) return false;
  if (!parsed.hour.has(date.getHours())) return false;
  if (!parsed.month.has(date.getMonth() + 1)) return false;

  const domOk = parsed.dom.has(date.getDate());
  const dowOk = parsed.dow.has(date.getDay());
  // Standard cron: when BOTH day-of-month and day-of-week are restricted, the job
  // runs if EITHER matches; if one is `*`, only the other constrains.
  if (!parsed.domAny && !parsed.dowAny) return domOk || dowOk;
  if (!parsed.domAny) return domOk;
  if (!parsed.dowAny) return dowOk;
  return true;
}

/**
 * Next run strictly after `from` (local time), or null if none within ~13 months.
 * Brute-forces minute by minute — simple and correct for a desktop scheduler.
 */
export function nextRun(expr: string, from: Date): Date | null {
  const parsed = parseCron(expr);
  if ('message' in parsed) return null;
  const d = new Date(from.getTime());
  d.setSeconds(0, 0);
  d.setMinutes(d.getMinutes() + 1);
  const limit = 366 * 24 * 60; // a year+ of minutes
  for (let i = 0; i < limit; i++) {
    if (cronMatches(parsed, d)) return new Date(d.getTime());
    d.setMinutes(d.getMinutes() + 1);
  }
  return null;
}
