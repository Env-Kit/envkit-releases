import { nextRun } from '../../../shared/cron-expr';

/** A plain-words schedule: an i18n key under `cron.describe` + its params, or null when no phrase fits. */
export interface CronPhrase {
  key: 'everyMinute' | 'everyNMinutes' | 'hourly' | 'hourlyAt' | 'everyNHours' | 'dailyAt' | 'weeklyAt' | 'monthlyAt';
  params?: Record<string, string | number>;
}

const num = (s: string) => (/^\d+$/.test(s) ? Number(s) : null);
const step = (s: string) => {
  const m = /^\*\/(\d+)$/.exec(s);
  return m ? Number(m[1]) : null;
};

function clock(h: number, m: number, lang: string): string {
  const d = new Date(2026, 0, 5, h, m);
  return new Intl.DateTimeFormat(lang, { hour: '2-digit', minute: '2-digit' }).format(d);
}

export function weekday(dow: number, lang: string): string {
  // 2026-01-04 is a Sunday; cron weekday 0 (and 7) = Sunday.
  return new Intl.DateTimeFormat(lang, { weekday: 'long' }).format(new Date(2026, 0, 4 + (dow % 7)));
}

/** Describe the common shapes; anything fancier stays as its expression. */
export function describeCron(expr: string, lang = 'en'): CronPhrase | null {
  const f = expr.trim().split(/\s+/);
  if (f.length !== 5) return null;
  const [mi, h, dom, mon, dow] = f;
  if (mon !== '*') return null;
  const anyDay = dom === '*' && dow === '*';
  if (mi === '*' && h === '*' && anyDay) return { key: 'everyMinute' };
  const sMin = step(mi);
  if (sMin && h === '*' && anyDay) return sMin === 1 ? { key: 'everyMinute' } : { key: 'everyNMinutes', params: { n: sMin } };
  const m = num(mi);
  if (m === null) return null;
  if (h === '*' && anyDay) return m === 0 ? { key: 'hourly' } : { key: 'hourlyAt', params: { m: String(m).padStart(2, '0') } };
  const sHour = step(h);
  if (sHour && anyDay && m === 0) return { key: 'everyNHours', params: { n: sHour } };
  const hr = num(h);
  if (hr === null) return null;
  const time = clock(hr, m, lang);
  if (anyDay) return { key: 'dailyAt', params: { time } };
  const d = num(dow);
  if (dom === '*' && d !== null) return { key: 'weeklyAt', params: { day: weekday(d, lang), time } };
  const day = num(dom);
  if (dow === '*' && day !== null) return { key: 'monthlyAt', params: { day, time } };
  return null;
}

/** The next `count` run times after `from` (empty for an invalid expression). */
export function upcomingRuns(expr: string, count: number, from = new Date()): Date[] {
  const out: Date[] = [];
  let cursor = from;
  for (let i = 0; i < count; i++) {
    const next = nextRun(expr, cursor);
    if (!next) break;
    out.push(next);
    cursor = new Date(next.getTime() + 1000);
  }
  return out;
}

/** "in 42 sec" / "3 min ago" in the UI language. */
export function relativeTime(target: Date | string | null | undefined, lang = 'en', now = Date.now()): string {
  if (!target) return '';
  const t = typeof target === 'string' ? new Date(target).getTime() : target.getTime();
  const diff = Math.round((t - now) / 1000);
  const abs = Math.abs(diff);
  const rtf = new Intl.RelativeTimeFormat(lang, { numeric: 'auto', style: 'short' });
  if (abs < 60) return rtf.format(diff, 'second');
  if (abs < 3600) return rtf.format(Math.round(diff / 60), 'minute');
  if (abs < 86400) return rtf.format(Math.round(diff / 3600), 'hour');
  return rtf.format(Math.round(diff / 86400), 'day');
}
