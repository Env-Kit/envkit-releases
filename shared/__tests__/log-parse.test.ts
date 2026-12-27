import { describe, expect, it } from 'vitest';
import { timestampMs } from '../log-entry';
import {
  countLevels,
  decodeLogLink,
  detectLogFormat,
  encodeLogLink,
  entryDetails,
  logLinkRoute,
  parseFrame,
  parseLogEntries,
  stripAnsi,
  utf8Length,
  type LogFormat,
} from '../log-parse';

const parse = (text: string, format: LogFormat, baseOffset = 0) => parseLogEntries(text, { format, baseOffset }).entries;

/** Byte offsets must point at the entry's first byte in the file. */
function expectOffsetsMatch(text: string, format: LogFormat) {
  const buf = Buffer.from(text, 'utf8');
  for (const e of parse(text, format)) {
    const at = buf.subarray(e.offset, e.offset + e.length).toString('utf8');
    expect(at.replace(/\r/g, '').replace(/\n$/, '')).toBe(e.text);
  }
}

const LARAVEL = [
  '[2026-10-20 10:00:00] local.INFO: User logged in {"id":5,"name":"Zïad"} []',
  '[2026-10-20 10:01:12] local.ERROR: SQLSTATE[42S02]: Base table or view not found: 1146 Table \'shop.orders\' doesn\'t exist {"userId":1,"exception":"[object] (Illuminate\\\\Database\\\\QueryException(code: 42S02): SQLSTATE[42S02]: Base table not found at /Users/me/shop/vendor/laravel/framework/src/Illuminate/Database/Connection.php:825)',
  '[stacktrace]',
  '#0 /Users/me/shop/vendor/laravel/framework/src/Illuminate/Database/Connection.php(779): Illuminate\\\\Database\\\\Connection->runQueryCallback()',
  '#1 /Users/me/shop/app/Http/Controllers/OrderController.php(42): Illuminate\\\\Database\\\\Query\\\\Builder->get()',
  '#2 [internal function]: App\\\\Http\\\\Controllers\\\\OrderController->index()',
  '#3 {main}',
  '"} ',
  '[2026-10-20 10:02:00] production.WARNING: Cache miss for key «orders» ',
  '[2026-10-20 10:03:00] local.DEBUG: query {"sql":"select * from users where id = ?","bindings":[1],"time":0.42} {"memory":"12 MB"}',
  '[2026-10-20 10:04:00] testing.CRITICAL: Disk almost full',
  '[2026-10-20 10:05:00] local.ERROR: Plain trace without context',
  '#0 /Users/me/shop/app/Jobs/Sync.php(12): App\\Jobs\\Sync->run()',
  '#1 /Users/me/shop/vendor/laravel/framework/src/Illuminate/Queue/CallQueuedHandler.php(130): App\\Jobs\\Sync->handle()',
].join('\n') + '\n';

