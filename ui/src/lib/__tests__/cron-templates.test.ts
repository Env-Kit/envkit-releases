import { describe, expect, it } from 'vitest';
import {
  cronSiteKind,
  cronSiteOptions,
  cronTemplatesFor,
  isLaravelSchedulerCommand,
  isOverwritingBackup,
  runnableCronScripts,
  scriptForCommand,
  templateDraft,
  withSnapshotCommand,
} from '../cron-templates';

const keys = (kind: Parameters<typeof cronTemplatesFor>[0]) => cronTemplatesFor(kind).map((t) => t.key);

describe('cron site kind', () => {
  it('tells Laravel, NestJS, other Node and the rest apart', () => {
    expect(cronSiteKind({ framework: 'laravel' })).toBe('laravel');
    expect(cronSiteKind({ framework: 'node', nodeStack: { id: 'nestjs' } })).toBe('nestjs');
    expect(cronSiteKind({ framework: 'node' })).toBe('node');
    expect(cronSiteKind({ framework: 'nextjs' })).toBe('node');
    expect(cronSiteKind({ framework: 'wordpress' })).toBe('other');
    expect(cronSiteKind(undefined)).toBeNull();
  });
});

describe('cron templates', () => {
  it('keeps the global page on the generic templates', () => {
    expect(keys(null)).toEqual(['scheduler', 'queueRestart', 'backup']);
  });

  it('offers artisan templates only on a Laravel site, minus schedule:run (the Scheduler toggle does that)', () => {
    expect(keys('laravel')).toEqual(['queueRestart', 'backup']);
    expect(keys('other')).toEqual(['backup']);
  });

  it('offers the package.json script runner on Node sites and the Nest command on NestJS', () => {
    expect(keys('node')).toEqual(['packageScript', 'backup']);
    expect(keys('nestjs')).toEqual(['packageScript', 'nestCommand', 'backup']);
  });

  it('never prefills a Nest command that a shell would read as a redirect', () => {
    const nest = cronTemplatesFor('nestjs').find((t) => t.key === 'nestCommand');
    expect(nest?.command).toMatch(/^node dist\/\S+\.js \w+$/);
  });
});

describe('backup template', () => {
  it('the backup template writes no file into the project', () => {
    for (const kind of [null, 'laravel', 'other'] as const) {
      const backup = cronTemplatesFor(kind).find((t) => t.key === 'backup');
      expect(backup?.command).toBe('envkit snapshot mysql --keep 14');
    }
  });

  it('is linked to no site, also on a site page: a sleeping site would skip every database', () => {
    const on = (kind: 'laravel' | 'nestjs', key: string) => cronTemplatesFor(kind).find((t) => t.key === key)!;
    expect(templateDraft(on('laravel', 'backup'), 'shop')).toEqual({ schedule: '0 2 * * *', command: 'envkit snapshot mysql --keep 14', site: '' });
    expect(templateDraft(on('laravel', 'queueRestart'), 'shop').site).toBe('shop');
    expect(templateDraft(on('nestjs', 'packageScript'), 'shop', 'npm run sync')).toMatchObject({ command: 'npm run sync', site: 'shop' });
    const old = { id: 'j1', name: 'Backup', schedule: '0 3 * * *', command: 'mysqldump -u root --all-databases > backup.sql', cwd: 'C:/www/shop', site: 'shop', enabled: true };
    expect(withSnapshotCommand(old)).toEqual({ ...old, command: 'envkit snapshot mysql --keep 14', site: null });
  });

  it('offers the new command only for a job that still has the old template as it was', () => {
    expect(isOverwritingBackup(' mysqldump -u root --all-databases > backup.sql ')).toBe(true);
    expect(isOverwritingBackup('mysqldump -u root --all-databases > /backups/all.sql')).toBe(false);
    expect(isOverwritingBackup('envkit snapshot mysql --keep 14')).toBe(false);
  });
});

describe('Laravel scheduler duplicate', () => {
  it('spots schedule:run however artisan is invoked', () => {
    expect(isLaravelSchedulerCommand('php artisan schedule:run')).toBe(true);
    expect(isLaravelSchedulerCommand('cd /p/shop && php83 artisan  schedule:run >> /dev/null 2>&1')).toBe(true);
    expect(isLaravelSchedulerCommand('php artisan schedule:list')).toBe(false);
    expect(isLaravelSchedulerCommand('php artisan queue:restart')).toBe(false);
  });
});

describe('cron script picker', () => {
  const scripts = [
    { name: 'build', command: 'nest build', runnable: true, runCommand: 'pnpm run build' },
    { name: 'report:daily', command: 'node dist/cli.js report', runnable: true, runCommand: 'pnpm run report:daily' },
    { name: 'x & y', command: 'echo', runnable: false, runCommand: null },
  ];

  it('lists only runnable scripts', () => {
    expect(runnableCronScripts(scripts).map((s) => s.name)).toEqual(['build', 'report:daily']);
  });

  it('maps a job command back to its script', () => {
    expect(scriptForCommand(scripts, ' pnpm run report:daily ')).toBe('report:daily');
    expect(scriptForCommand(scripts, 'npm run build')).toBe('');
  });
});

describe('cronSiteOptions', () => {
  const sites = [
    { name: 'mailtest', hostname: 'mail.test', framework: 'laravel', root: 'C:/p/mailtest' },
    { name: 'api', hostname: 'api.test', framework: 'proxy', root: '' },
  ];
  it('shows the address and leaves out a proxy, which has no folder to run in', () => {
    expect(cronSiteOptions(sites, '')).toEqual([{ value: 'mailtest', label: 'mailtest', hint: 'mail.test · C:/p/mailtest' }]);
  });
  it('keeps the proxy an older job is linked to', () => {
    expect(cronSiteOptions(sites, 'api').map((o) => o.value)).toEqual(['mailtest', 'api']);
  });
});
