/**
 * Turn a raw thrown value into a clean, human message for toasts/inline errors.
 * Strips "Error:" noise and multi-line stderr dumps, and maps the common technical
 * failures (permissions, missing files, network, busy ports) to friendly, actionable
 * text. Engine errors that are already user-facing pass through tidied, not rewritten.
 */
import i18n from 'i18next';
import { isExpectedSleepRefusal } from '../../../shared/site-sleep-rules';
import { isEnvironmentError } from '../../../shared/environment-errors';
import { isAiAgentError } from '../../../shared/ai-agent';
import { ltr } from './bidi';
import { noteReported } from './reported-errors';

/**
 * Friendly texts produced from an environment error (see shared/environment-errors).
 * prettifyError drops the `[diag]` line and rewrites EPERM & co., so the toast can't
 * tell from its text alone; it asks here instead (`fromEnvironmentError`). Bounded.
 */
const environmentTexts = new Set<string>();

function rememberEnvironmentText(text: string): void {
  environmentTexts.add(text);
  if (environmentTexts.size > 50) environmentTexts.delete(environmentTexts.values().next().value as string);
}

/** True when `text` (optionally behind a "Label: " prefix) came out of prettifyError for an environment error. */
export function fromEnvironmentError(text: string): boolean {
  for (const t of environmentTexts) if (text === t || text.endsWith(`: ${t}`)) return true;
  return false;
}

/** Translate via the app's i18next instance; English when it isn't set up (tests). */
function tr(key: string, fallback: string): string {
  return i18n.isInitialized ? i18n.t(key, { defaultValue: fallback }) : fallback;
}

/** autoRunBlockMessage's stable phrase (engine/cmd-autorun.ts AUTORUN_BLOCK_MARKER). */
const AUTORUN_BLOCK_RE = /because cmd\.exe's AutoRun is broken/;

const GENERIC = (): string => tr('ux.error.generic', 'Something went wrong.');

/** `Couldn't uninstall mysql 11.4.2`: the service as the user knows it. */
function serviceLabel(id: string, version: string): string {
  if (id !== 'mysql') return `${UNIT_NAMES[id] ?? id} ${version}`;
  return `${parseInt(version, 10) >= 10 ? 'MariaDB' : 'MySQL'} ${version}`;
}

const MAX_CHARS = 300;
const KEPT_START = 100;

/**
 * At most MAX_CHARS, cut in the middle: the start says what failed, and the end is where a message
 * says what to do about it (a long path in between must not push that out). The end starts at a
 * word or a path separator where it can, so a file name stays readable.
 */
function shorten(text: string): string {
  const chars = Array.from(text); // never half of a surrogate pair
  if (chars.length <= MAX_CHARS) return text;
  const start = chars.slice(0, KEPT_START).join('').replace(/\s+\S{0,20}$/, '').trimEnd();
  const from = chars.length - (MAX_CHARS - KEPT_START - 3);
  const tail = chars.slice(from).join('');
  // A cut right behind a space or a separator leaves a whole word: only a piece of one is dropped.
  const end = (/[\s\\/]/.test(chars[from - 1]) ? tail : tail.replace(/^[^\s\\/]{0,40}(?=[\s\\/])/, '')).trimStart();
  return `${start} … ${end}`;
}

/** A program's own words, short enough for a toast. */
function shortReason(said: string): string {
  return shorten(said.split(/\r?\n/).slice(0, 2).join(' — ').trim());
}

/**
 * Refusals of the engine that name something (a file, a version, a reason): said in the language
 * of the window with those names in it. The English text is the engine's own, tidied below.
 */
