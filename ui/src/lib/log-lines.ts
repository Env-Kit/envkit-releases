/**
 * Pure helpers behind the Logs viewer: how severe a line reads, and where its
 * leading timestamp ends — so the viewer can tint errors and dim timestamps
 * across nginx, PHP, MySQL, Postgres, Redis and friends without a parser per
 * service. Heuristic on purpose: a wrong guess only changes a tint.
 */
import { MAX_ENTRY_LINES, splitTimestamp } from '@shared/log-entry';
import { newestFirst } from '@shared/log-order';
import { guessLineLevel, stripAnsi } from '@shared/log-parse';

export type LogLevel = 'error' | 'warn' | 'info' | 'debug';

/** Severity of one line, or null when nothing in it says (shared with the entries parser). */
export function lineLevel(line: string): LogLevel | null {
  return guessLineLevel(line);
}

/**
 * Leading timestamp, if the line starts with one (nginx, php, laravel, mysql,
 * postgres, redis — see shared/log-entry.ts, which the engine's whole-file
 * search uses too). Returns [timestamp, rest] or null.
 */
export { splitTimestamp } from '@shared/log-entry';

/**
 * A continuity marker in the live buffer (#143): the engine's follow events
 * (the file was replaced, truncated, removed, a newer daily file took over, a
 * catch-up skipped bytes). Stored in the text buffer as one sentinel line so it
 * stays in place among the log lines; rendered as a translated notice.
 */
export interface LogMarker {
  kind: 'switched' | 'rotated' | 'truncated' | 'missing' | 'gap';
  file?: string;
  skippedBytes?: number;
}

const MARKER_PREFIX = '\u0000envkit-marker:';

/** The sentinel line (with its newline) for a marker. */
export function markerLine(marker: LogMarker): string {
  return `${MARKER_PREFIX}${JSON.stringify(marker)}\n`;
}

export function parseMarker(text: string): LogMarker | null {
  if (!text.startsWith(MARKER_PREFIX)) return null;
  try {
    return JSON.parse(text.slice(MARKER_PREFIX.length)) as LogMarker;
  } catch {
    return null;
  }
}

/** "12.4 KB" — sizes in the log list and notices. */
export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(bytes < 10 * 1024 ? 1 : 0)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

type Translate = (key: string, opts?: Record<string, unknown>) => string;

/** The translated sentence for a marker. */
export function markerText(t: Translate, m: LogMarker): string {
  const file = m.file ?? '';
  switch (m.kind) {
    case 'switched':
      return t('logs.markerSwitched', { file });
    case 'rotated':
      return t('logs.markerRotated', { file });
    case 'truncated':
      return t('logs.markerTruncated', { file });
    case 'missing':
      return t('logs.markerMissing', { file });
    case 'gap':
      return t('logs.markerGap', { file, size: formatBytes(m.skippedBytes ?? 0) });
  }
}

export interface LogLine {
  /** 1-based position in the loaded buffer (stable while filtering). */
  n: number;
  text: string;
  level: LogLevel | null;
  /** A continuation of the entry above (a stack frame, a wrapped context dump). */
  cont?: boolean;
  /** Set on a continuity marker row instead of a log line. */
  marker?: LogMarker;
}

export type LevelFilter = 'all' | 'error' | 'warn';

/** One grouped entry: a timestamped head line plus its continuation lines, or a marker. */
export interface LogEntry {
  lines: LogLine[];
  /** Starts with a timestamp (continuation lines attach only to a headed entry). */
  headed: boolean;
  level: LogLevel | null;
  marker: boolean;
}

/**
 * Split raw lines into entries (see {@link buildLogLines}). `n` numbers each
 * line from `firstN` in buffer order.
 */
export function groupLogEntries(raw: string[], firstN = 1): { entries: LogEntry[]; total: number } {
  const entries: LogEntry[] = [];
  let current: LogEntry | null = null;
  let total = 0;
  raw.forEach((rawText, i) => {
    const n = firstN + i;
    const text = stripAnsi(rawText);
    const marker = parseMarker(text);
    if (marker) {
      entries.push({ lines: [{ n, text: '', level: null, marker }], headed: false, level: null, marker: true });
      current = null;
      return;
    }
    total++;
    const headed = splitTimestamp(text) !== null;
    const level = lineLevel(text);
    if (current && !headed && current.headed && current.lines.length < MAX_ENTRY_LINES) {
      current.lines.push({ n, text, level, cont: true });
      if (!current.level && level) current.level = level;
      return;
    }
    current = { lines: [{ n, text, level }], headed, level, marker: false };
    entries.push(current);
  });
  return { entries, total };
}

/**
 * Filter (text + level) and order grouped entries for display, flattening them
 * back to rows. Shared by the single-file view and the combined view.
 */
