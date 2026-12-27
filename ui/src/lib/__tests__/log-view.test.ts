import { describe, expect, it } from 'vitest';
import { countLevels, parseLogEntries, type EntryLevel } from '@shared/log-parse';
import {
  appendChunk,
  canDeleteLog,
  compileMatcher,
  filterEntries,
  findEntryAt,
  levelChips,
  pageContaining,
  pageOf,
  type LiveState,
} from '../log-view';

const LEVEL_WORDS = ['ERROR', 'INFO', 'WARNING', 'DEBUG', 'INFO', 'INFO', 'NOTICE', 'CRITICAL', 'INFO', 'DEBUG'];

/** `n` Laravel entries; every 5th carries a stack trace, every 3rd JSON context. */
function laravelLog(n: number): string {
  const parts: string[] = [];
  for (let i = 0; i < n; i++) {
    const lvl = LEVEL_WORDS[i % LEVEL_WORDS.length];
    const ss = String(i % 60).padStart(2, '0');
    const ctx = i % 3 === 0 ? ` {"userId":${i},"path":"/orders/${i}"}` : '';
    parts.push(`[2026-10-20 10:${String(Math.floor(i / 60) % 60).padStart(2, '0')}:${ss}] local.${lvl}: Request ${i} handled ${i % 11 === 0 ? 'needle' : 'ok'}${ctx} []\n`);
    if (i % 5 === 0) {
      parts.push('[stacktrace]\n#0 /app/vendor/laravel/framework/src/Foo.php(12): Foo->bar()\n#1 /app/app/Http/Kernel.php(40): App\\Kernel->handle()\n#2 {main}\n');
    }
  }
  return parts.join('');
}

const none = new Set<EntryLevel>();

describe('filter / sort / paginate', () => {
  const entries = parseLogEntries(laravelLog(100), { format: 'laravel' }).entries;

  it('orders newest first by default and oldest first on request', () => {
    const newest = filterEntries(entries, { text: '', regex: false, hidden: none, order: 'newest' }).indices;
    expect(newest[0]).toBe(99);
    expect(newest).toHaveLength(100);
    const oldest = filterEntries(entries, { text: '', regex: false, hidden: none, order: 'oldest' }).indices;
    expect(oldest[0]).toBe(0);
  });

  it('matches the whole entry (stack frames too), case-insensitively', () => {
    const r = filterEntries(entries, { text: 'KERNEL.PHP', regex: false, hidden: none, order: 'oldest' });
    expect(r.indices).toEqual(Array.from({ length: 20 }, (_, i) => i * 5));
  });

  it('supports regex and reports an invalid one (matching nothing)', () => {
    expect(filterEntries(entries, { text: 'Request \\d+ handled needle', regex: true, hidden: none, order: 'oldest' }).indices).toHaveLength(10);
    const bad = filterEntries(entries, { text: '(', regex: true, hidden: none, order: 'oldest' });
    expect(bad.error).toBeTruthy();
    expect(bad.indices).toEqual([]);
    expect(compileMatcher('  ', true).match).toBeNull();
  });

  it('hides levels that are toggled off', () => {
    const r = filterEntries(entries, { text: '', regex: false, hidden: new Set(['info', 'debug']), order: 'oldest' });
    const counts = countLevels(entries);
    expect(r.indices).toHaveLength(100 - counts.info - counts.debug);
    expect(r.indices.every((i) => !['info', 'debug'].includes(entries[i]!.level))).toBe(true);
  });

  it('paginates and clamps', () => {
    expect(pageOf(120, 0, 50)).toEqual({ page: 0, pages: 3, start: 0, end: 50 });
    expect(pageOf(120, 2, 50)).toEqual({ page: 2, pages: 3, start: 100, end: 120 });
    expect(pageOf(120, 9, 50).page).toBe(2);
    expect(pageOf(0, 3, 50)).toEqual({ page: 0, pages: 1, start: 0, end: 0 });
    expect(pageContaining(149, 50)).toBe(2);
  });

  it('finds the entry containing a byte offset', () => {
    const e = entries[42]!;
    expect(findEntryAt(entries, e.offset)).toBe(42);
    expect(findEntryAt(entries, e.offset + e.length - 1)).toBe(42);
    expect(findEntryAt(entries, 10 ** 9)).toBe(-1);
  });
});

