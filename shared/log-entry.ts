/**
 * Log-entry timestamps, shared by the renderer viewer (tinting, entry grouping,
 * the combined view's merge) and the engine's whole-file search (#143), so a
 * "log entry" means the same thing in both: a line that starts with one of
 * these timestamps plus the lines after it that don't.
 *
 *   2026/10/14 18:20:01 [error] …          (nginx)
 *   [14-Oct-2026 18:20:01 UTC] PHP …        (php)
 *   [2026-10-14 18:20:01] local.ERROR: …    (laravel / monolog)
 *   2026-10-14T18:20:01.123456Z 0 [Note] …  (mysql)
 *   2026-10-14 18:20:01.123 UTC [123] LOG:  (postgres)
 *   1:M 14 Oct 2026 18:20:01.123 * …        (redis)
 *     2026-10-27 03:40:12 App\Jobs\X … RUNNING  (artisan queue:work / schedule:work)
 *
 * Artisan's console output indents its lines by two spaces, so a short indent
 * is allowed before the timestamp. Group 1 is the timestamp alone; the line's
 * rest starts after the whole match (`m[0]`), not after group 1.
 */
export const LOG_TIMESTAMP_RE =
  /^[ \t]{0,4}(\[?\d{4}[-/]\d{2}[-/]\d{2}[ T]\d{2}:\d{2}:\d{2}(?:[.,]\d+)?(?:Z|[+-]\d{2}:?\d{2}| [A-Z]{2,5})?\]?|\[\d{2}-[A-Za-z]{3}-\d{4} \d{2}:\d{2}:\d{2}(?: [A-Za-z/_]+)?\]|\d+:[A-Z] \d{2} [A-Za-z]{3} \d{4} \d{2}:\d{2}:\d{2}(?:\.\d+)?)/;

/** Lines one entry may hold before the next line starts a new one (a runaway dump can't swallow the view). */
export const MAX_ENTRY_LINES = 500;

/** Returns [timestamp, rest] when the line starts with a timestamp, else null. */
export function splitTimestamp(line: string): [string, string] | null {
  const m = LOG_TIMESTAMP_RE.exec(line);
  return m ? [m[1]!, line.slice(m[0].length)] : null;
}

const MONTHS: Record<string, number> = {
  jan: 0, feb: 1, mar: 2, apr: 3, may: 4, jun: 5, jul: 6, aug: 7, sep: 8, oct: 9, nov: 10, dec: 11,
};

const ISO_RE = /^\[?(\d{4})[-/](\d{2})[-/](\d{2})[ T](\d{2}):(\d{2}):(\d{2})(?:[.,](\d+))?(Z|[+-]\d{2}:?\d{2}| [A-Z]{2,5})?\]?$/;
const PHP_RE = /^\[(\d{2})-([A-Za-z]{3})-(\d{4}) (\d{2}):(\d{2}):(\d{2})(?: ([A-Za-z/_]+))?\]$/;
const REDIS_RE = /^\d+:[A-Z] (\d{2}) ([A-Za-z]{3}) (\d{4}) (\d{2}):(\d{2}):(\d{2})(?:\.(\d+))?$/;

function fracMs(frac: string | undefined): number {
  return frac ? Number(`0.${frac}`) * 1000 : 0;
}

function build(utc: boolean, y: number, mo: number, d: number, h: number, mi: number, s: number, ms: number): number | null {
  if (mo < 0 || mo > 11 || d < 1 || d > 31 || h > 23 || mi > 59 || s > 60) return null;
  const t = utc ? Date.UTC(y, mo, d, h, mi, s, ms) : new Date(y, mo, d, h, mi, s, ms).getTime();
  return Number.isFinite(t) ? t : null;
}

const isUtcName = (zone: string | undefined): boolean => /^(?:UTC|GMT|Z)$/i.test((zone ?? '').trim());

/**
 * Epoch milliseconds of a timestamp {@link splitTimestamp} returned, or null.
 * An explicit zone (`Z`, `+02:00`, ` UTC`/` GMT`) is honoured; anything else
 * (no zone, a named zone like ` CEST` or `Europe/Berlin`) is read as local time
 * — what nginx, Apache, Redis and PHP's default ini write. Never invents a
 * value: an unparseable stamp is null, not "now".
 */
export function timestampMs(ts: string): number | null {
  let m = ISO_RE.exec(ts);
  if (m) {
    const zone = m[8];
    const y = Number(m[1]);
    const mo = Number(m[2]) - 1;
    const base = [Number(m[3]), Number(m[4]), Number(m[5]), Number(m[6]), fracMs(m[7])] as const;
    if (zone && /^[+-]/.test(zone)) {
      const sign = zone.startsWith('-') ? -1 : 1;
      const digits = zone.slice(1).replace(':', '');
      const offsetMin = sign * (Number(digits.slice(0, 2)) * 60 + Number(digits.slice(2, 4)));
      const t = build(true, y, mo, ...base);
      return t === null ? null : t - offsetMin * 60_000;
    }
    return build(zone === 'Z' || isUtcName(zone), y, mo, ...base);
  }
  m = PHP_RE.exec(ts);
  if (m) {
    const mo = MONTHS[m[2]!.toLowerCase()];
    if (mo === undefined) return null;
    return build(isUtcName(m[7]), Number(m[3]), mo, Number(m[1]), Number(m[4]), Number(m[5]), Number(m[6]), 0);
  }
  m = REDIS_RE.exec(ts);
  if (m) {
    const mo = MONTHS[m[2]!.toLowerCase()];
    if (mo === undefined) return null;
    return build(false, Number(m[3]), mo, Number(m[1]), Number(m[4]), Number(m[5]), Number(m[6]), fracMs(m[7]));
  }
  return null;
}

/** Epoch ms of a line's leading timestamp, or null when it has none / it doesn't parse. */
export function lineTimestampMs(line: string): number | null {
  const ts = splitTimestamp(line);
  return ts ? timestampMs(ts[0]) : null;
}
