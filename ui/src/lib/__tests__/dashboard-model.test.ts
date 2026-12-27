import { describe, expect, it } from 'vitest';
import {
  buildServiceRows,
  countBy,
  isInactiveWebServer,
  machineRuntimes,
  runtimeLanes,
  siteRuntime,
  pickHomeSites,
  serviceState,
  sortServiceRows,
  stackHealth,
  type HealthInput,
  type ServiceRowInput,
} from '../dashboard-model';

describe('serviceState', () => {
  const base = { runtimeState: 'stopped', starting: false, rowError: false };

  it('reports starting over everything else', () => {
    expect(serviceState({ ...base, runtimeState: 'running', starting: true, rowError: true })).toBe('starting');
  });

  it('treats a running service as running even with a stale start error', () => {
    expect(serviceState({ ...base, runtimeState: 'running', rowError: true })).toBe('running');
  });

  it('marks a captured start error or an engine error state as failed', () => {
    expect(serviceState({ ...base, rowError: true })).toBe('error');
    expect(serviceState({ ...base, runtimeState: 'error' })).toBe('error');
  });

  it('maps not_configured and unknown states', () => {
    expect(serviceState({ ...base, runtimeState: 'not_configured' })).toBe('notSetUp');
    expect(serviceState({ ...base, runtimeState: undefined })).toBe('stopped');
  });
});

describe('stackHealth', () => {
  const healthy: HealthInput = {
    failing: [],
    web: { name: 'Nginx', state: 'running' },
    php: { state: 'running' },
    running: 4,
    installed: 4,
  };

  it('names failing services before anything else', () => {
    const h = stackHealth({ ...healthy, failing: ['MySQL', 'Redis'], installed: 0 });
    expect(h).toEqual({ tone: 'error', key: 'attention', params: { names: 'MySQL, Redis' } });
  });

  it('says a runtime is ready instead of "nothing installed" when only runtimes are there', () => {
    const none = { ...healthy, installed: 0, running: 0, web: undefined };
    expect(stackHealth({ ...none, runtimes: ['Rust', 'Go'] })).toEqual({
      tone: 'idle',
      key: 'runtimesOnly',
      params: { names: 'Rust, Go' },
    });
    expect(stackHealth({ ...none, runtimes: [] }).key).toBe('nothingInstalled');
    expect(stackHealth({ ...healthy, runtimes: ['Rust'] }).key).not.toBe('runtimesOnly');
  });

  it('walks the precedence: nothing installed > no web server > stopped > web down > php down', () => {
    expect(stackHealth({ ...healthy, installed: 0, running: 0, web: undefined }).key).toBe('nothingInstalled');
    expect(stackHealth({ ...healthy, web: undefined }).key).toBe('noWebServer');
    expect(stackHealth({ ...healthy, running: 0, web: { name: 'Nginx', state: 'stopped' } }).key).toBe('stopped');
    expect(stackHealth({ ...healthy, running: 3, web: { name: 'Caddy', state: 'stopped' } })).toEqual({
      tone: 'warn',
      key: 'webStopped',
      params: { name: 'Caddy' },
    });
    expect(stackHealth({ ...healthy, running: 3, php: { state: 'stopped' } }).key).toBe('phpStopped');
  });

  it('reports all vs some running once the request path is up', () => {
    expect(stackHealth(healthy).key).toBe('allRunning');
    expect(stackHealth({ ...healthy, running: 3 })).toEqual({
      tone: 'ok',
      key: 'someRunning',
      params: { running: 3, installed: 4 },
    });
  });

  it('does not require a PHP stage (FrankenPHP serves PHP in-process)', () => {
    expect(stackHealth({ ...healthy, php: undefined, running: 3, installed: 3 }).key).toBe('allRunning');
  });
});

describe('sortServiceRows', () => {
  it('puts failures first, then starting, then running, keeping catalog order inside each bucket', () => {
    const rows = [
      { id: 'nginx', state: 'running' as const },
      { id: 'php', state: 'stopped' as const },
      { id: 'mysql', state: 'error' as const },
      { id: 'redis', state: 'running' as const },
      { id: 'mailpit', state: 'starting' as const },
    ];
    expect(sortServiceRows(rows).map((r) => r.id)).toEqual(['mysql', 'mailpit', 'nginx', 'redis', 'php']);
  });
});

