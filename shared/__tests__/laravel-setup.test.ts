import { describe, expect, it } from 'vitest';

import { createSteps, isNotLaravelPlan, parseStepLine, prepareSteps, stepStates, type LaravelPreparePlan } from '../laravel-setup';

const plan = (over: Partial<LaravelPreparePlan> = {}): LaravelPreparePlan => ({
  appDir: '/p',
  docRoot: '/p/public',
  composerInstall: false,
  envExists: true,
  envExampleExists: true,
  envChanges: [],
  keyGenerate: false,
  database: { connection: 'sqlite', name: null, service: null, installed: null, running: false, exists: null },
  storageLink: false,
  php: { constraint: null, current: '8.4.12', suggested: '8.4.12' },
  ...over,
});

describe('laravel setup steps', () => {
  it('tells a not-Laravel plan from a real one', () => {
    expect(isNotLaravelPlan({ laravel: false })).toBe(true);
    expect(isNotLaravelPlan({ laravel: true } as LaravelPreparePlan)).toBe(false);
    // Plans from a daemon before the `laravel` field are real plans.
    expect(isNotLaravelPlan({} as LaravelPreparePlan)).toBe(false);
  });

  it('parses step lines', () => {
    expect(parseStepLine('[step:migrate] php artisan migrate…')).toEqual({ step: 'migrate', text: 'php artisan migrate…' });
    expect(parseStepLine('Done')).toEqual({ step: null, text: 'Done' });
  });

  it('lists the create steps, Node only for a starter kit', () => {
    expect(createSteps({})).not.toContain('node');
    expect(createSteps({ starterKit: true })).toContain('node');
    expect(createSteps({}).at(-1)).toBe('site');
  });

  it('lists only the prepare steps that will run', () => {
    expect(prepareSteps(plan(), { setEnv: false, migrate: false })).toEqual([]);
    const all = plan({
      composerInstall: true,
      envExists: false,
      keyGenerate: true,
      storageLink: true,
      database: { connection: 'mysql', name: 'shop', service: 'mariadb', installed: true, running: true, exists: false },
    });
    expect(prepareSteps(all, { setEnv: false, migrate: true })).toEqual(['install', 'env', 'key', 'database', 'migrate', 'storage']);
    const changes = plan({ envChanges: [{ key: 'APP_URL', current: 'http://localhost', value: 'https://shop.test' }] });
    expect(prepareSteps(changes, { setEnv: false, migrate: false })).toEqual([]);
    expect(prepareSteps(changes, { setEnv: true, migrate: false })).toEqual(['env']);
  });

  it('derives each step state from the lines', () => {
    const steps = createSteps({});
    const lines = ['[step:php] PHP 8.4.12', '[step:composer] Composer ready', '[step:create] composer create-project…'];
    const s = stepStates(steps, lines, 'running');
    expect([s.php, s.composer, s.database, s.create, s.env]).toEqual(['done', 'done', 'done', 'active', 'pending']);
    expect(stepStates(steps, lines, 'failed').create).toBe('failed');
    expect(Object.values(stepStates(steps, lines, 'done')).every((x) => x === 'done')).toBe(true);
    expect(stepStates(steps, [], 'failed').php).toBe('failed');
  });
});
