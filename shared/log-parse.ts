/**
 * Structured log entries (Logs viewer v2). Turns the text of a log file into
 * ENTRIES — a head line plus the lines that belong to it (a stack trace, a
 * Postgres DETAIL, a PHP "Stack trace") — each with a level, a timestamp, a
 * channel and its byte offset in the file, so the viewer can filter by level,
 * expand one entry and link to it.
 *
 * Shared by the engine (which parses the window it reads, see
 * `LogService.readEntries`) and the renderer (which parses what a live follow
 * appends with the same rules). Pure and allocation-light on purpose: a 100k
 * entry file parses in well under a second (see the perf test).
 *
 * Only the head line is parsed eagerly. The expensive parts — the JSON context
 * and the stack frames of one entry — come from {@link entryDetails}, called
 * when the user expands it.
 */
import { LOG_TIMESTAMP_RE, MAX_ENTRY_LINES, timestampMs } from './log-entry';

/**
 * CSI (`ESC [ … final`), OSC (`ESC ] … BEL` or `ESC \`), and the remaining
 * single-character Fe escapes. The `←` people see in front of `[34m` is the
 * font's glyph for ESC (`\u001b`), not U+2190 — that arrow is real text
 * (the UI uses it), so it is left alone. A broken OSC stops at the line end.
 */
const ANSI_RE =
  /\u001b\][^\u0007\u001b\r\n]*(?:\u0007|\u001b\\)?|\u001b\[[0-?]*[ -/]*[@-~]|\u001b[@-Z\\-_]/g;

/** Drop ANSI/VT escapes. No-op (same string) when the line has none. */
export function stripAnsi(text: string): string {
  return text.includes('\u001b') ? text.replace(ANSI_RE, '') : text;
}

export type LogFormat =
  | 'laravel'
  | 'php'
  | 'nginx-error'
  | 'apache-error'
  | 'access'
  | 'mysql'
  | 'postgres'
  | 'redis'
  | 'caddy'
  | 'generic';

/** Monolog / RFC 5424 levels, most severe first. `none` = the line says nothing. */
export const LOG_LEVELS = ['emergency', 'alert', 'critical', 'error', 'warning', 'notice', 'info', 'debug', 'none'] as const;
export type EntryLevel = (typeof LOG_LEVELS)[number];

/** Levels that count as "something went wrong" (tints, the error count). */
export const ERROR_LEVELS: ReadonlySet<EntryLevel> = new Set(['emergency', 'alert', 'critical', 'error']);

export interface AccessFields {
  ip: string;
  method: string;
  path: string;
  protocol: string | null;
  status: number;
  bytes: number | null;
  referer: string | null;
  agent: string | null;
  /** Request time in milliseconds when the format logs it (nginx `$request_time`). */
  durationMs: number | null;
}

export interface ParsedEntry {
  /** Byte offset of the entry's first line in the file. */
  offset: number;
  /** Bytes the entry spans in the file, its line endings included. */
  length: number;
  level: EntryLevel;
  /** The timestamp as written, or null. */
  ts: string | null;
  /** Epoch ms of `ts`, or null when it has none or it doesn't parse. */
  time: number | null;
  /** Laravel `local.ERROR` → `local`, MySQL `[InnoDB]`, Redis role, Apache module… */
  channel: string | null;
  /** First line of the message, without timestamp/level (capped). */
  message: string;
  /** The whole entry as written (CR stripped, lines joined with \n). */
  text: string;
  /** Lines in the entry. */
  lines: number;
  /** Starts with a recognised head line (false: lines before the first head). */
  headed: boolean;
  access?: AccessFields;
}

/** Longest `message` kept on an entry (the full text is in `text`). */
export const MAX_MESSAGE_CHARS = 500;

// ---------------------------------------------------------------- levels

const LEVEL_WORDS: Record<string, EntryLevel> = {
  emergency: 'emergency',
  emerg: 'emergency',
  panic: 'emergency',
  alert: 'alert',
  critical: 'critical',
  crit: 'critical',
  fatal: 'critical',
  'fatal error': 'critical',
  'parse error': 'critical',
  'catchable fatal error': 'error',
  'recoverable fatal error': 'error',
  error: 'error',
  err: 'error',
  warning: 'warning',
  warn: 'warning',
  notice: 'notice',
  note: 'notice',
  deprecated: 'notice',
  'strict standards': 'notice',
  info: 'info',
  information: 'info',
  log: 'info',
  system: 'info',
  verbose: 'info',
  debug: 'debug',
  trace: 'debug',
};

/** A level word as written in a log (`ERROR`, `warn`, `Note`, `DEBUG2`) → its level. */
export function levelFromWord(word: string | undefined | null): EntryLevel {
  if (!word) return 'none';
  const w = word.trim().toLowerCase();
  if (/^debug\d$/.test(w)) return 'debug';
  return LEVEL_WORDS[w] ?? 'none';
}

const ERROR_RE =
  /\b(?:fatal|emerg(?:ency)?|alert|crit(?:ical)?|error|err|panic|exception|failed|failure|denied|refused)\b|\[(?:error|crit|alert|emerg)\]|\bE\d{4}\b|PHP (?:Fatal|Parse) error/i;
const WARN_RE = /\b(?:warn(?:ing)?|deprecated)\b|\[warn\]/i;
const DEBUG_RE = /\b(?:debug|trace|verbose)\b/i;
const INFO_RE = /\b(?:info|log|note|notice|starting|started|ready|listening)\b/i;

/** Heuristic severity of a free-form line (the generic format, and the line view's tint). */
export function guessLineLevel(line: string): 'error' | 'warn' | 'info' | 'debug' | null {
  if (!line.trim()) return null;
  if (ERROR_RE.test(line)) return 'error';
  if (WARN_RE.test(line)) return 'warn';
  if (DEBUG_RE.test(line)) return 'debug';
  if (INFO_RE.test(line)) return 'info';
  return null;
}

function guessLevel(line: string): EntryLevel {
  const g = guessLineLevel(line);
  return g === 'warn' ? 'warning' : g ?? 'none';
}

/**
 * Caddy's console encoder and tracing (Meilisearch): a level word as its own
 * first token. `INFO tls finished …` keeps the rest as the message. tracing's
 * `INFO actix_server::server: starting` puts the target in the channel.
 * A level glued to punctuation (`error: boom`) is not this shape.
 */
const LEVEL_TOKEN_RE = /^(INFO|WARN|WARNING|ERROR|DEBUG|TRACE)(?=[ \t])[ \t]+([\s\S]*)$/i;
const TRACING_TARGET_RE = /^((?:[^\s:]|::)+):\s+([\s\S]*)$/;

function levelPrefix(text: string): { level: EntryLevel; channel: string | null; message: string } | null {
  const m = LEVEL_TOKEN_RE.exec(text.trimStart());
  if (!m) return null;
  const level = levelFromWord(m[1]);
  if (level === 'none') return null;
  const body = m[2] ?? '';
  const traced = TRACING_TARGET_RE.exec(body);
  if (traced) return { level, channel: traced[1]!, message: traced[2]! };
  return { level, channel: null, message: body };
}

/**
 * A generic line's timestamp (when it has one) plus a leading level token.
 * Null when the line is neither — the caller then guesses. The level token
 * wins over the guess, so `INFO … failed` stays info.
 */
function genericBody(line: string): { ts: string | null; time: number | null; level: EntryLevel; channel: string | null; message: string } | null {
  const m = LOG_TIMESTAMP_RE.exec(line);
  const rest = m ? line.slice(m[0].length).replace(/^[\s:\]-]+/, '') : line;
  const leveled = levelPrefix(m ? rest : line);
  if (!m && !leveled) return null;
  return {
    ts: m ? m[1]!.replace(/^\[|\]$/g, '') : null,
    time: m ? timestampMs(m[1]!) : null,
    level: leveled?.level ?? guessLevel(line),
    channel: leveled?.channel ?? null,
    message: leveled ? leveled.message : rest,
  };
}

