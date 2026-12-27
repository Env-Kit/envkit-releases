import { NODE_FRAMEWORKS } from './framework';

/** What kind of project a cron job's site is, as far as templates care. */
export type CronSiteKind = 'laravel' | 'nestjs' | 'node' | 'other';

export function cronSiteKind(
  site: { framework: string; nodeStack?: { id: string } } | null | undefined,
): CronSiteKind | null {
  if (!site) return null;
  if (site.framework === 'laravel') return 'laravel';
  if (site.framework === 'node' && site.nodeStack?.id === 'nestjs') return 'nestjs';
  if (NODE_FRAMEWORKS.has(site.framework)) return 'node';
  return 'other';
}

/**
 * The sites a job can belong to, each with its address (the name alone is internal). A proxy has no
 * folder to run in, so it is offered only while the job is already linked to it.
 */
export function cronSiteOptions(
  sites: readonly { name: string; hostname: string; framework: string; root: string }[],
  current: string,
): { value: string; label: string; hint: string }[] {
  return sites
    .filter((s) => s.framework !== 'proxy' || s.name === current)
    .map((s) => ({ value: s.name, label: s.name, hint: [s.hostname, s.root].filter(Boolean).join(' · ') }));
}

/** Is this a site whose package.json scripts a job can run? */
export const isNodeCronKind = (kind: CronSiteKind | null): boolean => kind === 'node' || kind === 'nestjs';

export type CronTemplateKey = 'scheduler' | 'queueRestart' | 'packageScript' | 'nestCommand' | 'backup';

/** One-click starting point (the form opens prefilled; nothing is saved until Save). */
export interface CronTemplate {
  key: CronTemplateKey;
  schedule: string;
  /** Prefilled command. `packageScript` fills it from the project's scripts. */
  command: string;
  /** Kinds this template is offered for on a site's page. */
  kinds: readonly CronSiteKind[];
  /** Offered on the global Cron page (no site context yet). */
  global: boolean;
}

/**
 * A NestJS standalone script: `NestFactory.createApplicationContext(AppModule)`
 * in e.g. `src/cli.ts`, built to `dist/cli.js`, taking the task as an argument.
 */
export const NEST_COMMAND = 'node dist/cli.js cleanup';

/** Snapshots every MySQL/MariaDB database, and deletes this job's copies older than the last 14. */
export const SNAPSHOT_COMMAND = 'envkit snapshot mysql --keep 14';

/** The backup template before 1.0.16: each run writes over the one before, in the project's folder. */
export const isOverwritingBackup = (command: string): boolean => command.trim() === 'mysqldump -u root --all-databases > backup.sql';

export const CRON_TEMPLATES: readonly CronTemplate[] = [
  // Not offered on a Laravel site's page: the site's Scheduler toggle runs
  // schedule:run already, and a cron job too would run every task twice.
  { key: 'scheduler', schedule: '* * * * *', command: 'php artisan schedule:run', kinds: [], global: true },
  { key: 'queueRestart', schedule: '0 * * * *', command: 'php artisan queue:restart', kinds: ['laravel'], global: true },
  { key: 'packageScript', schedule: '0 * * * *', command: '', kinds: ['node', 'nestjs'], global: false },
  { key: 'nestCommand', schedule: '0 * * * *', command: NEST_COMMAND, kinds: ['nestjs'], global: false },
  {
    key: 'backup',
    schedule: '0 2 * * *',
    command: SNAPSHOT_COMMAND,
    kinds: ['laravel', 'nestjs', 'node', 'other'],
    global: true,
  },
];

/**
 * The templates to offer: on the global page (`kind` null) the generic ones;
 * on a site's page the ones that fit that site — artisan for Laravel, the
 * package.json script runner for Node sites, plus the Nest one for NestJS.
 */
export function cronTemplatesFor(kind: CronSiteKind | null): CronTemplate[] {
  return CRON_TEMPLATES.filter((tpl) => (kind === null ? tpl.global : tpl.kinds.includes(kind)));
}

/**
 * What a template fills the form with. A snapshot job is of every site's databases, so it is
 * linked to no site, also when it is made on a site's page: a linked job is skipped while its
 * site sleeps, and at night that would be no copy of any database.
 */
export function templateDraft(tpl: CronTemplate, site: string, script = ''): { schedule: string; command: string; site: string } {
  return {
    schedule: tpl.schedule,
    command: tpl.key === 'packageScript' ? script : tpl.command,
    site: tpl.key === 'backup' ? '' : site,
  };
}

/** The old backup template's job with the command that keeps copies, linked to no site either. */
export function withSnapshotCommand<T extends { command: string; site?: string | null }>(job: T): Omit<T, 'site'> & { site: null } {
  return { ...job, command: SNAPSHOT_COMMAND, site: null };
}

export interface CronScriptEntry {
  name: string;
  command: string;
  runnable: boolean;
  runCommand: string | null;
}

/** A Laravel job that duplicates the site's own Scheduler toggle. */
export function isLaravelSchedulerCommand(command: string): boolean {
  return /\bartisan\s+schedule:run\b/.test(command);
}

/** The scripts a job can run (named safely, with a resolved command line). */
export function runnableCronScripts(scripts: readonly CronScriptEntry[]): (CronScriptEntry & { runCommand: string })[] {
  return scripts.filter((s): s is CronScriptEntry & { runCommand: string } => s.runnable && !!s.runCommand);
}

/** The script a job's command runs, if it is exactly one of them. */
export function scriptForCommand(scripts: readonly CronScriptEntry[], command: string): string {
  const cmd = command.trim();
  return runnableCronScripts(scripts).find((s) => s.runCommand === cmd)?.name ?? '';
}
