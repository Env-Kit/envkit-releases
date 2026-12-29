/**
 * Errors about the user's OWN machine, not an EnvKit bug: cmd.exe's AutoRun,
 * a port held by a program that isn't EnvKit's, permissions, a full disk, the
 * network being offline. The error toast shows these WITHOUT "Our team has been
 * notified…" — that line promises a fix from us, which is wrong (and, for the
 * BENIGN_RE-filtered ones, untrue) when the cause is on the machine and the
 * message already names the fix.
 *
 * This only decides the toast's reassurance line. What reaches telemetry is
 * still decided by main/error-reporter.ts (BENIGN_RE / UserFacingError): e.g. a
 * start failure carrying a `[diag]` line keeps being reported so its root
 * cause can be found, it just doesn't tell the user "we'll fix it".
 */
import { LAN_ACCESS_REFUSAL_PATTERNS } from './lan-access';
import { SLEEP_REFUSAL_PATTERNS } from './site-sleep-rules';

export const ENVIRONMENT_ERROR_PATTERNS: readonly string[] = [
  // cmd-autorun.ts autoRunBlockMessage (both the init and the start variant).
  "because cmd\\.exe's AutoRun is broken",
  'Command Processor\\\\AutoRun',
  // Engine diagnostics (mysql-diag.ts / process.ts): a failure explained by
  // facts about the machine (file attributes, AutoRun, ComSpec, …).
  '\\[diag\\]',
  // process.ts foreignListenerMessage: a port held by another program.
  'is in use by [^\\n]* which is not part of ',
  // supervisor.rs port_held_reason / system_holder_reason: the same, program unseen or Windows.
  'port \\d+ is in use by (?:another program|Windows itself)\\b',
  // A server's own words for it: Node, Go (Caddy, Mailpit, …) and nginx/Apache on Windows.
  '\\bEADDRINUSE\\b',
  'address already in use',
  'Only one usage of each socket address',
  'port \\d+ is still held by ',
  'Port \\d+ is already in use',
  // pid_file.rs repair_kill_targets: Diagnose & repair won't stop another program on the port.
  "is not one of EnvKit's programs, so EnvKit won't stop it",
  'another program is (?:probably using it|connected to it)',
  // Permissions / locked files / full disk.
  '\\bE(?:ACCES|PERM)\\b',
  'Access is denied',
  'permission denied',
  'operation not permitted',
  '\\bENOSPC\\b',
  'no space left on device',
  // git has no name/email yet (BENIGN_RE filters it); the toast names the commands.
  '\\b(?:Author|Committer) identity unknown\\b',
  // Offline / network (BENIGN_RE filters these from telemetry).
  'net::ERR_',
  '\\bENOTFOUND\\b',
  '\\bETIMEDOUT\\b',
  '\\bEAI_AGAIN\\b',
  '\\bECONNREFUSED\\b',
  '\\bECONNRESET\\b',
  '\\bENETUNREACH\\b',
  '\\bEHOSTUNREACH\\b',
  'getaddrinfo',
  // A site process whose command finished by itself (services/process.ts
  // cleanExitMessage): the user's command, already explained; BENIGN_RE skips it too.
  'A site process has to keep running',
  'A dev server has to keep running',
  // dev-server.ts / prod-serve.ts: the project's package.json lacks the script to run.
  'package\\.json has no "[^"]+" script',
  // services/process.ts devScriptMissingToolMessage: a tool the project's script needs.
  "which isn't installed in this project",
  // engine/ai-agent.ts: no agent installed, or the agent itself failed (not
  // logged in, timed out) — fixed on the AI page or in the agent (shared/ai-agent.ts).
  'No AI agent is connected',
  '\\b(?:Claude Code|Codex|OpenCode) could not answer\\b',
];