// ---------------------------------------------------------------- head lines

interface Head {
  ts: string | null;
  time: number | null;
  level: EntryLevel;
  channel: string | null;
  message: string;
  access?: AccessFields;
}

const LARAVEL_RE = /^\[(\d{4}-\d{2}-\d{2}[ T]\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:?\d{2})?)\] ([\w-]+)\.([A-Za-z]+): ?(.*)$/;
const PHP_RE =
  /^(\[\d{2}-[A-Za-z]{3}-\d{4} \d{2}:\d{2}:\d{2}(?: [A-Za-z/_+-]+)?\]) (?:(PHP) )?(?:(Fatal error|Parse error|Catchable fatal error|Recoverable fatal error|Warning|Notice|Deprecated|Strict Standards|Stack trace|NOTICE|WARNING|ERROR|ALERT|DEBUG)(?::|\b))?\s*(.*)$/;
const NGINX_ERROR_RE = /^(\d{4}\/\d{2}\/\d{2} \d{2}:\d{2}:\d{2}) \[(\w+)\] (\d+)#\d+: (?:\*\d+ )?(.*)$/;
const APACHE_ERROR_RE =
  /^\[((?:[A-Z][a-z]{2} ){2}\d{2} \d{2}:\d{2}:\d{2}(?:\.\d+)? \d{4})\] \[(?:([\w-]+):)?(\w+)\](?: \[pid \d+(?::tid \d+)?\])?(?: \[client [^\]]+\])? ?(.*)$/;
const ACCESS_RE =
  /^(\S+) \S+ \S+ \[(\d{2}\/[A-Za-z]{3}\/\d{4}:\d{2}:\d{2}:\d{2} [+-]\d{4})\] "([A-Z]+|-) ?([^" ]*)(?: (HTTP\/[\d.]+))?" (\d{3}) (\d+|-)(?: "((?:[^"\\]|\\.)*)" "((?:[^"\\]|\\.)*)")?(?: (\d+(?:\.\d+)?))?/;
const MYSQL_RE =
  /^(\d{4}-\d{2}-\d{2}[T ]\s?\d{1,2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})?|\d{6} {1,2}\d{1,2}:\d{2}:\d{2}) +(?:(\d+) )?\[(\w+)\](?: \[(MY-\d+)\])?(?: \[(\w+)\])? ?(.*)$/;
const POSTGRES_RE =
  /^(\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}(?:\.\d+)? ?(?:[A-Z]{2,5}|[+-]\d{2}(?::?\d{2})?)?) \[(\d+)\] (?:(\S+?)@(\S+) )?(DEBUG\d|INFO|NOTICE|WARNING|ERROR|LOG|FATAL|PANIC|DETAIL|HINT|STATEMENT|CONTEXT|QUERY|LOCATION):\s+(.*)$/;