describe('laravel / monolog', () => {
  it('groups multi-line stack traces into one entry with level, channel and message', () => {
    const entries = parse(LARAVEL, 'laravel');
    expect(entries.map((e) => [e.level, e.channel])).toEqual([
      ['info', 'local'],
      ['error', 'local'],
      ['warning', 'production'],
      ['debug', 'local'],
      ['critical', 'testing'],
      ['error', 'local'],
    ]);
    expect(entries[1]!.lines).toBe(7);
    expect(entries[1]!.message.startsWith('SQLSTATE[42S02]')).toBe(true);
    expect(entries[0]!.time).toBe(new Date(2026, 9, 20, 10, 0, 0).getTime());
  });

  it('extracts the JSON context, the exception and the stack (vendor vs app frames)', () => {
    const entries = parse(LARAVEL, 'laravel');
    const d = entryDetails(entries[1]!, 'laravel');
    expect(d.message).toContain("Table 'shop.orders' doesn't exist");
    expect(d.message).not.toContain('{"userId"');
    expect(d.exception).toBe('Illuminate\\Database\\QueryException');
    expect(d.location).toBe('/Users/me/shop/vendor/laravel/framework/src/Illuminate/Database/Connection.php:825');
    expect(d.context).toEqual({ userId: 1 });
    expect(d.stack?.map((f) => f.vendor)).toEqual([true, false, true, true]);
    expect(d.stack?.[1]).toMatchObject({ file: '/Users/me/shop/app/Http/Controllers/OrderController.php', line: 42 });
  });

  it('reads context + extra, and non-ASCII context values', () => {
    const entries = parse(LARAVEL, 'laravel');
    expect(entryDetails(entries[0]!, 'laravel')).toMatchObject({ message: 'User logged in', context: { id: 5, name: 'Zïad' }, extra: [] });
    expect(entryDetails(entries[3]!, 'laravel')).toMatchObject({ message: 'query', extra: { memory: '12 MB' } });
  });

  it('finds a plain trace when there is no context JSON', () => {
    const d = entryDetails(parse(LARAVEL, 'laravel')[5]!, 'laravel');
    expect(d.message).toBe('Plain trace without context');
    expect(d.stack?.map((f) => f.vendor)).toEqual([false, true]);
  });

  it('keeps exact byte offsets with CRLF and multi-byte characters', () => {
    const crlf = LARAVEL.replace(/\n/g, '\r\n');
    expectOffsetsMatch(crlf, 'laravel');
    expectOffsetsMatch(LARAVEL, 'laravel');
    const entries = parse(crlf, 'laravel');
    expect(entries[1]!.text).not.toContain('\r');
  });

  it('continues the previous entry across live-follow chunks', () => {
    const cut = LARAVEL.indexOf('[stacktrace]');
    const firstPart = LARAVEL.slice(0, cut);
    const a = parseLogEntries(firstPart, { format: 'laravel' }).entries;
    const b = parseLogEntries(LARAVEL.slice(cut), {
      format: 'laravel',
      baseOffset: Buffer.byteLength(firstPart),
      prev: a[a.length - 1],
    });
    expect(b.updatedPrev?.lines).toBe(7);
    expect(b.updatedPrev?.offset).toBe(a[a.length - 1]!.offset);
    const whole = parse(LARAVEL, 'laravel');
    expect(b.updatedPrev?.length).toBe(whole[1]!.length);
    expect(b.entries.length).toBe(4);
    expect(b.entries[0]!.offset).toBe(whole[2]!.offset);
  });
});

describe('php error log', () => {
  const PHP = [
    '[20-Oct-2026 10:00:00 UTC] PHP Warning:  Undefined variable $x in /Users/me/shop/public/index.php on line 7',
    '[20-Oct-2026 10:00:01 UTC] PHP Fatal error:  Uncaught RuntimeException: boom in /Users/me/shop/app/Boom.php:12',
    'Stack trace:',
    '#0 /Users/me/shop/public/index.php(20): App\\Boom->go()',
    '#1 {main}',
    '  thrown in /Users/me/shop/app/Boom.php on line 12',
    '[20-Oct-2026 10:00:02 UTC] PHP Deprecated:  strlen(): Passing null is deprecated',
    '[20-Oct-2026 10:00:03 UTC] PHP Stack trace:',
    '[20-Oct-2026 10:00:03 UTC] PHP   1. {main}() /Users/me/shop/public/index.php:0',
    '[20-Oct-2026 10:00:04] NOTICE: fpm is running, pid 4242',
  ].join('\n');

  it('parses levels, groups traces (incl. timestamped xdebug frames) and detects the exception', () => {
    const entries = parse(PHP, 'php');
    expect(entries.map((e) => e.level)).toEqual(['warning', 'critical', 'notice', 'notice']);
    expect(entries[2]!.lines).toBe(3);
    const d = entryDetails(entries[1]!, 'php');
    expect(d.exception).toBe('RuntimeException');
    expect(d.location).toBe('/Users/me/shop/app/Boom.php:12');
    expect(d.stack?.length).toBe(2);
    expect(d.stackNotes).toEqual(['  thrown in /Users/me/shop/app/Boom.php on line 12']);
    expect(entryDetails(entries[2]!, 'php').stack?.[0]).toMatchObject({ file: '/Users/me/shop/public/index.php', line: 0, vendor: true });
    expect(entries[0]!.time).toBe(Date.UTC(2026, 9, 20, 10, 0, 0));
    expect(detectLogFormat(PHP)).toBe('php');
  });
});