export function filterLogEntries<E extends LogEntry>(
  entries: E[],
  opts: { query: string; level: LevelFilter; order: 'asc' | 'desc' },
): { kept: E[]; errors: number; warnings: number; matches: number } {
  const q = opts.query.trim().toLowerCase();
  let errors = 0;
  let warnings = 0;
  let matches = 0;
  const kept: E[] = [];
  for (const e of entries) {
    if (e.marker) {
      kept.push(e); // seams stay visible whatever the filter
      continue;
    }
    if (e.level === 'error') errors++;
    else if (e.level === 'warn') warnings++;
    if (q && !e.lines.some((l) => l.text.toLowerCase().includes(q))) continue;
    if (opts.level === 'error' && e.level !== 'error') continue;
    if (opts.level === 'warn' && e.level !== 'error' && e.level !== 'warn') continue;
    matches += e.lines.length;
    kept.push(e);
  }
  return { kept: opts.order === 'desc' ? newestFirst(kept) : kept, errors, warnings, matches };
}

/** Rows of kept entries; every row takes its entry's level so a whole exception is tinted alike. */
export function entryRows(e: LogEntry): LogLine[] {
  return e.marker || e.lines.length === 1 ? e.lines : e.lines.map((l) => (l.level === e.level ? l : { ...l, level: e.level }));
}

/**
 * Number, classify, filter (text + level) and order the buffer for display —
 * by whole ENTRY, not by line (#143). An entry is a line that starts with a
 * timestamp plus the lines after it that don't (Laravel's
 * `[2026-10-12 10:00:00] local.ERROR: …` followed by `[stacktrace]` and `#0 …`
 * frames, a PHP fatal's stack): a filter that matches any of its lines keeps
 * all of them, the level comes from its first line, and newest-first reverses
 * entries while each keeps its own line order. Lines before the first
 * timestamped line (a tail that starts mid-entry) and logs without timestamps
 * stay one line per entry.
 */
export function buildLogLines(
  content: string,
  opts: { query: string; level: LevelFilter; order: 'asc' | 'desc' },
): { lines: LogLine[]; total: number; errors: number; warnings: number; matches: number } {
  const raw = content.split('\n');
  if (raw.length && raw[raw.length - 1] === '') raw.pop();
  const { entries, total } = groupLogEntries(raw);
  const { kept, errors, warnings, matches } = filterLogEntries(entries, opts);
  return { lines: kept.flatMap(entryRows), total, errors, warnings, matches };
}

export type LogTokenKind = 'level-error' | 'level-warn' | 'level-info' | 'level-debug' | 'pid' | 'string' | 'key' | 'text';

/**
 * Split the text after the timestamp into coloured tokens: level tags
 * ([error], LOG:, PHP Warning:, [Note]…), process ids ([123], 79850#0:, *1),
 * quoted strings and key= names. Everything else stays plain text.
 */
const TOKEN_RE =
  /(\[(?:emerg|alert|crit|error|ERROR|Error|warn|WARN|Warning|notice|Note|info|INFO|System|debug|DEBUG)\])|(\b(?:PANIC|FATAL|ERROR|WARNING|LOG|NOTICE|INFO|DEBUG\d?|DETAIL|HINT|STATEMENT|CONTEXT):)|(PHP (?:Fatal error|Parse error|Warning|Notice|Deprecated|Stack trace):?)|(\[\d+\]|\b\d+#\d+:|\*\d+\b|^\s*\d+:[A-Z]\b)|("[^"]*")|(\b[a-zA-Z_][\w.-]*=)/g;

function levelTokenKind(tag: string): LogTokenKind {
  const t = tag.toLowerCase();
  if (/emerg|alert|crit|error|fatal|panic|parse/.test(t)) return 'level-error';
  if (/warn|deprecated/.test(t)) return 'level-warn';
  if (/debug/.test(t)) return 'level-debug';
  return 'level-info';
}

export function tokenizeLogText(text: string): Array<{ kind: LogTokenKind; text: string }> {
  const out: Array<{ kind: LogTokenKind; text: string }> = [];
  let last = 0;
  TOKEN_RE.lastIndex = 0;
  for (let m = TOKEN_RE.exec(text); m; m = TOKEN_RE.exec(text)) {
    if (m[0] === '') {
      TOKEN_RE.lastIndex++;
      continue;
    }
    if (m.index > last) out.push({ kind: 'text', text: text.slice(last, m.index) });
    const kind: LogTokenKind =
      m[1] || m[2] || m[3] ? levelTokenKind(m[0]) : m[4] ? 'pid' : m[5] ? 'string' : 'key';
    out.push({ kind, text: m[0] });
    last = m.index + m[0].length;
  }
  if (last < text.length) out.push({ kind: 'text', text: text.slice(last) });
  return out;
}