const REDIS_RE = /^(\d+):([XCSM]) (\d{2} [A-Za-z]{3} \d{4} \d{2}:\d{2}:\d{2}(?:\.\d+)?) ([.\-*#]) (.*)$/;

/**
 * Artisan's own console lines (`queue:work`, `queue:listen`, `schedule:work`).
 * Laravel 9+: `  2026-10-27 03:49:12 App\Jobs\Foo ...... 12.34ms DONE` (two-space
 * indent, a status word last). Laravel 5.4-8: `[2020-10-27 03:49:12][42] Processing: App\Jobs\Foo`
 * (the job id from 5.5) and `[2020-10-27T03:49:00+00:00] Running scheduled command: …`.
 * `queue:work --json` (Laravel 13): one JSON object per line with `timestamp`, `job`, `status`.
 */
const ARTISAN_TASK_RE = /^[ \t]{1,4}(\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2})[ \t]+(\S.*?[ \t](RUNNING|DONE|FAIL))[ \t]*$/;
const ARTISAN_OLD_RE =
  /^\[(\d{4}-\d{2}-\d{2}[ T]\d{2}:\d{2}:\d{2}(?:Z|[+-]\d{2}:?\d{2})?)\](?:\[([^\]]*)\])? ?(Processing|Processed|Failed|Running scheduled command):[ \t]*(.*)$/;

/**
 * An artisan worker line as an entry head. Lives with the Laravel format too:
 * a worker log that also holds one Monolog line (a job logging to stderr)
 * detects as Laravel, and its job lines must keep their own time.
 */
function artisanHead(line: string): Head | null {
  let m = ARTISAN_TASK_RE.exec(line);
  if (m) {
    return { ts: m[1]!, time: timestampMs(m[1]!), level: m[3] === 'FAIL' ? 'error' : 'info', channel: null, message: m[2]! };
  }
  if (line.startsWith('{"') && line.includes('"timestamp":"')) return artisanJsonHead(line);
  m = ARTISAN_OLD_RE.exec(line);
  if (m) {
    return {
      ts: m[1]!,
      time: timestampMs(m[1]!),
      level: m[3] === 'Failed' ? 'error' : 'info',
      channel: m[2] || null,
      message: `${m[3]}: ${m[4]!.trim()}`,
    };
  }
  return null;
}

function artisanJsonHead(line: string): Head | null {
  let o: Record<string, unknown>;
  try {
    o = JSON.parse(line) as Record<string, unknown>;
  } catch {
    return null;
  }
  if (!o || typeof o.timestamp !== 'string' || typeof o.job !== 'string') return null;
  const time = timestampMs(o.timestamp);
  if (time === null) return null;
  const status = typeof o.status === 'string' ? o.status : '';
  const level = levelFromWord(typeof o.level === 'string' ? o.level : null);
  return {
    ts: o.timestamp,
    time,
    level: level === 'none' ? 'info' : level,
    channel: typeof o.queue === 'string' ? o.queue : null,
    message: [o.job, status, typeof o.message === 'string' ? o.message : ''].filter(Boolean).join(' '),
  };
}

/** A line of Caddy's JSON log (also FrankenPHP's and a site's access log under them): `{"level":"info","ts":1766650000.12,"logger":"tls","msg":"…",…}`. */
function caddyObject(line: string): Record<string, unknown> | null {
  if (!line.startsWith('{"') || !line.includes('"ts":')) return null;
  try {
    const o = JSON.parse(line) as Record<string, unknown>;
    return typeof o.level === 'string' && (typeof o.ts === 'number' || typeof o.ts === 'string') ? o : null;
  } catch {
    return null;
  }
}

/**
 * A Caddy line as an entry head. A request line reads `GET shop.test/cart 502: dial tcp …`; the
 * fields the message leaves out are the entry's details ({@link entryDetails}).
 */
function caddyHead(line: string): Head | null {
  const o = caddyObject(line);
  if (!o) return null;
  const text = (v: unknown) => (typeof v === 'string' ? v : '');
  const time = typeof o.ts === 'number' ? Math.round(o.ts * 1000) : timestampMs(text(o.ts));
  let message = text(o.msg);
  const r = o.request as Record<string, unknown> | null | undefined;
  if (r && typeof r === 'object' && text(r.uri)) {
    const status = typeof o.status === 'number' ? String(o.status) : '';
    const request = [text(r.method), text(r.host) + text(r.uri), status].filter(Boolean).join(' ');
    message = message && message !== 'handled request' ? `${request}: ${message}` : request;
  }
  // An error's reason is a field of its own (`"msg":"…","error":"…"`).
  if (text(o.error)) message = message ? `${message}: ${text(o.error)}` : text(o.error);
  return { ts: String(o.ts), time, level: levelFromWord(text(o.level)), channel: text(o.logger) || null, message };
}

const PG_CONTINUATION = new Set(['DETAIL', 'HINT', 'STATEMENT', 'CONTEXT', 'QUERY', 'LOCATION']);
const REDIS_LEVEL: Record<string, EntryLevel> = { '.': 'debug', '-': 'info', '*': 'notice', '#': 'warning' };
const REDIS_ROLE: Record<string, string> = { M: 'master', S: 'replica', C: 'child', X: 'sentinel' };
const MONTHS: Record<string, number> = { jan: 0, feb: 1, mar: 2, apr: 3, may: 4, jun: 5, jul: 6, aug: 7, sep: 8, oct: 9, nov: 10, dec: 11 };

function cap(s: string): string {
  return s.length > MAX_MESSAGE_CHARS ? `${s.slice(0, MAX_MESSAGE_CHARS)}…` : s;
}

