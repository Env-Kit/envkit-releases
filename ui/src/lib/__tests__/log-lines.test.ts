import { describe, expect, it } from 'vitest';
import { buildLogLines, lineLevel, markerLine, splitTimestamp, tokenizeLogText } from '../log-lines';

describe('lineLevel', () => {
  it('reads severity from common service formats', () => {
    expect(lineLevel('2026/10/14 18:20:01 [error] 123#0: *1 open() failed')).toBe('error');
    expect(lineLevel('[14-Oct-2026 18:20:01 UTC] PHP Fatal error:  Uncaught Exception')).toBe('error');
    expect(lineLevel('2026-10-14T18:20:01Z 0 [Warning] [MY-010068] CA certificate')).toBe('warn');
    expect(lineLevel('[14-Oct-2026] PHP Deprecated:  strlen()')).toBe('warn');
    expect(lineLevel('2026-10-14 18:20:01 UTC [1] LOG:  database system is ready')).toBe('info');
    expect(lineLevel('2026/10/14 12:00:00 [notice] 123#0: signal process started')).toBe('info');
    expect(lineLevel('')).toBeNull();
    expect(lineLevel('    at App\\Foo->bar()')).toBeNull();
  });
});

describe('splitTimestamp', () => {
  it('splits the leading timestamp off', () => {
    expect(splitTimestamp('2026/10/14 18:20:01 [error] x')).toEqual(['2026/10/14 18:20:01', ' [error] x']);
    expect(splitTimestamp('[14-Oct-2026 18:20:01 UTC] PHP x')?.[0]).toBe('[14-Oct-2026 18:20:01 UTC]');
    expect(splitTimestamp('2026-10-14T18:20:01.123456Z 0 [Note]')?.[0]).toBe('2026-10-14T18:20:01.123456Z');
    expect(splitTimestamp('1:M 14 Oct 2026 18:20:01.123 * Ready')?.[0]).toBe('1:M 14 Oct 2026 18:20:01.123');
    expect(splitTimestamp('no timestamp here')).toBeNull();
  });
});

describe('buildLogLines', () => {
  const log = 'a info started\nb [error] boom\nc warning slow\nd plain\n';

  it('numbers lines, counts levels, drops the trailing blank', () => {
    const r = buildLogLines(log, { query: '', level: 'all', order: 'asc' });
    expect(r.total).toBe(4);
    expect([r.errors, r.warnings]).toEqual([1, 1]);
    expect(r.lines.map((l) => l.n)).toEqual([1, 2, 3, 4]);
  });

  it('filters by text and level, keeps original numbers, and reverses', () => {
    expect(buildLogLines(log, { query: 'BOOM', level: 'all', order: 'asc' }).lines.map((l) => l.n)).toEqual([2]);
    expect(buildLogLines(log, { query: '', level: 'warn', order: 'asc' }).lines.map((l) => l.n)).toEqual([2, 3]);
    expect(buildLogLines(log, { query: '', level: 'error', order: 'desc' }).lines.map((l) => l.n)).toEqual([2]);
    expect(buildLogLines(log, { query: '', level: 'all', order: 'desc' }).lines[0].n).toBe(4);
  });
});

describe('buildLogLines — whole entries (#143)', () => {
  // A Laravel log: an INFO entry, an ERROR with its stack trace, another INFO.
  const laravel = [
    '[2026-10-12 10:00:00] local.INFO: user signed in',
    '[2026-10-12 10:00:05] local.ERROR: Payment failed {"exception":"[object] (RuntimeException(code: 0): Payment failed at /app/Pay.php:42)',
    '[stacktrace]',
    '#0 /app/vendor/laravel/framework/src/Pipeline.php(180): App\\Pay->charge()',
    '#1 {main}',
    '"}',
    '[2026-10-12 10:01:00] local.INFO: user signed out',
    '',
  ].join('\n');
  const ns = (r: { lines: { n: number }[] }) => r.lines.map((l) => l.n);

  it('keeps a stack trace with its entry under the errors filter', () => {
    const r = buildLogLines(laravel, { query: '', level: 'error', order: 'asc' });
    expect(ns(r)).toEqual([2, 3, 4, 5, 6]);
    expect(r.lines.slice(1).every((l) => l.cont && l.level === 'error')).toBe(true);
    expect([r.errors, r.warnings]).toEqual([1, 0]);
  });

  it('a search that matches one frame keeps the whole entry', () => {
    expect(ns(buildLogLines(laravel, { query: 'Pipeline.php', level: 'all', order: 'asc' }))).toEqual([2, 3, 4, 5, 6]);
  });

  it('newest-first reverses entries but not the frames inside one', () => {
    expect(ns(buildLogLines(laravel, { query: '', level: 'all', order: 'desc' }))).toEqual([7, 2, 3, 4, 5, 6, 1]);
  });

  it('lines before the first timestamp stay standalone (a tail that starts mid-entry)', () => {
    const r = buildLogLines(`#3 orphan frame\n${laravel}`, { query: '', level: 'all', order: 'asc' });
    expect(r.lines[0]).toMatchObject({ n: 1, text: '#3 orphan frame' });
    expect(r.lines[0]?.cont).toBeUndefined();
    expect(r.total).toBe(8);
  });

  it('keeps continuity markers in place whatever the filter', () => {
    const content = `${laravel}${markerLine({ kind: 'switched', file: 'laravel-2026-10-13.log' })}[2026-10-13 00:00:01] local.INFO: new day\n`;
    const r = buildLogLines(content, { query: 'nothing matches this', level: 'all', order: 'asc' });
    expect(r.lines).toHaveLength(1);
    expect(r.lines[0]?.marker).toEqual({ kind: 'switched', file: 'laravel-2026-10-13.log' });
    expect(r.matches).toBe(0);
    expect(r.total).toBe(8); // markers are not log lines
  });
});

describe('ANSI in the line list', () => {
  it('strips colour before a line is shown or classified', () => {
    const raw = '\x1b[34mINFO\x1b[0m tls finished cleaning storage units\n';
    const r = buildLogLines(raw, { query: '', level: 'all', order: 'desc' });
    expect(r.lines[0]).toMatchObject({ text: 'INFO tls finished cleaning storage units', level: 'info' });
    expect(r.lines[0]!.text).not.toContain('\x1b');
  });
});

describe('tokenizeLogText', () => {
  const kinds = (s: string) => tokenizeLogText(s).filter((t) => t.kind !== 'text').map((t) => [t.kind, t.text]);

  it('colours nginx level tags, pids and quoted paths', () => {
    expect(kinds(' [error] 79850#0: *3 open() "/x/nginx.pid" failed')).toEqual([
      ['level-error', '[error]'],
      ['pid', '79850#0:'],
      ['pid', '*3'],
      ['string', '"/x/nginx.pid"'],
    ]);
  });

  it('colours postgres and php prefixes and key= names', () => {
    expect(kinds(' EEST [28981] LOG:  listening on IPv4 address "127.0.0.1", port 5432')).toEqual([
      ['pid', '[28981]'],
      ['level-info', 'LOG:'],
      ['string', '"127.0.0.1"'],
    ]);
    expect(kinds(' PHP Warning:  foo')).toEqual([['level-warn', 'PHP Warning:']]);
    expect(kinds(' sync=0.001 s')).toEqual([['key', 'sync=']]);
  });

  it('round-trips the text exactly', () => {
    const line = ' [notice] 1#0: signal process started "x" a=b';
    expect(tokenizeLogText(line).map((t) => t.text).join('')).toBe(line);
  });
});
