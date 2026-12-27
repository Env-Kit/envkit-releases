import type { ServiceDiagnosisInfo } from '@shared/ipc';

/**
 * Should a failed MySQL repair go on to offer resetting the data folder?
 *
 * Only when the failure is about the data folder itself — corrupt/locked
 * InnoDB files, a half-run install-db, "must be writable", a missing data dir.
 * A port conflict, a missing VC++ runtime or a bad binary is NOT fixed by a
 * fresh data folder, so those keep their own error instead of a reset prompt.
 */

/** Text that a port conflict produced (checked as a veto alongside the diagnosis kind). */
const PORT_CONFLICT_RE =
  /address already in use|already in use|bind on tcp\/ip port|another mysqld server running on port|MY-010262|\bbind\(\)/i;

/** Files/dirs that live in the data folder (for errno 2/13 lines). */
const DATADIR_FILE_RE =
  /ibdata\d*|ib_logfile\d*|#innodb_redo|#ib_redo|ibtmp\d*|undo_?\d+|\.ibd\b|\.frm\b|mysql-error\.log|\bdata ?dir|data directory|data folder|[\\/]data[\\/]/i;

/** Failure signatures that point at the data folder on their own. */
const DATADIR_ERROR_RES: RegExp[] = [
  /\binnodb\b/i,
  /redo log/i,
  /ib_logfile|ibdata\d*|#innodb_redo/i,
  /install[-_]db/i,
  /--initialize/i,
  /must be writable/i,
  /\bMY-0(12960|10457|13236|12574|12592|12593|12681|12930)\b/,
  /data directory .*(unusable|has files|not writable)/i,
  /can't open and lock privilege tables/i,
];

/** Aria log failures (mirrors isAriaLogFailure in engine/services/mysql-aria-repair.ts). */
const ARIA_LOG_RE =
  /Aria recovery failed|Plugin 'Aria' registration as a STORAGE ENGINE failed|Plugin 'Aria' init function returned error|Aria engine: log data error|aria_log_control/i;

/**
 * The server's own program is broken: a file of the install is gone, a DLL doesn't load (the
 * Visual C++ runtime, 0xC0000135/0xC000007B), Windows blocks it or it is damaged. Its setup then
 * fails too ("install-db failed", a missing data folder), but a new data folder can't help.
 */
const BROKEN_PROGRAM_RE =
  /is missing from (?:the [^\n]*|its )install folder|can't be set up: |no setup program found|\.exe can't start \(|\.dll\b[^\n]*(?:missing|not found|could not be loaded)|DLL it needs could not be loaded|0xc0000135|0xc000007b|0xc0000142|\b3221225781\b|\b3221225595\b|vcruntime|msvcp\d|visual c\+\+|os error (?:193|216|225)\b/i;

/** Pure: does this error text say the server's program itself can't run? */
export function mysqlProgramIsBroken(text: string | undefined | null): boolean {
  return BROKEN_PROGRAM_RE.test(text ?? '');
}

const ERRNO_2_13_RE = /(?:errno|errcode|OS error(?: number)?|error number)[:\s]*(?:2|13)\b/i;

/** Pure: does this error text point at the MySQL data folder? */
export function mysqlErrorPointsAtDataDir(text: string | undefined | null): boolean {
  if (!text) return false;
  if (PORT_CONFLICT_RE.test(text)) return false;
  // A broken cmd.exe AutoRun breaks install-db on ANY folder — resetting the
  // data folder can't help (a reset only loses time);
  // the "Fix cmd AutoRun" action is the way out.
  if (/cmd\.exe's AutoRun is broken/.test(text)) return false;
  // A damaged Aria log (MariaDB after a hard stop) is NOT a data-folder problem:
  // the tables are fine and the engine moves only the aria_log files aside and
  // retries (services/mysql-aria-repair.ts). Offering a reset here would offer to
  // throw away every database. Vetoed even when the same log tail has InnoDB lines.
  if (ARIA_LOG_RE.test(text)) return false;
  if (mysqlProgramIsBroken(text)) return false;
  if (DATADIR_ERROR_RES.some((re) => re.test(text))) return true;
  return text.split(/\r?\n/).some((line) => ERRNO_2_13_RE.test(line) && DATADIR_FILE_RE.test(line));
}

/**
 * Pure: offer the data-folder reset after a failed repair? No port-conflict
 * (or unchecked-port: the server may be running) issue in the diagnosis AND
 * the error (or a diagnosis issue) points at the data folder.
 */
export function shouldOfferMysqlDataDirReset(
  diagnosis: Pick<ServiceDiagnosisInfo, 'issues'>,
  error: string | undefined,
): boolean {
  if (diagnosis.issues.some((i) => i.kind === 'port-conflict' || i.kind === 'port-unchecked')) return false;
  // No server binary (not installed, or its files are gone): a fresh data
  // folder can't help, and the reset check itself refuses with "not installed".
  if (diagnosis.issues.some((i) => i.kind === 'missing-binary')) return false;
  const text = [error ?? '', ...diagnosis.issues.map((i) => i.message)].join('\n');
  // Before the missing data folder: a server that can't run never made one.
  if (mysqlProgramIsBroken(text)) return false;
  if (diagnosis.issues.some((i) => i.kind === 'missing-datadir')) return true;
  return mysqlErrorPointsAtDataDir(text);
}

/**
 * Pure: what Diagnose & repair offers for a MySQL/MariaDB that still doesn't start. `program` is
 * the engine's own check of the server's files (mysql.freshRepairCheck), undefined when they work
 * or could not be checked.
 */
export function mysqlRepairOffer(
  program: { reinstall: boolean } | undefined,
  diagnosis: Pick<ServiceDiagnosisInfo, 'issues'>,
  error: string | undefined,
): 'reinstall' | 'reset' | null {
  if (program) return program.reinstall ? 'reinstall' : null;
  return shouldOfferMysqlDataDirReset(diagnosis, error) ? 'reset' : null;
}

/** Row-error key of an extra MySQL/MariaDB version's start failure (#105). */
export function mysqlVersionErrorKey(version: string): string {
  return `mysql@${version}`;
}

/** Does this error come from cmd.exe's AutoRun? (the engine's message names the registry key) */
export function mentionsCmdAutoRun(text: string | undefined | null): boolean {
  return /Command Processor\\AutoRun/.test(text ?? '');
}