/** `20/Oct/2026:10:00:00 +0200` → epoch ms. */
function accessTimeMs(ts: string): number | null {
  const m = /^(\d{2})\/([A-Za-z]{3})\/(\d{4}):(\d{2}):(\d{2}):(\d{2}) ([+-])(\d{2})(\d{2})$/.exec(ts);
  if (!m) return null;
  const mo = MONTHS[m[2]!.toLowerCase()];
  if (mo === undefined) return null;
  const off = (m[7] === '-' ? -1 : 1) * (Number(m[8]) * 60 + Number(m[9]));
  return Date.UTC(Number(m[3]), mo, Number(m[1]), Number(m[4]), Number(m[5]), Number(m[6])) - off * 60_000;
}

/** Apache `Mon Oct 20 10:00:00.123456 2026` (local time) → epoch ms. */
function apacheTimeMs(ts: string): number | null {
  const m = /^[A-Za-z]{3} ([A-Za-z]{3}) (\d{2}) (\d{2}):(\d{2}):(\d{2})(?:\.(\d+))? (\d{4})$/.exec(ts);
  if (!m) return null;
  const mo = MONTHS[m[1]!.toLowerCase()];
  if (mo === undefined) return null;
  const ms = m[6] ? Number(`0.${m[6]}`) * 1000 : 0;
  return new Date(Number(m[7]), mo, Number(m[2]), Number(m[3]), Number(m[4]), Number(m[5]), ms).getTime();
}

/** MySQL 5.x `201020 10:00:00` → epoch ms; everything else goes through the shared parser. */
function mysqlTimeMs(ts: string): number | null {
  const m = /^(\d{2})(\d{2})(\d{2}) {1,2}(\d{1,2}):(\d{2}):(\d{2})$/.exec(ts);
  if (m) return new Date(2000 + Number(m[1]), Number(m[2]) - 1, Number(m[3]), Number(m[4]), Number(m[5]), Number(m[6])).getTime();
  return timestampMs(ts.replace(/ {2}(\d):/, ' 0$1:').replace(/ (\d):/, ' 0$1:'));
}

function accessLevel(status: number): EntryLevel {
  if (status >= 500) return 'error';
  if (status >= 400) return 'warning';
  if (status >= 300) return 'notice';
  return 'info';
}

function unescapeQuoted(s: string | undefined): string | null {
  if (s === undefined || s === '-' || s === '') return null;
  return s.replace(/\\(.)/g, '$1');
}

/**
 * The head of an entry in `format`, or null when the line continues the entry
 * above (a stack frame, a Postgres DETAIL, a PHP "Stack trace" line).
 */
export function parseHead(format: LogFormat, line: string): Head | null {
  switch (format) {
    case 'laravel': {
      const m = LARAVEL_RE.exec(line);
      if (!m) {
        const a = artisanHead(line);
        return a && { ...a, message: cap(a.message) };
      }
      return { ts: m[1]!, time: timestampMs(m[1]!), level: levelFromWord(m[3]), channel: m[2]!, message: cap(monologListMessage(m[4]!)) };
    }
    case 'php': {
      const m = PHP_RE.exec(line);
      if (!m) return null;
      const word = m[3];
      // "PHP Stack trace:" and "PHP   1. {main}() …" lines carry their own
      // timestamp but belong to the error above them.
      if (word === 'Stack trace' || (m[2] && !word && /^\d+\.\s/.test(m[4]!))) return null;
      const ts = m[1]!.slice(1, -1);
      return { ts, time: timestampMs(m[1]!), level: word ? levelFromWord(word) : guessLevel(m[4]!), channel: null, message: cap(m[4]!) };
    }
    case 'nginx-error': {
      const m = NGINX_ERROR_RE.exec(line);
      if (!m) return null;
      return { ts: m[1]!, time: timestampMs(m[1]!), level: levelFromWord(m[2]), channel: null, message: cap(m[4]!) };
    }
    case 'apache-error': {
      const m = APACHE_ERROR_RE.exec(line);
      if (!m) return null;
      return { ts: m[1]!, time: apacheTimeMs(m[1]!), level: levelFromWord(m[3]), channel: m[2] ?? null, message: cap(m[4]!) };
    }
    case 'access': {
      const m = ACCESS_RE.exec(line);
      if (!m) return null;
      const status = Number(m[6]);
      const access: AccessFields = {
        ip: m[1]!,
        method: m[3]!,
        path: m[4]!,
        protocol: m[5] ?? null,
        status,
        bytes: m[7] === '-' ? null : Number(m[7]),
        referer: unescapeQuoted(m[8]),
        agent: unescapeQuoted(m[9]),
        durationMs: m[10] !== undefined ? Math.round(Number(m[10]) * 1000 * 10) / 10 : null,
      };
      return { ts: m[2]!, time: accessTimeMs(m[2]!), level: accessLevel(status), channel: null, message: cap(`${m[3]} ${m[4]}`), access };
    }
    case 'mysql': {
      const m = MYSQL_RE.exec(line);
      if (!m) return null;
      let message = m[6]!;
      let channel = m[5] ?? null;
      // MariaDB: "InnoDB: Starting shutdown" — the subsystem leads the message.
      if (!channel) {
        const sub = /^([A-Za-z][\w-]{1,24}): /.exec(message);
        if (sub) {
          channel = sub[1]!;
          message = message.slice(sub[0].length);
        }
      }
      return { ts: m[1]!, time: mysqlTimeMs(m[1]!), level: levelFromWord(m[3]), channel, message: cap(message) };
    }
    case 'postgres': {
      const m = POSTGRES_RE.exec(line);
      if (!m || PG_CONTINUATION.has(m[5]!)) return null;
      return {
        ts: m[1]!,
        time: timestampMs(m[1]!.replace(/ ([+-]\d{2})$/, ' $1:00').replace(/ ([+-]\d{2}:\d{2})$/, '$1')),
        level: levelFromWord(m[5]),
        channel: m[4] ? `${m[3]}@${m[4]}` : null,
        message: cap(m[6]!),
      };
    }
    case 'redis': {
      const m = REDIS_RE.exec(line);
      if (!m) return null;
      return {
        ts: m[3]!,
        time: timestampMs(`1:M ${m[3]}`) ?? redisTime(m[3]!),
        level: REDIS_LEVEL[m[4]!] ?? 'none',
        channel: REDIS_ROLE[m[2]!] ?? null,
        message: cap(m[5]!),
      };
    }
    case 'caddy': {
      const c = caddyHead(line);
      return c ? { ...c, message: cap(c.message) } : parseHead('generic', line);
    }
    case 'generic': {
      // A timestamped line is a head (the next untimed line may continue it).
      // A bare `INFO …` console line is not: returning null here lets flush
      // read its level without swallowing the following line.
      const a = artisanHead(line);
      if (a) return { ...a, message: cap(a.message) };
      const g = genericBody(line);
      if (!g?.ts) return null;
      return { ts: g.ts, time: g.time, level: g.level, channel: g.channel, message: cap(g.message) };
    }
  }
}