describe('pickHomeSites', () => {
  const s = (name: string, favorite = false, enabled?: boolean) => ({ name, favorite, enabled });

  it('lists favorites first, then the rest in incoming order, disabled last, capped', () => {
    const out = pickHomeSites([s('a'), s('b', false, false), s('c', true), s('d'), s('e', true)], 4);
    expect(out.shown.map((x) => x.name)).toEqual(['c', 'e', 'a', 'd']);
    expect(out.total).toBe(5);
  });

  it('puts the sites worked on last after the favorites', () => {
    const out = pickHomeSites([s('a'), s('b'), s('c', true), s('d')], 3, ['d', 'gone', 'b']);
    expect(out.shown.map((x) => x.name)).toEqual(['c', 'd', 'b']);
  });

  it('handles a missing list', () => {
    expect(pickHomeSites(undefined, 6)).toEqual({ shown: [], total: 0 });
  });
});

describe('buildServiceRows', () => {
  const input = (id: string, over: Partial<ServiceRowInput> = {}): ServiceRowInput => ({
    id,
    runtime: id,
    installed: true,
    isWebServer: false,
    logoId: id,
    name: id,
    runtimeState: 'running',
    port: null,
    ...over,
  });
  const ctx = { webId: 'nginx', starting: new Set<string>(), rowErrors: new Map<string, string>() };

  it('counts only the selected web server, so a second installed server never reads as stopped', () => {
    const { rows, available } = buildServiceRows(
      [
        input('nginx', { isWebServer: true }),
        input('caddy', { isWebServer: true, runtimeState: 'stopped' }),
        input('php'),
        input('mongodb', { installed: false }),
      ],
      ctx,
    );
    expect(rows.map((r) => r.id)).toEqual(['nginx', 'php']);
    expect(available).toBe(1);
    const health = stackHealth({
      failing: [],
      web: { name: 'Nginx', state: 'running' },
      php: { state: 'running' },
      running: rows.filter((r) => r.state === 'running').length,
      installed: rows.length,
    });
    expect(health.key).toBe('allRunning');
  });

  it('drops a stopped MinIO after "Switch to SILO" (its Start only threw), and only then', () => {
    // "Error occurred in handler for 'envkit:service:start':
    // Error: MinIO is switched to SILO (SILO runs on its ports and data). Use "Switch back to MinIO" on the SILO page first."
    const inputs = [input('minio', { runtimeState: 'stopped' }), input('silo')];
    const switched = buildServiceRows(inputs, { ...ctx, replacesMinio: true });
    expect(switched.rows.map((r) => r.id)).toEqual(['silo']);
    expect(switched.available).toBe(0);
    // Never switched (or no SILO at all): MinIO's row is exactly as before.
    expect(buildServiceRows(inputs, ctx).rows.map((r) => [r.id, r.state])).toEqual([
      ['minio', 'stopped'],
      ['silo', 'running'],
    ]);
    expect(buildServiceRows(inputs, { ...ctx, replacesMinio: false }).rows.map((r) => r.id)).toEqual(['minio', 'silo']);
  });

  it('carries the failure reason: a captured start error wins over the engine message', () => {
    const { rows } = buildServiceRows(
      [
        input('mysql', { runtimeState: 'error', message: 'engine says no' }),
        input('redis', { runtimeState: 'error', message: 'port busy' }),
        input('postgres', { runtimeState: 'stopped', message: 'ignored' }),
      ],
      { ...ctx, rowErrors: new Map([['mysql', 'mysqld exited 1']]) },
    );
    expect(rows.map((r) => [r.id, r.state, r.reason, r.dismissible])).toEqual([
      ['mysql', 'error', 'mysqld exited 1', true],
      ['redis', 'error', 'port busy', false],
      ['postgres', 'stopped', undefined, false],
    ]);
  });
});

describe('siteRuntime', () => {
  it('maps frameworks to the runtime behind the web server', () => {
    expect(siteRuntime({ framework: 'proxy' })).toBe('proxy');
    expect(siteRuntime({ framework: 'django' })).toBe('python');
    expect(siteRuntime({ framework: 'laravel' })).toBe('php');
    expect(siteRuntime({ framework: 'nextjs' })).toBe('node');
    expect(siteRuntime({ framework: 'generic' })).toBe('static');
  });

  it('keeps a PHP app with a dev server on PHP', () => {
    expect(siteRuntime({ framework: 'laravel', dev_server: { enabled: true } })).toBe('php');
    expect(siteRuntime({ framework: 'generic', php_version: '8.3.0' })).toBe('php');
  });

  it('reads a generic folder by its detected stack', () => {
    expect(siteRuntime({ framework: 'generic', stack: { id: 'codeigniter' } })).toBe('php');
    expect(siteRuntime({ framework: 'generic', stack: { id: 'static' } })).toBe('static');
    expect(siteRuntime({ framework: 'generic', dev_server: { enabled: true } })).toBe('node');
  });

  it('puts a linked Laravel for Rust / Go app with its dev server, not under static files', () => {
    // "I created a Laravel Rust application and linked it on
    // EnvKit, it is listed under static files on the dashboard and says cannot be found on the
    // .test domain but works fine with localhost:8000."
    expect(siteRuntime({ framework: 'laravel-rust' })).toBe('node');
    expect(siteRuntime({ framework: 'laravel-go' })).toBe('node');
    expect(siteRuntime({ framework: 'laravel-rust', dev_server: { enabled: true } })).toBe('node');
  });
});