describe('level chips', () => {
  it('lists present levels most severe first, folding the rarest beyond five', () => {
    const counts = { emergency: 0, alert: 1, critical: 2, error: 40, warning: 30, notice: 1, info: 300, debug: 4, none: 0 };
    const chips = levelChips(counts, new Set());
    expect(chips.map((c) => c.level)).toEqual(['alert', 'critical', 'error', 'warning', 'notice', 'info', 'debug']);
    // 7 present → 2 fold: the rarest non-error levels (notice 1, debug 4).
    expect(chips.filter((c) => c.rare).map((c) => c.level)).toEqual(['notice', 'debug']);
  });

  it('never folds a hidden level and keeps one hidden at zero visible', () => {
    const counts = { emergency: 0, alert: 0, critical: 0, error: 1, warning: 0, notice: 0, info: 0, debug: 0, none: 0 };
    expect(levelChips(counts, new Set(['debug'])).map((c) => [c.level, c.count])).toEqual([
      ['error', 1],
      ['debug', 0],
    ]);
  });
});

describe('live appends', () => {
  const text = laravelLog(10);

  it('parses whole lines, carries a partial line and continues the last entry', () => {
    let state: LiveState = { format: 'laravel', entries: [], dropped: 0, next: 0, carry: '' };
    const whole = parseLogEntries(text, { format: 'laravel' }).entries;
    // Feed it in awkward 37-char chunks.
    let offset = 0;
    for (let i = 0; i < text.length; i += 37) {
      const chunk = text.slice(i, i + 37);
      state = appendChunk(state, chunk, offset).state;
      offset += Buffer.byteLength(chunk);
    }
    expect(state.carry).toBe('');
    expect(state.entries.map((e) => [e.offset, e.length, e.lines])).toEqual(whole.map((e) => [e.offset, e.length, e.lines]));
  });

  it('restarts at a chunk after a gap and trims an overlapping one', () => {
    const base: LiveState = { format: 'laravel', entries: [], dropped: 0, next: 0, carry: '' };
    const gap = appendChunk(base, '[2026-10-20 10:00:00] local.INFO: later\n', 5000).state;
    expect(gap.entries[0]!.offset).toBe(5000);
    const line = '[2026-10-20 10:00:01] local.INFO: next\n';
    const once = appendChunk(gap, line, gap.next).state;
    const overlap = appendChunk(gap, `${'[2026-10-20 10:00:00] local.INFO: later\n'}${line}`, 5000).state;
    expect(overlap.entries.map((e) => e.offset)).toEqual(once.entries.map((e) => e.offset));
  });
});

describe('delete policy', () => {
  it('offers delete only for per-request and rotated logs', () => {
    expect(canDeleteLog({ kind: 'laravel', label: 'shop.test laravel.log' })).toBe(true);
    expect(canDeleteLog({ kind: 'custom', label: 'storage/logs/x.log' })).toBe(true);
    expect(canDeleteLog({ kind: 'laravel', label: 'x', logical: true })).toBe(false);
    expect(canDeleteLog({ kind: 'nginx', label: 'Nginx 1.27.4 error.log' })).toBe(false);
    expect(canDeleteLog({ kind: 'mysql', label: 'MySQL 8.4 mysql.log', path: '/d/mysql.log' })).toBe(false);
    expect(canDeleteLog({ kind: 'nginx', label: 'Nginx error.log.1' })).toBe(true);
    expect(canDeleteLog({ kind: 'php', label: 'PHP php-2026-10-01.log' })).toBe(true);
  });
});

describe('performance (100k entries)', () => {
  it('parses, counts, filters and pages 100k entries within budget', () => {
    const text = laravelLog(100_000);
    const t0 = performance.now();
    const { entries } = parseLogEntries(text, { format: 'laravel' });
    const tParse = performance.now() - t0;
    expect(entries).toHaveLength(100_000);

    const t1 = performance.now();
    const counts = countLevels(entries);
    const all = filterEntries(entries, { text: '', regex: false, hidden: new Set(['debug']), order: 'newest' });
    const first = filterEntries(entries, { text: 'needle', regex: false, hidden: none, order: 'newest' }); // builds the lower-case cache
    const again = filterEntries(entries, { text: 'needl', regex: false, hidden: none, order: 'newest' });
    const rx = filterEntries(entries, { text: 'Request \\d+5 handled', regex: true, hidden: none, order: 'oldest' });
    const page = pageOf(first.indices.length, 3, 50);
    const tFilter = performance.now() - t1;

    expect(counts.debug).toBe(20_000);
    expect(all.indices).toHaveLength(80_000);
    expect(first.indices.length).toBe(again.indices.length);
    expect(rx.indices.length).toBeGreaterThan(0);
    expect(page.end - page.start).toBe(50);
    // Budgets are generous for slow CI runners; typical numbers are printed below.
    // eslint-disable-next-line no-console
    console.log(`[perf] 100k entries (${(text.length / 1024 / 1024).toFixed(1)} MB): parse ${tParse.toFixed(0)} ms, counts+4 filters ${tFilter.toFixed(0)} ms`);
    expect(tParse).toBeLessThan(2500);
    expect(tFilter).toBeLessThan(2500);
  });
});