function redisTime(ts: string): number | null {
  const m = /^(\d{2}) ([A-Za-z]{3}) (\d{4}) (\d{2}):(\d{2}):(\d{2})(?:\.(\d+))?$/.exec(ts);
  if (!m) return null;
  const mo = MONTHS[m[2]!.toLowerCase()];
  if (mo === undefined) return null;
  return new Date(Number(m[3]), mo, Number(m[1]), Number(m[4]), Number(m[5]), Number(m[6]), m[7] ? Number(`0.${m[7]}`) * 1000 : 0).getTime();
}

/**
 * A Monolog head line's message without its `{context} [extra]`, for the list
 * (the expanded entry parses them properly). Cheap: JSON is only parsed when
 * the line ends with one.
 */
function monologListMessage(body: string): string {
  let m = body;
  for (let k = 0; k < 2; k++) {
    const t = m.replace(/ (?:\[\]|\{\})\s*$/, '');
    if (t === m) break;
    m = t;
  }
  const last = m[m.length - 1];
  if (last === '}' || last === ']') {
    const split = splitMonolog(m);
    if (split.found) return split.message;
  }
  // The context of a multi-line entry (an exception) opens here and closes lines later.
  const open = m.indexOf(' {"');
  return open > 0 ? m.slice(0, open) : m;
}

/** Formats where lines without a head of their own continue the entry above. */
const GROUPS: Record<LogFormat, boolean> = {
  laravel: true,
  php: true,
  'nginx-error': true,
  'apache-error': true,
  access: false,
  mysql: true,
  postgres: true,
  redis: true,
  // Caddy writes one line per entry; a plain line between them (why it didn't start) stands alone.
  caddy: false,
  generic: true,
};

// ---------------------------------------------------------------- detection

const DETECT_ORDER: LogFormat[] = ['laravel', 'access', 'nginx-error', 'apache-error', 'php', 'mysql', 'postgres', 'redis', 'caddy'];

/**
 * Which format a log is written in. Scores each parser on the first non-empty
 * lines of `sample`; the hint (source kind, file name) only breaks ties, so a
 * custom file or a renamed log still gets the right parser. Falls back to
 * `generic` (timestamp-grouped raw lines).
 */
export function detectLogFormat(sample: string, hint: { kind?: string; file?: string } = {}): LogFormat {
  const lines: string[] = [];
  let from = 0;
  while (lines.length < 80 && from < sample.length) {
    let nl = sample.indexOf('\n', from);
    if (nl === -1) nl = sample.length;
    let line = sample.slice(from, nl);
    if (line.endsWith('\r')) line = line.slice(0, -1);
    if (line.includes('\u001b')) line = stripAnsi(line);
    if (line.trim()) lines.push(line);
    from = nl + 1;
  }
  const preferred = hintedFormat(hint);
  let best: LogFormat = 'generic';
  let bestScore = 0;
  for (const f of preferred ? [preferred, ...DETECT_ORDER.filter((x) => x !== preferred)] : DETECT_ORDER) {
    let score = 0;
    for (const l of lines) {
      // Postgres continuation lines (DETAIL:) still identify the format.
      if (f === 'caddy' ? caddyObject(l) : parseHead(f, l) || (f === 'postgres' && POSTGRES_RE.test(l))) score++;
    }
    if (score > bestScore) {
      best = f;
      bestScore = score;
    }
  }
  return bestScore > 0 ? best : 'generic';
}

function hintedFormat(hint: { kind?: string; file?: string }): LogFormat | null {
  const file = (hint.file ?? '').toLowerCase();
  if (/access/.test(file)) return 'access';
  switch (hint.kind) {
    case 'laravel':
      return 'laravel';
    case 'php':
      return 'php';
    case 'nginx':
    case 'site':
      return /error/.test(file) ? 'nginx-error' : null;
    case 'apache':
      return 'apache-error';
    case 'mysql':
      return 'mysql';
    case 'postgres':
      return 'postgres';
    case 'redis':
    case 'valkey':
      return 'redis';
    default:
      return /laravel/.test(file) ? 'laravel' : null;
  }
}