describe('nginx / apache', () => {
  const NGINX_ERR = [
    '2026/10/20 10:00:00 [error] 4242#0: *17 FastCGI sent in stderr: "PHP message: PHP Warning:  oops" while reading response header from upstream, client: 127.0.0.1, server: shop.test',
    '2026/10/20 10:00:01 [warn] 4242#0: conflicting server name "shop.test" on 0.0.0.0:80, ignored',
    '2026/10/20 10:00:02 [notice] 4242#0: signal process started',
    '2026/10/20 10:00:03 [emerg] 4242#0: bind() to 0.0.0.0:80 failed (48: Address already in use)',
  ].join('\n');
  const ACCESS = [
    '127.0.0.1 - - [20/Oct/2026:10:00:00 +0200] "GET /api/orders?page=2 HTTP/1.1" 200 5123 "https://shop.test/" "Mozilla/5.0 (Macintosh)" 0.042',
    '127.0.0.1 - - [20/Oct/2026:10:00:01 +0200] "POST /login HTTP/2.0" 302 0 "-" "curl/8.4.0"',
    '::1 - admin [20/Oct/2026:10:00:02 +0200] "GET /missing HTTP/1.1" 404 153 "-" "Mozilla/5.0 \\"quoted\\""',
    '127.0.0.1 - - [20/Oct/2026:10:00:03 +0200] "GET /boom HTTP/1.1" 500 12',
    '127.0.0.1 - - [20/Oct/2026:10:00:04 +0200] "-" 400 0 "-" "-"',
  ].join('\r\n');
  const APACHE = [
    '[Mon Oct 20 10:00:00.123456 2026] [php:error] [pid 1234:tid 5678] [client 127.0.0.1:50000] PHP Fatal error:  Uncaught Error in /app/x.php:3',
    '[Mon Oct 20 10:00:01.000000 2026] [mpm_winnt:notice] [pid 1234:tid 1] AH00354: Child: Starting 64 worker threads.',
    '[Mon Oct 20 10:00:02 2026] [warn] old-style line',
  ].join('\n');

  it('parses the nginx error log', () => {
    const entries = parse(NGINX_ERR, 'nginx-error');
    expect(entries.map((e) => e.level)).toEqual(['error', 'warning', 'notice', 'emergency']);
    expect(entries[0]!.message.startsWith('FastCGI sent in stderr')).toBe(true);
    expect(detectLogFormat(NGINX_ERR, { kind: 'nginx', file: 'error.log' })).toBe('nginx-error');
  });

  it('parses access logs into method/status/path/time columns, coloured by status', () => {
    const entries = parse(ACCESS, 'access');
    expect(entries.map((e) => [e.access?.method, e.access?.status, e.level])).toEqual([
      ['GET', 200, 'info'],
      ['POST', 302, 'notice'],
      ['GET', 404, 'warning'],
      ['GET', 500, 'error'],
      ['-', 400, 'warning'],
    ]);
    expect(entries[0]!.access).toMatchObject({ path: '/api/orders?page=2', bytes: 5123, durationMs: 42, referer: 'https://shop.test/' });
    expect(entries[2]!.access?.agent).toBe('Mozilla/5.0 "quoted"');
    expect(entries[0]!.time).toBe(Date.UTC(2026, 9, 20, 8, 0, 0));
    expectOffsetsMatch(ACCESS, 'access');
    expect(detectLogFormat(ACCESS, { kind: 'nginx', file: 'access.log' })).toBe('access');
    expect(detectLogFormat(ACCESS)).toBe('access');
  });

  it('parses the apache error log with its module as channel', () => {
    const entries = parse(APACHE, 'apache-error');
    expect(entries.map((e) => [e.level, e.channel])).toEqual([
      ['error', 'php'],
      ['notice', 'mpm_winnt'],
      ['warning', null],
    ]);
    expect(entries[0]!.time).toBe(new Date(2026, 9, 20, 10, 0, 0, 123).getTime());
    expect(detectLogFormat(APACHE)).toBe('apache-error');
  });
});