describe('runtimeLanes', () => {
  const sites = [
    { framework: 'nextjs', asleep: true },
    { framework: 'laravel' },
    { framework: 'laravel', asleep: true },
    { framework: 'proxy' },
  ];

  it('orders lanes and counts sleeping sites', () => {
    const lanes = runtimeLanes(sites, { phpInstalled: false });
    expect(lanes.map((l) => [l.kind, l.sites.length, l.asleep])).toEqual([
      ['php', 2, 1],
      ['node', 1, 1],
      ['proxy', 1, 0],
    ]);
  });

  it('shows an empty PHP lane only when PHP is installed', () => {
    expect(runtimeLanes([{ framework: 'nextjs' }], { phpInstalled: true }).map((l) => l.kind)).toEqual(['php', 'node']);
    expect(runtimeLanes([{ framework: 'nextjs' }], { phpInstalled: false }).map((l) => l.kind)).toEqual(['node']);
    expect(runtimeLanes(undefined, { phpInstalled: false })).toEqual([]);
  });
});

describe('countBy', () => {
  it('counts per key, most used first, stable on ties', () => {
    expect(countBy(['a', 'b', 'b', 'c'], (x) => x).map((g) => [g.key, g.count])).toEqual([
      ['b', 2],
      ['a', 1],
      ['c', 1],
    ]);
  });
});

describe('machineRuntimes', () => {
  it('counts the nvm-managed Node the Services card shows as Ready (#146)', () => {
    expect(
      machineRuntimes({ python: { installed: true, version: '3.14.6' }, nvm: { installed: true, current: 'v24.18.0' } }),
    ).toEqual({ python: '3.14.6', nodejs: '24.18.0' });
  });

  it('reports nothing when nvm has no active version or is absent', () => {
    expect(machineRuntimes({ python: { installed: false, version: null }, nvm: { installed: true, current: null } })).toEqual({
      python: null,
      nodejs: null,
    });
    expect(machineRuntimes({ python: { installed: false, version: null }, nvm: null }).nodejs).toBeNull();
  });
});

// Tray "2/14" next to the Dashboard's "2 of 13": the tray counted the installed, unselected
// Apache that the Dashboard (and the Services page, "Inactive") leave out. One rule for both.
describe('isInactiveWebServer (Dashboard and tray count the same services)', () => {
  it('an installed web server that is neither selected nor an extra one is left out', () => {
    expect(isInactiveWebServer('apache', 'nginx', [])).toBe(true);
    expect(isInactiveWebServer('nginx', 'nginx', [])).toBe(false);
    expect(isInactiveWebServer('php', 'nginx', [])).toBe(false);
  });
  it('an extra web server, or one running anyway, is counted', () => {
    expect(isInactiveWebServer('apache', 'nginx', [{ id: 'apache' }])).toBe(false);
    expect(isInactiveWebServer('apache', 'nginx', undefined, true)).toBe(false);
  });
  it('the Dashboard rows keep a turned-on extra web server', () => {
    const row = (id: string, runtimeState = 'stopped') => ({ id, runtime: id, installed: true, isWebServer: id !== 'php', logoId: id, name: id, runtimeState, port: null });
    const ctx = { webId: 'nginx', starting: new Set<string>(), rowErrors: new Map<string, string>() };
    const inputs = [row('nginx', 'running'), row('apache'), row('caddy'), row('php', 'running')];
    expect(buildServiceRows(inputs, ctx).rows.map((r) => r.id)).toEqual(['nginx', 'php']);
    expect(buildServiceRows(inputs, { ...ctx, extraWeb: [{ id: 'caddy' }] }).rows.map((r) => r.id)).toEqual(['nginx', 'caddy', 'php']);
  });
});