// ---------------------------------------------------------------- parsing

/** UTF-8 byte length of `s.slice(from, to)` without allocating. */
export function utf8Length(s: string, from = 0, to = s.length): number {
  let n = 0;
  for (let i = from; i < to; i++) {
    const c = s.charCodeAt(i);
    if (c < 0x80) n += 1;
    else if (c < 0x800) n += 2;
    else if (c >= 0xd800 && c <= 0xdbff && i + 1 < to) {
      n += 4;
      i++;
    } else n += 3;
  }
  return n;
}

export interface ParseOptions {
  format: LogFormat;
  /** Byte offset of the first character of `text` in the file. */
  baseOffset?: number;
  /**
   * The last entry parsed so far (a live follow): lines at the start of
   * `text` that continue it are added to it instead of starting a new entry.
   * It is replaced in the result's `updatedPrev`, never mutated.
   */
  prev?: ParsedEntry | null;
}

export interface ParseResult {
  entries: ParsedEntry[];
  /** `prev` with the continuation lines `text` started with, when there were any. */
  updatedPrev: ParsedEntry | null;
}

/**
 * Split `text` (whole lines; a last line without its newline counts) into
 * entries. Byte offsets are exact for valid UTF-8 and CRLF files.
 */
export function parseLogEntries(text: string, opts: ParseOptions): ParseResult {
  const { format } = opts;
  const groups = GROUPS[format];
  const entries: ParsedEntry[] = [];
  let pos = opts.baseOffset ?? 0;
  let cur: { head: Head | null; offset: number; parts: string[]; end: number } | null = null;
  let prev = opts.prev && groups && opts.prev.headed ? opts.prev : null;
  let prevParts: string[] | null = null;
  let prevEnd = 0;

  const flush = () => {
    if (!cur) return;
    const h = cur.head;
    const first = cur.parts[0]!;
    // Caddy console (`INFO tls …`) has no timestamp, so it is not a head.
    // Read the level off the clean line; the message drops the level token.
    const g = !h && (format === 'generic' || format === 'caddy') ? genericBody(first) : null;
    const body = cur.parts.length === 1 ? first : cur.parts.join('\n');
    entries.push({
      offset: cur.offset,
      length: cur.end - cur.offset,
      level: h ? h.level : g?.level ?? guessLevel(first),
      ts: h?.ts ?? null,
      time: h?.time ?? null,
      channel: h?.channel ?? g?.channel ?? null,
      message: h ? h.message : cap(g ? g.message : first),
      text: body,
      lines: cur.parts.length,
      headed: Boolean(h),
      ...(h?.access ? { access: h.access } : {}),
    });
    cur = null;
  };

  let from = 0;
  const len = text.length;
  while (from < len) {
    let nl = text.indexOf('\n', from);
    const hasNl = nl !== -1;
    if (!hasNl) nl = len;
    let lineEnd = nl;
    if (lineEnd > from && text.charCodeAt(lineEnd - 1) === 13) lineEnd--;
    // Offsets stay on the raw file bytes. The parser and the stored text see
    // the line with ANSI removed, so a coloured `INFO` is still a level.
    const line = stripAnsi(text.slice(from, lineEnd));
    const bytes = utf8Length(text, from, nl) + (hasNl ? 1 : 0);
    const lineOffset = pos;
    pos += bytes;
    from = nl + 1;

    const head = parseHead(format, line);
    if (!head && groups) {
      if (prev) {
        if (prev.lines + (prevParts?.length ?? 0) < MAX_ENTRY_LINES) {
          prevParts ??= [];
          prevParts.push(line);
          prevEnd = pos;
          continue;
        }
        prev = null;
      } else if (cur?.head && cur.parts.length < MAX_ENTRY_LINES) {
        cur.parts.push(line);
        cur.end = pos;
        continue;
      }
    }
    prev = null; // only lines at the very start continue the previous entry
    flush();
    if (!line && !head) continue; // a blank line between entries is not an entry
    cur = { head, offset: lineOffset, parts: [line], end: pos };
  }
  flush();

  let updatedPrev: ParsedEntry | null = null;
  if (opts.prev && prevParts && prevParts.length) {
    const p = opts.prev;
    updatedPrev = {
      ...p,
      text: `${p.text}\n${prevParts.join('\n')}`,
      lines: p.lines + prevParts.length,
      length: prevEnd - p.offset,
    };
  }
  return { entries, updatedPrev };
}

// ---------------------------------------------------------------- counts

export type LevelCounts = Record<EntryLevel, number>;

export function emptyLevelCounts(): LevelCounts {
  return { emergency: 0, alert: 0, critical: 0, error: 0, warning: 0, notice: 0, info: 0, debug: 0, none: 0 };
}

export function countLevels(entries: readonly ParsedEntry[]): LevelCounts {
  const c = emptyLevelCounts();
  for (const e of entries) c[e.level]++;
  return c;
}

// ---------------------------------------------------------------- details

export interface StackFrame {
  /** `#3`, `1.` — the frame's number as written. */
  n: string;
  /** The raw frame line. */
  text: string;
  file: string | null;
  line: number | null;
  call: string | null;
  /** Framework/library code (vendor/, [internal function], {main}). */
  vendor: boolean;
}