describe('databases and redis', () => {
  it('parses MySQL 8 and MariaDB error logs', () => {
    const MYSQL = [
      '2026-10-20T10:00:00.123456Z 0 [System] [MY-010116] [Server] /usr/sbin/mysqld (mysqld 8.4.0) starting as process 1',
      '2026-10-20T10:00:01.000000Z 1 [ERROR] [MY-012574] [InnoDB] Unable to lock ./ibdata1 error: 35',
      '2026-10-20 10:00:02 0 [Note] InnoDB: Starting shutdown...',
      '2026-10-20 10:00:03 0 [Warning] Aborted connection 12 to db: \'shop\' user: \'root\' (Got timeout reading communication packets)',
      '2026-10-20  9:00:04 0 [ERROR] mysqld: Can\'t lock aria control file',
    ].join('\n');
    const entries = parse(MYSQL, 'mysql');
    expect(entries.map((e) => [e.level, e.channel])).toEqual([
      ['info', 'Server'],
      ['error', 'InnoDB'],
      ['notice', 'InnoDB'],
      ['warning', null],
      ['error', 'mysqld'],
    ]);
    expect(entries[2]!.message).toBe('Starting shutdown...');
    expect(entries[0]!.time).toBe(Date.UTC(2026, 9, 20, 10, 0, 0, 123.456));
    expect(entries[4]!.time).toBe(new Date(2026, 9, 20, 9, 0, 4).getTime());
    expect(detectLogFormat(MYSQL, { kind: 'mysql' })).toBe('mysql');
  });

  it('parses Postgres, folding DETAIL/STATEMENT lines into the entry', () => {
    const PG = [
      '2026-10-20 10:00:00.123 UTC [4242] LOG:  database system is ready to accept connections',
      '2026-10-20 10:00:01.456 UTC [4300] postgres@shop ERROR:  relation "orders" does not exist at character 15',
      '2026-10-20 10:00:01.456 UTC [4300] postgres@shop STATEMENT:  select * from orders',
      '2026-10-20 10:00:02.000 +02 [4301] FATAL:  password authentication failed for user "x"',
      '2026-10-20 10:00:02.000 +02 [4301] DETAIL:  Connection matched pg_hba.conf line 1',
    ].join('\n');
    const entries = parse(PG, 'postgres');
    expect(entries.map((e) => [e.level, e.channel, e.lines])).toEqual([
      ['info', null, 1],
      ['error', 'postgres@shop', 2],
      ['critical', null, 2],
    ]);
    expect(entries[0]!.time).toBe(Date.UTC(2026, 9, 20, 10, 0, 0, 123));
    expect(entries[2]!.time).toBe(Date.UTC(2026, 9, 20, 8, 0, 2));
    expect(detectLogFormat(PG)).toBe('postgres');
  });

  it('parses Redis with its role as channel; banner art continues the entry', () => {
    const REDIS = [
      '4242:C 20 Oct 2026 10:00:00.123 # oO0OoO0OoO0Oo Redis is starting oO0OoO0OoO0Oo',
      '4242:M 20 Oct 2026 10:00:00.456 * Server initialized',
      '                _._',
      '           _.-``__ \'\'-._',
      '4242:M 20 Oct 2026 10:00:01.000 . Client closed connection',
      '4242:S 20 Oct 2026 10:00:02.000 - Accepted 127.0.0.1:50000',
    ].join('\n');
    const entries = parse(REDIS, 'redis');
    expect(entries.map((e) => [e.level, e.channel, e.lines])).toEqual([
      ['warning', 'child', 1],
      ['notice', 'master', 3],
      ['debug', 'master', 1],
      ['info', 'replica', 1],
    ]);
    expect(detectLogFormat(REDIS, { kind: 'redis' })).toBe('redis');
  });
});