const ENVIRONMENT_ERROR_RE = new RegExp(ENVIRONMENT_ERROR_PATTERNS.join('|'), 'i');
const SLEEP_REFUSAL_RE = new RegExp(SLEEP_REFUSAL_PATTERNS.join('|'));
const LAN_ACCESS_REFUSAL_RE = new RegExp(LAN_ACCESS_REFUSAL_PATTERNS.join('|'));
/**
 * Settings → Save TLD refused a public TLD (hosts_file.rs: `".com" can't be the site TLD: …`).
 * It is the user's input, the message names the fix, and error telemetry filters it
 * (error_report.rs), so "our team has been notified" would be untrue (envkit-releases#256).
 */
const TLD_REFUSAL_RE = /"\.[^"\n]+" can't be the site TLD: /;
/**
 * Site → Run refused the dev server port (engine.rs `dev_port_out_of_range`, `dev_port_problem`):
 * also the user's input, and filtered from telemetry the same way.
 */
const DEV_PORT_REFUSAL_RE = /Port \d+ is outside the range for a dev server\. |port \d+ can't be used for a dev server /;
/**
 * Settings → Ports refused one port for a web server's HTTP and HTTPS (web_server.rs
 * `same_http_https_port`): the user's input again, and filtered from telemetry the same way.
 */
const SAME_WEB_PORT_REFUSAL_RE = /(Nginx|Apache|Caddy|FrankenPHP) HTTP port \d+ is also \1 HTTPS's port\. /;

/**
 * Settings → Ports or MySQL's Settings tab refused a port another EnvKit service has (engine.rs
 * `ports_set`, `save_mysql_settings`): the user's input again, and filtered from telemetry the same way.
 */
const OWN_PORT_REFUSAL_RE = / port \d+ is also [^\n:]+'s port\. Pick another port for [^\n:]+\./;

/** True for an environment problem (see the module comment), bare or wrapped by Electron's IPC prefix. */
export function isEnvironmentError(message: string): boolean {
  return ENVIRONMENT_ERROR_RE.test(message);
}

/**
 * Whether an error toast may say "Our team has been notified": false for an
 * environment problem and for the expected Site Sleep refusals.
 */
/**
 * A site process or dev server whose command finished by itself (exit 0, `cleanExitMessage` in services/process.ts):
 * the command did its job, it just isn't a long-running one. Shown as a notice, not a red error.
 */
export function isCleanExitNotice(message: string): boolean {
  return message.includes('A site process has to keep running') || message.includes('A dev server has to keep running');
}

/**
 * Another program holds the port (supervisor.rs port_held_reason "… is in use by pid N (exe),
 * which is not part of EnvKit", pid_file.rs repair_kill_targets): the user's own program, and
 * the message names the fix.
 */
const FOREIGN_PORT_HOLDER_RE = /is in use by [^\n]* which is not part of EnvKit|is not one of EnvKit's programs, so EnvKit won't stop it/;

/**
 * Expected outcomes the engine returns as errors but that are not failures: an instruction
 * (Start FTP before any user exists; start a web server that isn't the selected one) is an info notice; a database kept on purpose on delete
 * (another site uses it, or it is on the user's own MySQL) and a port another program holds
 * are warnings. None is reported.
 */
export function calmNoticeTone(message: string): 'info' | 'warn' | null {
  if (/Add an FTP user first: Services → FTP → (?:Settings → )?Users\./.test(message)) return 'info';
  // Start on a web server that isn't the selected one (engine.rs inactive_web_server).
  if (/ was not started: [^\n]* is the selected web server\./.test(message)) return 'info';
  if (/was not dropped: [^\n]*so it was kept\./.test(message)) return 'warn';
  if (FOREIGN_PORT_HOLDER_RE.test(message)) return 'warn';
  return null;
}

export function errorToastIsReported(message: string): boolean {
  return (
    !isEnvironmentError(message) &&
    !SLEEP_REFUSAL_RE.test(message) &&
    !LAN_ACCESS_REFUSAL_RE.test(message) &&
    !TLD_REFUSAL_RE.test(message) &&
    !DEV_PORT_REFUSAL_RE.test(message) &&
    !SAME_WEB_PORT_REFUSAL_RE.test(message) &&
    !OWN_PORT_REFUSAL_RE.test(message)
  );
}