export interface EntryDetails {
  /** The message without the context JSON (may span lines). */
  message: string;
  /** `Illuminate\…\QueryException` when the entry carries an exception. */
  exception: string | null;
  /** `/app/Http/Controllers/X.php:42` where it was thrown. */
  location: string | null;
  /** Stack frames, or null when the entry has none. */
  stack: StackFrame[] | null;
  /** Lines in the stack section that aren't frames (`[previous exception] …`). */
  stackNotes: string[];
  /** The Monolog context (exception stripped when it was turned into the stack). */
  context: unknown;
  /** The Monolog extra. */
  extra: unknown;
}

const FRAME_RE = /^#(\d+) (?:(.+?)\((\d+)\)|(\[internal function\])|(\{main\}))(?:: (.*))?$/;
const XDEBUG_FRAME_RE = /^(?:\[[^\]]+\] )?PHP\s+(\d+)\.\s+(.*?)\s+(\S+):(\d+)$/;
const VENDOR_RE = /[\\/](?:vendor|node_modules)[\\/]/;

export function parseFrame(raw: string): StackFrame | null {
  const line = raw.trim();
  let m = FRAME_RE.exec(line);
  if (m) {
    const file = m[2] ?? null;
    return {
      n: `#${m[1]}`,
      text: line,
      file,
      line: m[3] ? Number(m[3]) : null,
      call: m[6] ?? (m[5] ? '{main}' : null),
      vendor: Boolean(m[4] || m[5] || (file && VENDOR_RE.test(file))),
    };
  }
  m = XDEBUG_FRAME_RE.exec(line);
  if (m) {
    return { n: `${m[1]}.`, text: line, file: m[3]!, line: Number(m[4]), call: m[2]!, vendor: m[2] === '{main}()' || VENDOR_RE.test(m[3]!) };
  }
  return null;
}

/** Make a Monolog line-formatted JSON (raw newlines inside strings) parseable. */
function parseLooseJson(s: string): { ok: true; value: unknown } | { ok: false } {
  try {
    return { ok: true, value: JSON.parse(s.replace(/\r?\n/g, '\\n').replace(/\t/g, '\\t')) };
  } catch {
    return { ok: false };
  }
}

/** End index (exclusive) of the balanced JSON object/array starting at `s[start]`, or -1. */
function jsonEnd(s: string, start: number): number {
  const open = s[start];
  if (open !== '{' && open !== '[') return -1;
  let depth = 0;
  let inStr = false;
  for (let i = start; i < s.length; i++) {
    const c = s[i];
    if (inStr) {
      if (c === '\\') i++;
      else if (c === '"') inStr = false;
      continue;
    }
    if (c === '"') inStr = true;
    else if (c === '{' || c === '[') depth++;
    else if (c === '}' || c === ']') {
      depth--;
      if (depth === 0) return i + 1;
    }
  }
  return -1;
}

/**
 * Split a Monolog `message {context} [extra]` into its parts. Tries the
 * candidate ` {` / ` [` positions from the left: the first one where the rest
 * of the entry is exactly one or two JSON values wins.
 */
function splitMonolog(body: string): { message: string; context: unknown; extra: unknown; found: boolean } {
  let tries = 0;
  for (let i = body.indexOf(' ', 0); i !== -1 && tries < 24; i = body.indexOf(' ', i + 1)) {
    const c = body[i + 1];
    if (c !== '{' && c !== '[') continue;
    tries++;
    const end1 = jsonEnd(body, i + 1);
    if (end1 === -1) continue;
    const first = parseLooseJson(body.slice(i + 1, end1));
    if (!first.ok) continue;
    const rest = body.slice(end1).trim();
    if (!rest) return { message: body.slice(0, i), context: first.value, extra: null, found: true };
    if (rest[0] === '{' || rest[0] === '[') {
      const end2 = jsonEnd(rest, 0);
      if (end2 === rest.length) {
        const second = parseLooseJson(rest);
        if (second.ok) return { message: body.slice(0, i), context: first.value, extra: second.value, found: true };
      }
    }
  }
  return { message: body, context: null, extra: null, found: false };
}

/** `[object] (App\\Ex(code: 0): msg at /file.php:12)` → class + location. */
const LARAVEL_EXCEPTION_RE = /^\[object\] \(([\w\\]+)\(code: [^)]*\): ([\s\S]*?) at (\S+?:\d+)\)\s*$/;

function stackFrom(lines: string[]): { frames: StackFrame[]; notes: string[] } {
  const frames: StackFrame[] = [];
  const notes: string[] = [];
  for (const l of lines) {
    if (!l.trim() || l.trim() === '[stacktrace]' || /^(?:\[[^\]]+\] )?PHP Stack trace:$/.test(l.trim()) || l.trim() === 'Stack trace:') continue;
    const f = parseFrame(l);
    if (f) frames.push(f);
    else notes.push(l);
  }
  return { frames, notes };
}

const isFrameLine = (l: string) => parseFrame(l) !== null || /^\s*\[stacktrace\]\s*$|^(?:\[[^\]]+\] )?(?:PHP )?Stack trace:\s*$/.test(l);

/**
 * The expanded view of one entry: full message, exception, stack frames and
 * the JSON context. Cheap enough to call on expand; never called for the list.
 */
