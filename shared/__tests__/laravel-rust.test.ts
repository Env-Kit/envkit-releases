import { describe, expect, it } from 'vitest';

import { stepStates } from '../laravel-setup';
import { rustCreateSteps, rustPrepareNeeded, rustPrepareSteps, type LaravelRustPreparePlan } from '../laravel-rust';

const plan = (o: Partial<LaravelRustPreparePlan> = {}): LaravelRustPreparePlan => ({
  root: 'D:\\Sites\\shop',
  rust: { found: true, version: '1.100.0' },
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

describe('Laravel for Rust steps', () => {
  it('a new app goes through every step, the first build before migrate', () => {
    const s = rustCreateSteps();
    expect(s.indexOf('build')).toBeLessThan(s.indexOf('migrate'));
    expect(s.indexOf('features')).toBeLessThan(s.indexOf('build'));
    expect(s.at(-1)).toBe('site');
    expect(s.slice(0, 2)).toEqual(['tools', 'rust']);
  });

  it('prepare runs only what the plan and the answers need', () => {
    expect(rustPrepareSteps(plan(), { setEnv: false, migrate: false })).toEqual(['tools', 'rust', 'build', 'site']);
    expect(
      rustPrepareSteps(plan({ npmInstall: true, envExists: false, database: { ...plan().database, exists: false } }), { setEnv: false, migrate: true }),
    ).toEqual(['tools', 'rust', 'npm', 'env', 'database', 'build', 'migrate', 'site']);
    // An existing .env changes only with consent.
    const changes = plan({ envChanges: [{ key: 'DATABASE_URL', current: 'postgres://postgres@127.0.0.1/laravel', value: 'postgres://postgres@127.0.0.1:5432/shop' }] });
    expect(rustPrepareSteps(changes, { setEnv: false, migrate: false })).not.toContain('env');
    expect(rustPrepareSteps(changes, { setEnv: true, migrate: false })).toContain('env');
  });

  it('the Overview card shows only while something is missing', () => {
    expect(rustPrepareNeeded(plan())).toBe(false);
    expect(rustPrepareNeeded(plan({ built: false }))).toBe(true);
    expect(rustPrepareNeeded(plan({ devServer: false }))).toBe(true);
    expect(rustPrepareNeeded(plan({ rust: { found: false, version: null } }))).toBe(true);
  });

  it('lines of a step outside the checklist keep the active one', () => {
    const steps = ['rust', 'build', 'site'];
    const lines = ['[step:rust] Rust 1.100.0', '[step:build] Compiling serde v1', '[step:cli] the CLI did not install'];
    expect(stepStates(steps, lines, 'running')).toEqual({ rust: 'done', build: 'active', site: 'pending' });
  });
});
