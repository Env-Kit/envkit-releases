/**
 * Per-site custom log sources (#143): file names or glob patterns, relative to
 * the site's root, that the Logs views list next to the logs EnvKit finds on
 * its own — `var/log/*.log`, `logs/app-*.log`, `storage/logs/imports/*.log`.
 * Stored on the site (`log_paths`) and/or declared by the project's
 * envkit.json (`"logs": [...]`).
 *
 * Scope (enforced here, by the engine's expansion and by the log allowlist):
 *
 * - Relative to the site root only. No absolute paths, no `~`, no `..`
 *   segment: envkit.json is committed to repositories and the MCP server can
 *   set these too, and a log source can be read, cleared and deleted — so a
 *   pattern must never reach outside the project (an `../../.ssh/*` from a
 *   cloned repo, a tampered file). The engine also checks every matched file's
 *   REAL path is still inside the site root, so a symlink can't lead out.
 * - The file name must look like a log: `.log`, `.txt`, `.out`, `.err`,
 *   `.jsonl`, `.ndjson`, or a numbered rotation like `app.log.1`. A pattern
 *   can't make `.env`, `composer.json` or source code a "log" that one click
 *   could truncate.
 *
 * Glob syntax: `*` and `?` within one path segment, `**` as a whole segment
 * for any depth (bounded; node_modules, vendor and dot-folders are skipped).
 *
 * Shared by the engine (validation in mergeSitePatch, envkit.json, the
 * expansion) and the renderer (the same messages before anything is sent), so
 * it has no fs access.
 */

/** Most custom sources a site can carry. */
export const MAX_LOG_PATHS = 20;
const MAX_PATTERN_LENGTH = 200;

export type LogPathProblem =
  | 'required'
  | 'tooLong'
  | 'absolute'
  | 'parent'
  | 'chars'
  | 'globSegment'
  | 'extension'
  | 'duplicate'
  | 'tooMany';

const MESSAGES: Record<LogPathProblem, string> = {
  required: 'Enter a file name or pattern.',
  tooLong: `A log path can be at most ${MAX_PATTERN_LENGTH} characters.`,
  absolute: 'Use a path inside the project folder, relative to the site root (e.g. var/log/*.log).',
  parent: 'A log path cannot use "." or ".." segments or "//" — it must stay inside the project folder.',
  chars: 'A log path cannot contain quotes, < > |, control characters or a drive letter.',
  globSegment: '"**" must be a whole path segment (e.g. logs/**/*.log) and cannot be the file name.',
  extension: 'The file name must end in .log, .txt, .out, .err, .jsonl or .ndjson (or a rotation like .log.1).',
  duplicate: 'Each log path can only be listed once.',
  tooMany: `A site can have at most ${MAX_LOG_PATHS} custom log paths.`,
};

export class LogPathError extends Error {
  constructor(
    readonly problem: LogPathProblem,
    /** 0-based index of the offending row (−1 for list-level problems). */
    readonly index: number,
    readonly pattern?: string,
  ) {
    const where = index >= 0 ? `Log path ${index + 1}${pattern ? ` (${pattern})` : ''}: ` : 'Log paths: ';
    super(where + MESSAGES[problem]);
    this.name = 'LogPathError';
  }
}

/** English message for a problem (the renderer translates the code instead). */
export function logPathProblemMessage(problem: LogPathProblem): string {
  return MESSAGES[problem];
}

/** Trim, `\` → `/`, drop a leading `./`: ` .\var\log\*.log ` → `var/log/*.log`. */
export function normalizeLogPath(raw: string): string {
  let p = String(raw ?? '').trim().replace(/\\/g, '/');
  while (p.startsWith('./')) p = p.slice(2);
  return p;
}

/** Glob pattern text of a file-name segment that may still match a log-like name. */
const LAST_SEGMENT_RE = /\.(?:log|txt|out|err|jsonl|ndjson)$|\.log\.(?:\d+|\*)$/i;
/** A real file name that counts as a log (checked on every match). */
const LOG_FILE_NAME_RE = /\.(?:log|txt|out|err|jsonl|ndjson)$|\.log\.\d+$/i;

export function isLogLikeFileName(name: string): boolean {
  return LOG_FILE_NAME_RE.test(name);
}

/** Why one pattern is invalid (after normalization), or null. */
export function logPathProblem(raw: string): LogPathProblem | null {
  const p = normalizeLogPath(raw);
  if (!p) return 'required';
  if (p.length > MAX_PATTERN_LENGTH) return 'tooLong';
  if (p.startsWith('/') || p.startsWith('~') || /^[A-Za-z]:/.test(p)) return 'absolute';
  // eslint-disable-next-line no-control-regex
  if (/["<>|:\u0000-\u001f\u007f]/.test(p)) return 'chars';
  const segs = p.split('/');
  if (segs.some((s) => s === '' || s === '.' || s === '..')) return 'parent';
  if (segs.some((s) => s.includes('**') && s !== '**')) return 'globSegment';
  const last = segs[segs.length - 1]!;
  if (last === '**') return 'globSegment';
  if (!LAST_SEGMENT_RE.test(last)) return 'extension';
  return null;
}

/** Whether a pattern has wildcards (it can match files that appear later). */
export function isLogGlob(pattern: string): boolean {
  return /[*?]/.test(pattern);
}

/**
 * Validate and normalize a list (the user's order is kept). Throws a
 * {@link LogPathError} naming the first bad row.
 */
export function normalizeLogPaths(input: unknown): string[] {
  if (input === null || input === undefined) return [];
  if (!Array.isArray(input)) throw new LogPathError('required', -1);
  if (input.length > MAX_LOG_PATHS) throw new LogPathError('tooMany', -1);
  const out: string[] = [];
  input.forEach((row: unknown, i) => {
    const raw = typeof row === 'string' ? row : '';
    const problem = logPathProblem(raw);
    if (problem) throw new LogPathError(problem, i, raw.trim() || undefined);
    const p = normalizeLogPath(raw);
    if (out.includes(p)) throw new LogPathError('duplicate', i, p);
    out.push(p);
  });
  return out;
}

/** The valid, de-duplicated subset of a list — for hand-edited or older data that must not throw. */
export function validLogPaths(input: unknown): string[] {
  if (!Array.isArray(input)) return [];
  const out: string[] = [];
  for (const row of input) {
    if (typeof row !== 'string' || logPathProblem(row)) continue;
    const p = normalizeLogPath(row);
    if (!out.includes(p)) out.push(p);
    if (out.length >= MAX_LOG_PATHS) break;
  }
  return out;
}

/**
 * Regex for ONE path segment of a pattern (`app-*.log` → /^app-[^/]*\.log$/).
 * `caseInsensitive` for Windows / default macOS volumes.
 */
export function segmentRegex(segment: string, caseInsensitive: boolean): RegExp {
  let src = '';
  for (const ch of segment) {
    if (ch === '*') src += '[^/]*';
    else if (ch === '?') src += '[^/]';
    else src += ch.replace(/[.+^${}()|[\]\\]/g, '\\$&');
  }
  return new RegExp(`^${src}$`, caseInsensitive ? 'i' : '');
}