export function entryDetails(entry: ParsedEntry, format: LogFormat): EntryDetails {
  const lines = entry.text.split('\n');
  const first = lines[0] ?? '';
  const head = entry.headed ? parseHead(format, first) : null;
  const capped = head !== null && head.message.length > MAX_MESSAGE_CHARS;
  // Laravel's list message drops the context JSON; the details need all of it.
  const firstBody = !head ? first : capped || format === 'laravel' ? bodyAfterHead(format, first) : head.message;
  const out: EntryDetails = { message: '', exception: null, location: null, stack: null, stackNotes: [], context: null, extra: null };

  if (format === 'laravel') {
    const body = [firstBody, ...lines.slice(1)].join('\n');
    const split = splitMonolog(body);
    let messageText = split.message;
    let stackLines: string[] = [];
    if (split.found) {
      out.context = split.context;
      out.extra = split.extra;
      const ctx = split.context as Record<string, unknown> | null;
      const exc = ctx && typeof ctx === 'object' && !Array.isArray(ctx) ? ctx['exception'] : undefined;
      if (typeof exc === 'string') {
        const at = exc.indexOf('\n[stacktrace]\n');
        const summary = at === -1 ? exc : exc.slice(0, at);
        const m = LARAVEL_EXCEPTION_RE.exec(summary);
        if (m) {
          out.exception = m[1]!;
          out.location = m[3]!;
        }
        if (at !== -1) {
          stackLines = exc.slice(at + '\n[stacktrace]\n'.length).split('\n');
          const { exception: _drop, ...restCtx } = ctx as Record<string, unknown>;
          out.context = Object.keys(restCtx).length ? restCtx : null;
        }
      }
    }
    if (!stackLines.length) {
      // No parseable context: the trace follows the message as plain lines.
      const all = messageText.split('\n');
      const at = all.findIndex((l) => isFrameLine(l));
      if (at !== -1) {
        stackLines = all.slice(at);
        messageText = all.slice(0, at).join('\n');
      }
    }
    out.message = messageText.trimEnd();
    if (stackLines.length) {
      const { frames, notes } = stackFrom(stackLines);
      out.stack = frames.length ? frames : null;
      out.stackNotes = notes;
    }
    return out;
  }

  const caddy = format === 'caddy' ? caddyObject(first) : null;
  if (caddy) {
    const { level: _level, ts: _ts, logger: _logger, msg: _msg, error: _error, ...rest } = caddy;
    out.message = firstBody;
    out.context = Object.keys(rest).length ? rest : null;
    return out;
  }

  // Everything else: message lines until the first frame line, then the stack.
  const all = [firstBody, ...lines.slice(1)];
  const at = all.findIndex((l, i) => i > 0 && isFrameLine(l));
  if (at !== -1) {
    const { frames, notes } = stackFrom(all.slice(at));
    out.stack = frames.length ? frames : null;
    out.stackNotes = notes;
  }
  out.message = (at === -1 ? all : all.slice(0, at)).join('\n').trimEnd();
  if (format === 'php') {
    const m = /^(?:PHP )?(?:Fatal error|Parse error|Warning|Notice|Deprecated)?:?\s*(?:Uncaught )?([\w\\]+(?:Exception|Error))\b/.exec(out.message);
    if (m) out.exception = m[1]!;
    const loc = /(?: in | thrown in )(\S+?)(?::| on line )(\d+)/.exec(out.message);
    if (loc) out.location = `${loc[1]}:${loc[2]}`;
  }
  return out;
}

/** The whole message after the head prefix (when the capped `message` was cut). */
function bodyAfterHead(format: LogFormat, line: string): string {
  if (format === 'laravel') {
    const m = LARAVEL_RE.exec(line);
    if (m) return m[4]!;
    const a = artisanHead(line);
    if (a) return a.message;
  }
  if (format === 'generic' || format === 'caddy') {
    const a = (format === 'caddy' ? caddyHead(line) : null) ?? artisanHead(line);
    if (a) return a.message;
    const g = genericBody(line);
    if (g) return g.message;
  }
  return line;
}

// ---------------------------------------------------------------- deep links

/** `envkit://logs?source=<id>&at=<offset>` — an entry anyone can paste into the viewer. */
export const LOG_LINK_PREFIX = 'envkit://logs';

export interface LogLink {
  source: string;
  offset: number;
}

export function encodeLogLink(link: LogLink): string {
  return `${LOG_LINK_PREFIX}?source=${encodeURIComponent(link.source)}&at=${Math.max(0, Math.floor(link.offset))}`;
}

/** The in-app route for a link (HashRouter path + query). */
export function logLinkRoute(link: LogLink): string {
  return `/logs?source=${encodeURIComponent(link.source)}&at=${Math.max(0, Math.floor(link.offset))}`;
}

/**
 * Read a link back: the `envkit://logs?…` form, the in-app `/logs?…` /
 * `#/logs?…` route, or a bare `?source=…&at=…` query. Null when it isn't one.
 */
export function decodeLogLink(input: string): LogLink | null {
  const s = input.trim();
  let query: string;
  if (s.startsWith(LOG_LINK_PREFIX)) query = s.slice(LOG_LINK_PREFIX.length);
  else {
    const m = /^(?:#?\/logs)?(\?.*)$/.exec(s);
    if (!m) return null;
    query = m[1]!;
  }
  if (!query.startsWith('?')) return null;
  const params = new URLSearchParams(query.slice(1));
  const source = params.get('source');
  const at = params.get('at');
  if (!source || at === null || !/^\d+$/.test(at)) return null;
  const offset = Number(at);
  return Number.isSafeInteger(offset) ? { source, offset } : null;
}