const REFUSALS: { re: RegExp; key: string; values?: (g: Record<string, string>) => Record<string, string> }[] = [
  // db_server.rs drop_steps: one drop and several.
  { re: /The snapshot failed, so nothing was dropped: (?<reason>[^]+)/, key: 'snapshotFailed', values: (g) => ({ reason: shortReason(g.reason) }) },
  // db_snapshots.rs restore.
  { re: /Snapshot \S+ of "(?<name>[^"\n]+)" can't be restored: the dump ends before the database does .*can still be imported from (?<file>[^\n]+)/, key: 'snapshotCutOff' },
  // db_snapshots.rs restore_failed: what is left is said last, after the server's own lines.
  { re: /Failed to restore "(?<name>[^"\n]+)" from \S+: (?<reason>[^]+?) The database was emptied for the restore/, key: 'restoreLeftEmpty', values: (g) => ({ name: g.name, reason: shortReason(g.reason) }) },
  // db_server.rs pick.
  { re: /^(?<server>(?:MySQL|MariaDB) \S+) is not set up in EnvKit\.$/, key: 'dbVersionNotSetUp' },
  // atomic.rs read_to_edit.
  { re: /^(?<file>[^\n]+): it is saved as UTF-16, so EnvKit left it alone\./, key: 'savedAsUtf16' },
  // project_config.rs write_failed: "Access is denied" alone says nothing about which file. One
  // that explains itself after the reason (macOS privacy) stays as the engine wrote it.
  { re: /^Couldn't write (?<file>[^\n]*[\\/][^\n]*?): (?:Access is denied\.?|Permission denied) \(os error \d+\)$/i, key: 'writeDenied', values: (g) => ({ file: ltr(g.file) }) },
  // site_php.rs missing_refusal.
  { re: /PHP (?<version>\S+) is not installed, and (?<site>[^\n]+?) is set to it\. Install it/, key: 'phpVersionMissing' },
  // prod_serve.rs build_failed.
  { re: /^Build failed for "(?<site>[^"\n]+)" \(exit (?<code>-?\d+)\)\. The build log says why: (?<log>[^\n]+)/, key: 'buildFailed' },
  // installer.rs move_databases.
  { re: /Couldn't uninstall (?<id>\S+) (?<version>\S+): its (?:databases are in (?<beside>[^\n]+), next to the program files|data folder (?<linked>[^\n]+) is not a plain folder)/, key: 'uninstallDataBeside', values: (g) => ({ service: serviceLabel(g.id, g.version), folder: g.beside ?? g.linked }) },
  { re: /Couldn't uninstall (?<id>\S+) (?<version>\S+): .*?(?<folder>(?:[A-Za-z]:)?[\\/][^\n]*?) could not be moved aside \((?<reason>[^\n]+)\)\. Stop the server/, key: 'uninstallInUse', values: (g) => ({ service: serviceLabel(g.id, g.version), folder: g.folder, reason: g.reason }) },
  { re: /Couldn't uninstall (?<id>\S+) (?<version>\S+): (?:its data folder )?(?<folder>[^\n]+?) can't be read \((?<reason>[^\n]+)\)(?:,|\. Nothing)/, key: 'uninstallUnreadable', values: (g) => ({ service: serviceLabel(g.id, g.version), folder: g.folder, reason: g.reason }) },
];

function refusal(raw: string): string | null {
  if (!i18n.isInitialized) return null;
  for (const { re, key, values } of REFUSALS) {
    const groups = re.exec(raw)?.groups;
    if (groups) return i18n.t(`ux.error.${key}`, { ...(values ? values(groups) : groups), interpolation: { escapeValue: false } });
  }
  return null;
}

/** `specific` maps one exact message; the others only name the kind of failure. */
const FRIENDLY: { re: RegExp; key: string; msg: string; specific?: boolean }[] = [
  {
    // git's fix is on lines 5-6 of its message; the two-line tidy below would leave
    // only "Author identity unknown — *** Please tell me who you are." in the toast.
    re: /\b(?:Author|Committer) identity unknown\b/,
    key: 'ux.error.gitIdentity',
    specific: true,
    msg: 'Git needs your name and email before it can commit. Run these once in a terminal, then commit again: git config --global user.name "Your Name" and git config --global user.email "you@example.com". If the terminal can’t find git, add it under Tools → Environment (PATH).',
  },
  {
    // Let's Encrypt DNS-01 with the user's Cloudflare token: the engine's hint
    // (describeCloudflareApiError) or a raw auth/permission code from the API.
    re: /Cloudflare [^\n]*failed: (?:the Cloudflare API token is invalid|\[[^\n]*"code":(?:6003|6111|9109|10000)\b)/,
    key: 'ux.error.cloudflareToken',
    specific: true,
    msg: 'Cloudflare rejected the API token: it is invalid or lacks the “Zone → DNS → Edit” permission for this domain’s zone. Create a token with that permission (Cloudflare dashboard → My Profile → API Tokens) and paste it again.',
  },
  {
    // site_backup.rs restore: a cut-off or broken zip, or a file in it that fails its checksum
    // (the engine names its temporary copy, which means nothing to the user).
    re: /The backup file [^\n]+ is damaged or incomplete, so it can't be restored|Couldn't unpack [^\n]+ from the backup \([^\n]*Invalid checksum\)\. Nothing was changed\./,
    key: 'ux.error.backupDamaged',
    specific: true,
    msg: 'The backup file is damaged or incomplete, so it can’t be restored. Nothing was changed: the site is as it was.',
  },
  {
    // share_local.rs site_refusal: at the start of a share, and the reason a running one was stopped.
    re: /EnvKit can't read [^\n]+, so it doesn't know which developer pages to hide/,
    key: 'ux.error.shareUnreadable',
    specific: true,
    msg: 'EnvKit can’t read the project’s folder or its .env file, so it doesn’t know which developer pages to hide from visitors. Check that the folder is there and that no other program holds the file, then share again.',
  },
  {
    re: /EPERM|operation not permitted|EACCES|access is denied/i,
    key: 'ux.error.permission',
    msg: 'Permission denied — antivirus or Windows may be blocking EnvKit. Try running it as administrator, or add an exclusion for its folder.',
  },
  {
    re: /EADDRINUSE|address already in use/i,
    key: 'ux.error.portInUse',
    msg: 'That port is already in use by another program. Close it or pick a different port.',
  },
  {
    re: /ECONNREFUSED|ETIMEDOUT|ENOTFOUND|EAI_AGAIN|getaddrinfo|ERR_INTERNET_DISCONNECTED|ERR_NETWORK|ERR_ACCESS_DENIED|network error/i,
    key: 'ux.error.network',
    msg: 'Network problem — check your internet connection and try again.',
  },
  {
    // mod_fcgid split php-cgi's path on a space ("Wrapper C:/New cannot be
    // accessed … cannot find the file specified"). Must precede notFound, which
    // would otherwise swallow it. A head still ending in php-cgi is a whole,
    // missing path — not this case.
    re: /\bWrapper (?!\S*php-cgi(?:\.exe)?\s)\S+ cannot be accessed/i,
    key: 'ux.error.spacedPath',
    specific: true,
    msg: 'Apache couldn’t run PHP because EnvKit’s data folder path contains a space. Apply the configuration again; if it still fails, move the data folder to a path without spaces (Settings → Move data directory) or use nginx.',
  },
  {
    re: /ENOENT|no such file|cannot find the (?:file|path)/i,
    key: 'ux.error.notFound',
    msg: 'A required file or program couldn’t be found.',
  },
  {
    re: /ENOSPC|no space left/i,
    key: 'ux.error.diskFull',
    msg: 'Your disk is full — free up some space and try again.',
  },
];

/** A last line of a tool's own output, not a sentence the engine wrote. */
const TOOL_OUTPUT_RE = /^(?:fatal|error|warning|hint|note|npm|at)\b/i;

/**
 * The engine's explanation of a failure: it adds it as paragraphs of their own after what the
 * program printed (`{why}\n\n{hint}` all over the Rust engine). Those are the paragraphs at the end
 * that read as sentences; the end of a raw dump doesn't. All of them are kept: a failed import says
 * what became of the data in one and what became of the files in the next. '' when there is none.
 */
function explanationOf(raw: string): { head: string; explanation: string } {
  const paragraphs = raw.split(/\r?\n[ \t]*\r?\n/).map((p) => p.trim()).filter(Boolean);
  let from = paragraphs.length;
  let size = 0;
  while (from > 1) {
    const p = paragraphs[from - 1];
    if (!/[.!)]$/.test(p) || TOOL_OUTPUT_RE.test(p) || p.split('\n').length > 10) break;
    if (size + p.length > 2000) break;
    size += p.length;
    from -= 1;
  }
  return { head: paragraphs.slice(0, from).join('\n'), explanation: paragraphs.slice(from).join(' ') };
}

/**
 * A one-paragraph message in which the engine itself explains a technical failure: sentences
 * after the one with the code say what to do or what happened ("… its folder is in use (EPERM).
 * Close editors … then try again. Nothing was changed."). They say more than the generic line for
 * that code, which would also point somewhere else (antivirus, administrator).
 */
function explainsItself(raw: string): boolean {
  if (raw.includes('\n') || raw.length > 2000 || TOOL_OUTPUT_RE.test(raw) || !/[.!)]$/.test(raw)) return false;
  const sentences = raw.split(/(?<=[.!?)])\s+(?=[A-Z"])/);
  const technical = sentences.map((s) => FRIENDLY.some(({ re, specific }) => !specific && re.test(s))).lastIndexOf(true);
  return technical >= 0 && sentences.slice(technical + 1).some((s) => s.split(/\s+/).length > 2);
}

/** The engine names its units in lower case ("mariadb exited while starting"). */
const UNIT_NAMES: Record<string, string> = { mariadb: 'MariaDB', postgres: 'PostgreSQL', php: 'PHP', mongodb: 'MongoDB', rustfs: 'RustFS', rabbitmq: 'RabbitMQ', opensearch: 'OpenSearch', frankenphp: 'FrankenPHP' };
function capital(text: string): string {
  const unit = /^([a-z]+)(?= exited while starting\b)/.exec(text)?.[1];
  const name = unit && UNIT_NAMES[unit];
  return name ? name + text.slice(unit.length) : text.charAt(0).toUpperCase() + text.slice(1);
}

export function prettifyError(err: unknown): string {
  const original = (
    err instanceof Error ? err.message : typeof err === 'string' ? err : String(err ?? '')
  ).trim();
  const text = prettify(original);
  if (original && isEnvironmentError(original)) rememberEnvironmentText(text);
  noteReported(err, text);
  return text;
}

function prettify(original: string): string {
  let raw = original;
  if (!raw) return GENERIC();
  // Drop Electron's IPC wrapper ("Error invoking remote method 'envkit:x': "),
  // THEN one or more leading "Error:" prefixes (the wrapper comes first).
  raw = raw.replace(/^Error invoking remote method '[^']+':\s*/i, '');
  raw = raw.replace(/^(?:Error:\s*)+/i, '').trim();
  // Engine `[diag] key=value; …` lines are facts for the log, not the error. They
  // also quote what a probe printed (e.g. a broken cmd AutoRun's "The system
  // cannot find the path specified.").
  raw = raw.replace(/^[ \t]*\[diag\][^\n]*(?:\n|$)/gm, '').trim();
  const refused = refusal(raw);
  if (refused) return refused;
  // A sleep refusal starts with the site name: keep it as written.
  if (isExpectedSleepRefusal(raw)) return raw;
  const lines = raw
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter(Boolean);
  // The cmd AutoRun explanation is the engine's own actionable text (what to
  // click, the registry key). It must win before FRIENDLY: install-db stderr
  // still contains "The system cannot find the path specified." on its own
  // line, and notFound would replace the whole message — hiding this text and
  // the "Fix cmd AutoRun" button, which keys off "Command Processor\AutoRun"
  // inside it. Never cut the line either — the cap ended it at
  // "(you'll".
  const autoRunAt = lines.findIndex((l) => AUTORUN_BLOCK_RE.test(l));
  if (autoRunAt >= 0) {
    const kept = lines.slice(Math.max(0, autoRunAt - 1), autoRunAt + 1).join(' — ');
    return capital(kept);
  }
  // An AI agent error names the agent and its fix (log in, pick one on the AI
  // page), and the UI keys its "Open AI page" link off that text: FRIENDLY must
  // not swap it for a generic network/permission line taken from the reason.
  if (isAiAgentError(raw)) return lines.slice(0, 2).join(' — ').slice(0, 400);
  // The engine's explanation says more than a generic line ("a required file couldn't be
  // found") picked from the program's output above it, and is never cut: it names the fix.
  const { head: said, explanation } = explanationOf(raw);
  // Known raw/technical failures → friendly, actionable text.
  const explained = !explanation && explainsItself(raw);
  for (const { re, key, msg, specific } of FRIENDLY) {
    if (!specific && explained) continue;
    if (re.test(specific || !explanation ? raw : explanation)) return tr(key, msg);
  }
  if (explained) return capital(raw);
  // Otherwise keep the message, but tidy it: the first couple of meaningful lines,
  // capped so a stderr dump can't become a wall of text.
  const head = explanation ? said.split(/\r?\n/).map((l) => l.trim()).filter(Boolean) : lines;
  const tidied = shorten((head.slice(0, 2).join(' — ') || raw).trim());
  const cleaned = explanation ? `${tidied} — ${explanation}` : tidied;
  return cleaned ? capital(cleaned) : GENERIC();
}