describe('generic fallback', () => {
  it('keeps raw lines (one per entry) when nothing is recognised', () => {
    const text = 'vite v5.4.0 ready in 300 ms\n\n  ➜  Local: https://shop.test/\nerror: something failed\n';
    expect(detectLogFormat(text)).toBe('generic');
    const entries = parse(text, 'generic');
    expect(entries.map((e) => [e.text, e.level])).toEqual([
      ['vite v5.4.0 ready in 300 ms', 'info'],
      ['  ➜  Local: https://shop.test/', 'none'],
      ['error: something failed', 'error'],
    ]);
    expectOffsetsMatch(text, 'generic');
  });

  it('groups by timestamp when lines carry one', () => {
    const text = '2026-10-20 10:00:00 starting worker\n  continued\n2026-10-20 10:00:01 worker failed\n';
    const entries = parse(text, 'generic');
    expect(entries.map((e) => [e.lines, e.level, e.message])).toEqual([
      [2, 'info', 'starting worker'],
      [1, 'error', 'worker failed'],
    ]);
  });

  // A queue:work log: the time column was empty and the time stayed in the text. Artisan indents each line by two spaces.
  it('reads the time of artisan queue:work lines, which start with a two-space indent', () => {
    const text = [
      '',
      '   INFO  Processing jobs from the [default] queue.',
      '',
      '  2026-10-27 03:40:12 App\\Jobs\\SendInvoice ................................ RUNNING',
      '  2026-10-27 03:40:13 App\\Jobs\\SendInvoice ........................... 812.40ms DONE',
    ].join('\n') + '\n';
    // The worker's log source is kind 'laravel'; artisan's lines are Laravel heads too.
    expect(detectLogFormat(text, { kind: 'laravel', file: 'queue-default.log' })).toBe('laravel');
    for (const format of ['laravel', 'generic'] as const) {
      const jobs = parse(text, format).filter((e) => e.ts !== null);
      expect(jobs.map((e) => [e.ts, e.time, e.message])).toEqual([
        ['2026-10-27 03:40:12', timestampMs('2026-10-27 03:40:12'), 'App\\Jobs\\SendInvoice ................................ RUNNING'],
        ['2026-10-27 03:40:13', timestampMs('2026-10-27 03:40:13'), 'App\\Jobs\\SendInvoice ........................... 812.40ms DONE'],
      ]);
      expectOffsetsMatch(text, format);
    }
  });

  // The same log with one more case: one Monolog line in the worker log (a job
  // logging to stderr) must not make the whole file Laravel, or every job line loses its time and the
  // lines after the Monolog entry are swallowed into it.
  it('keeps artisan worker lines as their own timed entries next to Monolog lines', () => {
    const E = '\u001b';
    const text =
      [
        '',
        `   ${E}[37;44m INFO ${E}[39;49m Processing jobs from the [${E}[1mdefault${E}[22m] queue.  `,
        '',
        `  ${E}[90m2026-10-27 03:49:12${E}[39m App\\Jobs\\SendInvoice ${E}[90m.${E}[39m${E}[90m.${E}[39m ${E}[33;1mRUNNING${E}[39;22m`,
        `  ${E}[90m2026-10-27 03:49:12${E}[39m App\\Jobs\\SendInvoice ${E}[90m.${E}[39m ${E}[90m12.34ms${E}[39m ${E}[32;1mDONE${E}[39;22m`,
        '  2026-10-27 03:49:13 App\\Jobs\\SyncStock .............................. RUNNING',
        '[2026-10-27 03:49:13] local.ERROR: Stock API timed out {"exception":"[object] (RuntimeException(code: 0): Stock API timed out at D:\\\\lara-projects\\\\myshop\\\\core\\\\app\\\\Jobs\\\\SyncStock.php:31)',
        '#0 D:\\lara-projects\\myshop\\core\\vendor\\laravel\\framework\\src\\Illuminate\\Container\\BoundMethod.php(36): App\\Jobs\\SyncStock->handle()',
        '  2026-10-27 03:49:13 App\\Jobs\\SyncStock ......................... 5.10ms FAIL',
        '  2026-10-27 03:50:00 Running [\'artisan\' inspire] ........................ 1s DONE',
      ].join('\r\n') + '\r\n';
    const format = detectLogFormat(text, { kind: 'laravel', file: 'queue-default.log' });
    expect(format).toBe('laravel');
    const entries = parse(text, format).filter((e) => e.headed);
    expect(entries.map((e) => [e.ts, e.time !== null, e.level, e.lines, e.message.split(' .')[0]])).toEqual([
      ['2026-10-27 03:49:12', true, 'info', 1, 'App\\Jobs\\SendInvoice'],
      ['2026-10-27 03:49:12', true, 'info', 1, 'App\\Jobs\\SendInvoice'],
      ['2026-10-27 03:49:13', true, 'info', 1, 'App\\Jobs\\SyncStock'],
      ['2026-10-27 03:49:13', true, 'error', 2, 'Stock API timed out'],
      ['2026-10-27 03:49:13', true, 'error', 1, 'App\\Jobs\\SyncStock'],
      ['2026-10-27 03:50:00', true, 'info', 1, "Running ['artisan' inspire]"],
    ]);
    // The stored text is ANSI-free, so check that each byte span holds its own stamp.
    const buf = Buffer.from(text, 'utf8');
    for (const e of entries) expect(buf.subarray(e.offset, e.offset + e.length).toString('utf8')).toContain(e.ts!);
    const done = entries[1]!;
    expect(entryDetails(done, format).message).toBe('App\\Jobs\\SendInvoice . 12.34ms DONE');
  });

  it('reads the queue:work lines of Laravel 5.4-8 and --json', () => {
    const text =
      [
        '[2020-10-27 03:49:12][7f3a] Processing: App\\Jobs\\SendInvoice',
        '[2020-10-27 03:49:13][7f3a] Processed:  App\\Jobs\\SendInvoice',
        '[2020-10-27 03:49:14][7f3b] Failed:     App\\Jobs\\SyncStock',
        '[2017-05-01 10:00:00] Processing: App\\Jobs\\Old',
        '[2020-10-27T03:50:00+00:00] Running scheduled command: \'/usr/bin/php\' \'artisan\' inspire > \'/dev/null\' 2>&1',
        '{"level":"warning","id":"9","connection":"database","queue":"default","job":"App\\\\Jobs\\\\SyncStock","status":"failed","timestamp":"2026-10-27T03:49:12.000000+02:00"}',
      ].join('\n') + '\n';
    for (const format of ['laravel', 'generic'] as const) {
      const entries = parse(text, format);
      expect(entries.map((e) => [e.ts, e.time !== null, e.level, e.channel, e.message])).toEqual([
        ['2020-10-27 03:49:12', true, 'info', '7f3a', 'Processing: App\\Jobs\\SendInvoice'],
        ['2020-10-27 03:49:13', true, 'info', '7f3a', 'Processed: App\\Jobs\\SendInvoice'],
        ['2020-10-27 03:49:14', true, 'error', '7f3b', 'Failed: App\\Jobs\\SyncStock'],
        ['2017-05-01 10:00:00', true, 'info', null, 'Processing: App\\Jobs\\Old'],
        ['2020-10-27T03:50:00+00:00', true, 'info', null, "Running scheduled command: '/usr/bin/php' 'artisan' inspire > '/dev/null' 2>&1"],
        ['2026-10-27T03:49:12.000000+02:00', true, 'warning', 'default', 'App\\Jobs\\SyncStock failed'],
      ]);
    }
    expect(parse(text, 'laravel')[5]!.time).toBe(Date.UTC(2026, 9, 27, 1, 49, 12));
  });
});

