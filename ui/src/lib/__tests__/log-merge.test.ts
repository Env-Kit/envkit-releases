import { describe, expect, it } from 'vitest';
import { capLines, mergeLogStreams, oncePerFile, perStreamLineBudget } from '../log-merge';
import { filterLogEntries, markerLine } from '../log-lines';

/** Merged rows as "<src>|<text>" for compact assertions. */
function rows(texts: string[]): string[] {
  return mergeLogStreams(texts).entries.flatMap((e) => e.lines.map((l) => `${l.src}|${l.marker ? `marker:${l.marker.kind}` : l.text}`));
}

describe('combined log view merge (#143)', () => {
  it('takes the newest file of a channel once, not also under its own name', () => {
    const sources = [
      { id: 'site:shop:access', path: '/logs/access.log' },
      { id: 'laravel:shop:latest:laravel', path: '/shop/laravel.log', logical: true },
      { id: 'laravel:shop:laravel.log', path: '/shop/laravel.log' },
      { id: 'laravel:shop:laravel-2026-10-13.log', path: '/shop/laravel-2026-10-13.log' },
    ];
    expect(oncePerFile(sources).map(({ source, also }) => [source.id, also])).toEqual([
      ['site:shop:access', []],
      ['laravel:shop:latest:laravel', ['laravel:shop:laravel.log']],
      ['laravel:shop:laravel-2026-10-13.log', []],
    ]);
  });

  it('orders entries from several files by timestamp, tagging each with its file', () => {
    const laravel = '[2026-10-14 10:00:01] local.INFO: a1\n[2026-10-14 10:00:05] local.INFO: a2\n';
    const nginx = '2026/10/14 10:00:03 [error] 1#1: n1\n2026/10/14 10:00:07 [error] 1#1: n2\n';
    expect(rows([laravel, nginx])).toEqual([
      '0|[2026-10-14 10:00:01] local.INFO: a1',
      '1|2026/10/14 10:00:03 [error] 1#1: n1',
      '0|[2026-10-14 10:00:05] local.INFO: a2',
      '1|2026/10/14 10:00:07 [error] 1#1: n2',
    ]);
  });

  it('keeps a multi-line exception whole and in order', () => {
    const app = [
      '[2026-10-14 10:00:02] local.ERROR: boom',
      '[stacktrace]',
      '#0 /app/a.php(1): x()',
      '#1 {main}',
      '[2026-10-14 10:00:09] local.INFO: later',
    ].join('\n');
    const php = '[14-Oct-2026 10:00:04] PHP Warning: w\n';
    expect(rows([app, php])).toEqual([
      '0|[2026-10-14 10:00:02] local.ERROR: boom',
      '0|[stacktrace]',
      '0|#0 /app/a.php(1): x()',
      '0|#1 {main}',
      '1|[14-Oct-2026 10:00:04] PHP Warning: w',
      '0|[2026-10-14 10:00:09] local.INFO: later',
    ]);
    const merged = mergeLogStreams([app, php]);
    // The continuation rows still belong to the entry above.
    expect(merged.entries[0]!.lines.slice(1).every((l) => l.cont)).toBe(true);
    expect(merged.total).toBe(6);
  });

  it('never invents a time: untimed lines keep file order right after their predecessor', () => {
    const dev = 'compiling...\ncompiled ok\n';
    const app = '[2026-10-14 10:00:01] local.INFO: a\n';
    const nginx = '2026/10/14 09:59:00 [notice] start\nplain tail line\n2026/10/14 10:00:30 [error] e\n';
    expect(rows([app, dev, nginx])).toEqual([
      '1|compiling...',
      '1|compiled ok',
      '2|2026/10/14 09:59:00 [notice] start',
      '2|plain tail line', // a continuation of the nginx entry above, not re-timed
      '0|[2026-10-14 10:00:01] local.INFO: a',
      '2|2026/10/14 10:00:30 [error] e',
    ]);
  });

  it('a stream that starts mid-entry keeps those lines before its first stamp', () => {
    const a = '#3 frame from an older entry\n[2026-10-14 10:00:05] local.INFO: a\n';
    const b = '[2026-10-14 10:00:01] local.INFO: b\n';
    expect(rows([a, b])).toEqual([
      '0|#3 frame from an older entry',
      '1|[2026-10-14 10:00:01] local.INFO: b',
      '0|[2026-10-14 10:00:05] local.INFO: a',
    ]);
  });

  it('is stable: equal timestamps keep the listed file order, and each file keeps its own order', () => {
    const a = '[2026-10-14 10:00:00] local.INFO: a1\n[2026-10-14 10:00:00] local.INFO: a2\n';
    const b = '[2026-10-14 10:00:00] local.INFO: b1\n';
    expect(rows([a, b])).toEqual([
      '0|[2026-10-14 10:00:00] local.INFO: a1',
      '0|[2026-10-14 10:00:00] local.INFO: a2',
      '1|[2026-10-14 10:00:00] local.INFO: b1',
    ]);
  });

  it('keeps continuity markers in place and numbers rows uniquely', () => {
    const a = `[2026-10-14 10:00:00] local.INFO: a1\n${markerLine({ kind: 'rotated', file: 'a.log' })}[2026-10-14 10:00:10] local.INFO: a2\n`;
    const b = '[2026-10-14 10:00:05] local.INFO: b1\n';
    const merged = mergeLogStreams([a, b]);
    expect(rows([a, b])).toEqual([
      '0|[2026-10-14 10:00:00] local.INFO: a1',
      '0|marker:rotated',
      '1|[2026-10-14 10:00:05] local.INFO: b1',
      '0|[2026-10-14 10:00:10] local.INFO: a2',
    ]);
    const ns = merged.entries.flatMap((e) => e.lines.map((l) => l.n));
    expect(ns).toEqual([1, 2, 3, 4]);
    expect(merged.total).toBe(3);
  });

  it('shows the merged stream newest first when asked', () => {
    const app = '[2026-10-14 10:00:01] local.INFO: early\n[2026-10-14 10:00:09] local.INFO: late\n';
    const merged = mergeLogStreams([app]);
    const { kept } = filterLogEntries(merged.entries, { query: '', level: 'all', order: 'desc' });
    expect(kept.map((e) => e.lines[0]!.text)).toEqual([
      '[2026-10-14 10:00:09] local.INFO: late',
      '[2026-10-14 10:00:01] local.INFO: early',
    ]);
  });

  it('filters merged entries whole (a match in a frame keeps the exception)', () => {
    const app = '[2026-10-14 10:00:02] local.ERROR: boom\n#0 /app/Needle.php(1)\n[2026-10-14 10:00:03] local.INFO: ok\n';
    const merged = mergeLogStreams([app, '2026/10/14 10:00:01 [error] other\n']);
    const { kept } = filterLogEntries(merged.entries, { query: 'needle', level: 'all', order: 'asc' });
    expect(kept.flatMap((e) => e.lines.map((l) => l.text))).toEqual(['[2026-10-14 10:00:02] local.ERROR: boom', '#0 /app/Needle.php(1)']);
  });

  it('caps memory per file', () => {
    const text = Array.from({ length: 50 }, (_, i) => `l${i}`).join('\n') + '\n';
    const r = capLines(text, 10);
    expect(r.dropped).toBe(true);
    expect(r.text.split('\n').filter(Boolean)).toEqual(Array.from({ length: 10 }, (_, i) => `l${40 + i}`));
    expect(capLines('a\nb\n', 10)).toEqual({ text: 'a\nb\n', dropped: false });
    expect(perStreamLineBudget(3) * 3).toBeLessThanOrEqual(6000);
    expect(perStreamLineBudget(100)).toBe(200);
  });
});
