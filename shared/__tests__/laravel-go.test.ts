import { describe, expect, it } from 'vitest';

import { stepStates } from '../laravel-setup';
import { prepareButton } from '../laravel-rust';
import en from '../../ui/src/lib/locales/en';
import { goCreateSteps, goPrepareNeeded, goPrepareSteps, type LaravelGoPreparePlan } from '../laravel-go';

const plan = (o: Partial<LaravelGoPreparePlan> = {}): LaravelGoPreparePlan => ({
  root: 'D:\\Sites\\shop',
  go: { found: true, version: '1.27.1' },
  cli: true,
  npmInstall: false,
  envExists: true,
  envExampleExists: true,
  envChanges: [],
  keyGenerate: false,
  database: { kind: 'pgsql', name: 'shop', service: 'postgres', installed: true, running: true, exists: true },
  built: true,
  devServer: true,
  port: 3001,
  ...o,
});

describe('Laravel for Go steps', () => {
  it('a new app goes through every step in the engine order, no build tools step', () => {
    const s = goCreateSteps();
    expect(s).toEqual(['go', 'node', 'git', 'cli', 'database', 'create', 'features', 'modules', 'env', 'build', 'migrate', 'site']);
    expect(s).not.toContain('tools');
    expect(s.indexOf('modules')).toBeLessThan(s.indexOf('build'));
    expect(s.indexOf('build')).toBeLessThan(s.indexOf('migrate'));
  });

  it('prepare runs only what the plan and the answers need', () => {
    expect(goPrepareSteps(plan(), { setEnv: false, migrate: false })).toEqual(['go', 'build', 'site']);
    expect(
      goPrepareSteps(plan({ npmInstall: true, envExists: false, database: { ...plan().database, exists: false } }), { setEnv: false, migrate: true }),
    ).toEqual(['go', 'npm', 'env', 'database', 'build', 'migrate', 'site']);
    const changes = plan({ envChanges: [{ key: 'DATABASE_URL', current: 'postgres://postgres@127.0.0.1/laravel', value: 'postgres://postgres@127.0.0.1:5432/shop' }] });
    expect(goPrepareSteps(changes, { setEnv: false, migrate: false })).not.toContain('env');
    expect(goPrepareSteps(changes, { setEnv: true, migrate: false })).toContain('env');
    // SQLite: no database server step.
    expect(goPrepareSteps(plan({ database: { ...plan().database, kind: 'sqlite', service: null, exists: null } }), { setEnv: false, migrate: true })).toEqual([
      'go',
      'build',
      'migrate',
      'site',
    ]);
  });

  it('the Overview card asks for Prepare only while something is missing', () => {
    expect(goPrepareNeeded(plan())).toBe(false);
    expect(goPrepareNeeded(plan({ built: false }))).toBe(true);
    expect(goPrepareNeeded(plan({ devServer: false }))).toBe(true);
    expect(goPrepareNeeded(plan({ go: { found: false, version: null } }))).toBe(true);
    expect(goPrepareNeeded(plan({ database: { ...plan().database, exists: false } }))).toBe(true);
  });

  it('a skipped modules step does not stall the checklist', () => {
    const steps = goCreateSteps();
    const lines = ['[step:go] Go 1.27.1', '[step:create] laravel new shop --go', '[step:features] pgsql kept', '[step:env] .env', '[step:build] go build'];
    const s = stepStates(steps, lines, 'running');
    expect(s.build).toBe('active');
    expect(s.env).toBe('done');
  });
});

// The Laravel (Go) card said "Prepare" also for a site that is prepared and loads, which confused.
describe('the Prepare button', () => {
  const text = (p: LaravelGoPreparePlan) => {
    const [ns, key] = prepareButton(goPrepareNeeded(p)).label.split('.');
    return (en as unknown as { translation: Record<string, Record<string, string>> }).translation[ns][key];
  };

  it('says "Prepare" only while the app still needs it', () => {
    expect(text(plan({ built: false }))).toBe('Prepare');
    expect(text(plan({ devServer: false }))).toBe('Prepare');
    expect(text(plan())).toBe('Prepare again');
  });
});