describe('helpers', () => {
  it('counts levels', () => {
    const c = countLevels(parse(LARAVEL, 'laravel'));
    expect(c).toMatchObject({ error: 2, info: 1, warning: 1, debug: 1, critical: 1, emergency: 0 });
  });

  it('measures UTF-8 bytes like Buffer.byteLength', () => {
    for (const s of ['abc', 'Zïad', 'مرحبا', '😀 ok', 'a\u{10FFFF}b']) expect(utf8Length(s)).toBe(Buffer.byteLength(s));
  });

  it('parses stack frames', () => {
    expect(parseFrame('#4 /app/vendor/x/y.php(10): Foo->bar()')).toMatchObject({ vendor: true, line: 10, call: 'Foo->bar()' });
    expect(parseFrame('#5 C:\\sites\\shop\\app\\X.php(3): X->y()')).toMatchObject({ vendor: false, file: 'C:\\sites\\shop\\app\\X.php' });
    expect(parseFrame('not a frame')).toBeNull();
  });

  it('encodes and decodes deep links', () => {
    const link = { source: 'laravel:shop:latest:laravel', offset: 123456 };
    expect(decodeLogLink(encodeLogLink(link))).toEqual(link);
    expect(decodeLogLink(logLinkRoute(link))).toEqual(link);
    expect(decodeLogLink(`#${logLinkRoute(link)}`)).toEqual(link);
    expect(decodeLogLink('envkit://logs?source=a%20b&at=0')).toEqual({ source: 'a b', offset: 0 });
    expect(decodeLogLink('envkit://logs?source=x&at=-1')).toBeNull();
    expect(decodeLogLink('envkit://logs?at=5')).toBeNull();
    expect(decodeLogLink('hello')).toBeNull();
  });
});

// Lines Caddy 2.11 wrote (shortened); the Rust core's log_parse.rs reads the same.
describe('Caddy JSON log', () => {
  const text = String.raw`{"level":"info","ts":1798232641.9986835,"msg":"using config from file","file":"Caddyfile"}
{"level":"warn","ts":1798232641.9997504,"logger":"admin","msg":"admin endpoint disabled"}
{"level":"error","ts":1798232644.8016903,"logger":"http.log.error.log0","msg":"dial tcp 127.0.0.1:18479: connectex: refused","request":{"remote_ip":"127.0.0.1","proto":"HTTP/1.1","method":"GET","host":"shop.test","uri":"/cart?x=1","headers":{"Accept":["*/*"]}},"duration":0.0032031,"status":502,"err_id":"z9hdv3d15"}
{"level":"info","ts":1798232644.8540618,"logger":"http.log.access","msg":"handled request","request":{"method":"GET","host":"ok.test","uri":"/"},"duration":0.0270847,"size":3,"status":200}
{"level":"error","ts":1798232645,"logger":"tls","msg":"job failed","error":"no such host"}
Error: adapting config using caddyfile: Caddyfile:14: unrecognized directive: reverse_prxy
`;

  it('is recognised for caddy.log, frankenphp.log and a site access log', () => {
    for (const [kind, file] of [['caddy', 'caddy.log'], ['frankenphp', 'frankenphp.log'], ['site', 'access.log']]) {
      expect(detectLogFormat(text, { kind, file })).toBe('caddy');
    }
    expect(detectLogFormat('{"a":1}\n2026-10-14 18:20:01 INFO started\n')).toBe('generic');
  });

  it('reads time, level, logger and message, and a request line as a request', () => {
    expect(parse(text, 'caddy').map((e) => [e.time, e.level, e.channel, e.message])).toEqual([
      [1798232641999, 'info', null, 'using config from file'],
      [1798232642000, 'warning', 'admin', 'admin endpoint disabled'],
      [1798232644802, 'error', 'http.log.error.log0', 'GET shop.test/cart?x=1 502: dial tcp 127.0.0.1:18479: connectex: refused'],
      [1798232644854, 'info', 'http.log.access', 'GET ok.test/ 200'],
      [1798232645000, 'error', 'tls', 'job failed: no such host'],
      [null, 'error', null, 'Error: adapting config using caddyfile: Caddyfile:14: unrecognized directive: reverse_prxy'],
    ]);
    expectOffsetsMatch(text, 'caddy');
  });

  it('keeps every other field for the opened entry', () => {
    const [first, , failed, , , plain] = parse(text, 'caddy');
    expect(entryDetails(first!, 'caddy')).toMatchObject({ message: 'using config from file', context: { file: 'Caddyfile' } });
    const d = entryDetails(failed!, 'caddy');
    expect(d.message).toBe(failed!.message);
    expect(d.context).toMatchObject({ status: 502, duration: 0.0032031, err_id: 'z9hdv3d15', request: { remote_ip: '127.0.0.1', headers: { Accept: ['*/*'] } } });
    expect(entryDetails(plain!, 'caddy')).toMatchObject({ message: plain!.text, context: null });
    // A message too long for the list is whole here.
    const long = parse(JSON.stringify({ level: 'error', ts: 1, msg: 'x'.repeat(900) }), 'caddy')[0]!;
    expect(long.message.length).toBeLessThan(600);
    expect(entryDetails(long, 'caddy').message).toBe('x'.repeat(900));
  });
});

describe('ANSI console logs (Caddy / tracing)', () => {
  // The "←" in a report is the font drawing ESC. U+2190 is a real character.
  const caddy = '\x1b[34mINFO\x1b[0m tls finished cleaning storage units';
  const meili =
    '\x1b[2m2026-10-21T13:15:25.884297Z\x1b[0m \x1b[32m INFO\x1b[0m \x1b[2mactix_server::server\x1b[0m\x1b[2m:\x1b[0m starting service';

  it('strips CSI colour and reads a Caddy console level as the first token', () => {
    const entries = parse(`${caddy}\n`, 'generic');
    expect(entries).toHaveLength(1);
    expect(entries[0]).toMatchObject({
      level: 'info',
      ts: null,
      time: null,
      channel: null,
      message: 'tls finished cleaning storage units',
      text: 'INFO tls finished cleaning storage units',
      lines: 1,
    });
    expect(entries[0]!.text).not.toContain('\x1b');
  });

  it('strips tracing colour and reads the ISO time, level and target', () => {
    const entries = parse(`${meili}\n`, 'generic');
    expect(stripAnsi(meili)).toBe('2026-10-21T13:15:25.884297Z  INFO actix_server::server: starting service');
    expect(entries[0]).toMatchObject({
      level: 'info',
      ts: '2026-10-21T13:15:25.884297Z',
      channel: 'actix_server::server',
      message: 'starting service',
      lines: 1,
    });
    expect(entries[0]!.time).toBe(timestampMs('2026-10-21T13:15:25.884297Z'));
    expect(entries[0]!.text).not.toContain('\x1b');
  });

  it('keeps file byte offsets on the raw bytes, including the escapes', () => {
    const text = `${caddy}\n${meili}\n`;
    const entries = parse(text, 'generic');
    const buf = Buffer.from(text, 'utf8');
    expect(entries[0]!.offset).toBe(0);
    expect(entries[0]!.length).toBe(Buffer.byteLength(`${caddy}\n`));
    expect(buf.subarray(0, entries[0]!.length).toString('utf8')).toBe(`${caddy}\n`);
    expect(entries[1]!.offset).toBe(Buffer.byteLength(`${caddy}\n`));
    expect(buf.subarray(entries[1]!.offset, entries[1]!.offset + entries[1]!.length).toString('utf8')).toBe(`${meili}\n`);
  });

  it('maps WARN, ERROR and DEBUG tokens and does not let a later word override the token', () => {
    const text = ['WARN tls disk filling', 'ERROR http server down', 'DEBUG http skipped', 'INFO request failed'].join('\n');
    expect(parse(text, 'generic').map((e) => [e.level, e.message])).toEqual([
      ['warning', 'tls disk filling'],
      ['error', 'http server down'],
      ['debug', 'http skipped'],
      ['info', 'request failed'],
    ]);
  });

  it('does not group the next plain line under a console level line', () => {
    const entries = parse(`${caddy}\nnot a level line\n`, 'generic');
    expect(entries.map((e) => e.lines)).toEqual([1, 1]);
    expect(entries[1]!.text).toBe('not a level line');
  });

  it('still parses a timestamp that already prefixes the level', () => {
    const line = '2026/10/21 13:15:25.884\t\x1b[34mINFO\x1b[0m\ttls\tfinished cleaning storage units';
    const e = parse(`${line}\n`, 'generic')[0]!;
    expect(e.ts).toBe('2026/10/21 13:15:25.884');
    expect(e.time).toBe(timestampMs('2026/10/21 13:15:25.884'));
    expect(e.level).toBe('info');
    expect(e.message).toBe('tls\tfinished cleaning storage units');
  });

  it('leaves a literal leftwards arrow in the text', () => {
    const line = '←[34mINFO←[0m not an escape';
    const e = parse(`${line}\n`, 'generic')[0]!;
    expect(e.text).toBe(line);
    expect(e.text).toContain('←[34m');
  });

  it('strips colour inside a format it already knew', () => {
    const line = '[2026-10-20 10:00:00] local.INFO: hello \x1b[31mred\x1b[0m';
    const e = parse(`${line}\n`, 'laravel')[0]!;
    expect(e.level).toBe('info');
    expect(e.message).toBe('hello red');
    expect(e.text).toBe('[2026-10-20 10:00:00] local.INFO: hello red');
    expect(e.length).toBe(Buffer.byteLength(`${line}\n`));
  });
});

describe('laravel list message', () => {
  it('drops the Monolog context and extra from the list message only', () => {
    const entries = parse(LARAVEL, 'laravel');
    expect(entries[0]!.message).toBe('User logged in');
    expect(entries[1]!.message).toBe("SQLSTATE[42S02]: Base table or view not found: 1146 Table 'shop.orders' doesn't exist");
    expect(entries[3]!.message).toBe('query');
    expect(entries[0]!.text).toContain('{"id":5');
  });
});
