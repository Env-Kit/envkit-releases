import { describe, expect, it } from 'vitest';
import type { MonitorGroup, MonitorProcess, ProcessMonitorReport } from '@shared/process-monitor-types';
import type { SleepRuleSite } from '@shared/site-sleep-rules';
import {
  descendantCount,
  freeOptions,
  freedBytes,
  heaviestId,
  holdOrder,
  processTree,
  serviceLogoId,
  servicePageId,
  siteParts,
  siteSplit,
  viewGroups,
} from '../process-monitor-view';

const proc = (pid: number, rssBytes: number, extra: Partial<MonitorProcess> = {}): MonitorProcess => ({ pid, name: `p${pid}`, rssBytes, cpuPercent: 0, ...extra });

const group = (id: string, processes: MonitorProcess[], extra: Partial<MonitorGroup> = {}): MonitorGroup => {
  const [kind, label] = id.split(':');
  return {
    id,
    kind: kind as MonitorGroup['kind'],
    label: label ?? '',
    rssBytes: processes.reduce((n, p) => n + p.rssBytes, 0),
    cpuPercent: processes.reduce((n, p) => n + p.cpuPercent, 0),
    processes,
    ...extra,
  };
};

const report = (groups: MonitorGroup[], extra: Partial<ProcessMonitorReport> = {}): ProcessMonitorReport => ({
  measured: true,
  cpuReady: true,
  memoryMetric: 'workingSet',
  rssBytes: groups.reduce((n, g) => n + g.rssBytes, 0),
  cpuPercent: 0,
  processCount: 0,
  groups,
  sampledAt: '2026-10-27T00:00:00.000Z',
  ...extra,
});

const dev = { role: { kind: 'dev', label: 'Dev server' }, part: 'dev' } as const;
const worker = (id: string) => ({ role: { kind: 'queue', label: id }, part: `worker:${id}`, partId: id }) as const;
const custom = (id: string) => ({ role: { kind: 'custom', label: id }, part: `process:${id}`, partId: id }) as const;
const php = (service: string) => ({ role: { kind: 'php', label: service }, part: `php:${service}`, partId: service }) as const;

describe('siteParts / siteSplit', () => {
  const shop = group('site:shop', [
    proc(1, 10, dev),
    proc(2, 500, { ...dev, cpuPercent: 4 }),
    proc(3, 70, worker('default')),
    proc(4, 60, worker('emails')),
    proc(5, 30, custom('feed')),
    proc(6, 20, custom('sync')),
  ]);

  it('adds a part up over its whole tree, heaviest first, and keeps what acts on it', () => {
    const parts = siteParts(shop);
    expect(parts.map((p) => [p.key, p.unit, p.id, p.rssBytes, p.processes.length])).toEqual([
      ['dev', 'dev', undefined, 510, 2],
      ['worker:default', 'worker', 'default', 70, 1],
      ['worker:emails', 'worker', 'emails', 60, 1],
      ['process:feed', 'process', 'feed', 30, 1],
      ['process:sync', 'process', 'sync', 20, 1],
    ]);
    expect(parts[0].cpuPercent).toBe(4);
  });

  it('splits by kind: workers are one item, own processes keep their names, nothing is lost', () => {
    const split = siteSplit(siteParts(shop));
    expect(split.map((i) => [i.kind, i.label, i.parts, i.processCount, i.rssBytes])).toEqual([
      ['dev', 'Dev server', 1, 2, 510],
      ['queue', '', 2, 2, 130],
      ['custom', 'feed', 1, 1, 30],
      ['custom', 'sync', 1, 1, 20],
    ]);
    expect(split.reduce((n, i) => n + i.rssBytes, 0)).toBe(shop.rssBytes);
  });

  it('keeps the order of the kinds when their sizes swap', () => {
    const kinds = (a: number, b: number) => siteSplit(siteParts(group('site:x', [proc(1, a, dev), proc(2, b, worker('w'))]))).map((i) => i.kind);
    expect(kinds(1, 9)).toEqual(kinds(9, 1));
  });

  it('reads an older answer: parts from the roles, without actions', () => {
    const parts = siteParts(group('site:old', [proc(1, 5, { role: { kind: 'dev', label: 'Dev server' } }), proc(2, 9, { role: { kind: 'queue', label: 'a' } }), proc(3, 1)]));
    expect(parts.map((p) => [p.kind, p.unit])).toEqual([['queue', undefined], ['dev', undefined], ['custom', undefined]]);
  });

  it('gives a part of a newer engine no action it does not know', () => {
    expect(siteParts(group('site:x', [proc(1, 5, { role: { kind: 'custom', label: 'x' }, part: 'future:1' })]))[0].unit).toBeUndefined();
  });
});

describe('processTree', () => {
  const list = [proc(4, 9, { ppid: 3 }), proc(3, 5, { ppid: 2 }), proc(2, 1, { ppid: 99 }), proc(5, 1, { ppid: 2 })];

  it('nests what a process started under it', () => {
    expect(processTree(list).map((r) => [r.process.pid, r.depth])).toEqual([[2, 0], [3, 1], [4, 2], [5, 1]]);
    expect(descendantCount(list, 2)).toBe(3);
    expect(descendantCount(list, 4)).toBe(0);
  });

  it('is the flat list without parents, and shows each process once when parents loop', () => {
    expect(processTree([proc(1, 2), proc(2, 1)]).map((r) => r.depth)).toEqual([0, 0]);
    const loop = [proc(1, 1, { ppid: 2 }), proc(2, 1, { ppid: 1 }), proc(3, 1, { ppid: 3 })];
    expect(processTree(loop).map((r) => r.process.pid).sort()).toEqual([1, 2, 3]);
    expect(descendantCount(loop, 1)).toBe(1);
  });
});

describe('viewGroups', () => {
  const groups = [
    group('site:zeta', [proc(10, 5, { cpuPercent: 1, name: 'node.exe' })]),
    group('site:alpha', [proc(11, 50, { role: { kind: 'queue', label: 'emails' } })]),
    group('service:nginx', [proc(12, 20, { cpuPercent: 9 })]),
    group('app', [proc(13, 30)]),
  ];
  const view = (o: Partial<Parameters<typeof viewGroups>[1]>) =>
    viewGroups(groups, { sort: 'memory', filter: 'all', query: '', labelOf: (g) => g.label || 'EnvKit app', ...o }).map((g) => g.id);

  it('sorts by memory, CPU or shown name, without touching the reading', () => {
    expect(view({})).toEqual(['site:alpha', 'app', 'service:nginx', 'site:zeta']);
    expect(view({ sort: 'cpu' })).toEqual(['service:nginx', 'site:zeta', 'site:alpha', 'app']);
    expect(view({ sort: 'name' })).toEqual(['site:alpha', 'app', 'service:nginx', 'site:zeta']);
    expect(groups[0].id).toBe('site:zeta');
  });

  it('filters, and searches names, processes, workers and exact pids', () => {
    expect(view({ filter: 'site' })).toEqual(['site:alpha', 'site:zeta']);
    expect(view({ filter: 'service' })).toEqual(['service:nginx']);
    expect(view({ query: ' NODE ' })).toEqual(['site:zeta']);
    expect(view({ query: 'emails' })).toEqual(['site:alpha']);
    expect(view({ query: '12' })).toEqual(['service:nginx']);
    expect(view({ query: 'emails', filter: 'service' })).toEqual([]);
  });
});

describe('holdOrder / heaviestId', () => {
  it('keeps rows in place, drops what is gone and adds what is new at the end', () => {
    expect(holdOrder(['a', 'b', 'c'], ['d', 'c', 'a'])).toEqual(['a', 'c', 'd']);
  });

  it('names the heaviest only when there is something to compare', () => {
    expect(heaviestId([group('site:a', [proc(1, 1)]), group('app', [proc(2, 5)])])).toBe('app');
    expect(heaviestId([group('app', [proc(2, 5)])])).toBeNull();
    expect(heaviestId([group('app', []), group('other', [])])).toBeNull();
  });
});

describe('free memory', () => {
  const now = new Date('2026-10-27T12:00:00Z');
  const ago = (hours: number) => new Date(now.getTime() - hours * 3_600_000).toISOString();
  const site = (name: string, extra: Partial<SleepRuleSite> = {}): SleepRuleSite => ({ name, enabled: true, dev_server: { enabled: true }, ...extra });
  const devGroup = (name: string, lastVisit?: string) => group(`site:${name}`, [proc(name.length * 100, 40, dev)], { lastVisit });
  const options = (groups: MonitorGroup[], sites: SleepRuleSite[] = []) => freeOptions(report(groups), sites, now, 14);
  const short = (o: ReturnType<typeof options>) => o.map((x) => [x.kind, x.name, x.bytes, x.preselected]);

  it('offers sleep for a site idle for the days of the setting, already ticked', () => {
    const idle = group('site:old', [proc(1, 40, dev), proc(2, 7, { role: { kind: 'script', label: 'build' }, part: 'script:build', partId: 'build' }), proc(3, 9, php('php-8.1.2'))], { lastVisit: ago(24 * 20) });
    // Sleep stops neither a script someone started nor PHP, so they aren't counted.
    expect(short(options([idle], [site('old')]))).toEqual([['sleep', 'old', 40, true], ['php', 'php-8.1.2', 9, false]]);
  });

  it('offers only the dev server, not ticked, for a site nobody opened for hours', () => {
    expect(short(options([devGroup('docs', ago(5))], [site('docs')]))).toEqual([['dev', 'docs', 40, false]]);
    expect(options([devGroup('docs', ago(1))], [site('docs')])).toEqual([]);
  });

  it('never calls a site idle when its last visit is unknown or unreadable', () => {
    expect(options([devGroup('a'), devGroup('bb', 'soon')], [site('a'), site('bb')])).toEqual([]);
  });

  it('respects a site opted out of sleep, and a site that cannot sleep', () => {
    const kinds = (extra: Partial<SleepRuleSite>) => options([devGroup('x', ago(24 * 30))], [site('x', extra)]).map((o) => o.kind);
    expect(kinds({ sleep_suggest: false })).not.toContain('sleep');
    expect(kinds({ custom_config: true })).not.toContain('sleep');
  });

  it('ticks a PHP no site uses, not a restart, and never offers a database, web server or helper', () => {
    const got = options([
      group('service:php', [proc(1, 200)]),
      group('service:php-8.1.33', [proc(2, 30)], { unused: true }),
      group('service:php-xdebug', [proc(3, 30)], { helper: true }),
      group('service:mariadb', [proc(4, 900)], { database: true }),
      group('service:nginx', [proc(5, 20)], { web: true }),
      group('other', [proc(6, 500)]),
    ]);
    expect(got.map((o) => [o.kind, o.service, o.preselected])).toEqual([['php-unused', 'php-8.1.33', true], ['php', 'php', false]]);
  });

  it('counts what was really freed: only the chosen processes, from a new reading', () => {
    const before = report([devGroup('old', ago(24 * 20)), group('service:php', [proc(1, 200)]), group('other', [proc(9, 10)])]);
    const chosen = freeOptions(before, [site('old')], now, 14);
    expect(chosen).toHaveLength(2);
    const after = report([group('service:php', [proc(2, 60)]), group('other', [proc(9, 800)])]);
    expect(freedBytes(before, after, chosen)).toBe(40 + 140);
    // PHP that came back bigger is said as it is.
    expect(freedBytes(before, report([group('service:php', [proc(2, 260)])]), chosen.filter((o) => o.kind === 'php'))).toBe(-60);
  });

  it('follows a PHP pool that is listed under its only site', () => {
    const before = report([group('site:s', [proc(1, 90, php('php-8.2.1'))])]);
    const [o] = freeOptions(before, [], now, 14);
    expect(freedBytes(before, report([group('site:s', [proc(2, 30, php('php-8.2.1'))])]), [o])).toBe(60);
  });

  it('says nothing about the amount when a reading failed', () => {
    const ok = report([]);
    expect(freedBytes(ok, report([], { measured: false }), [])).toBeNull();
    expect(freedBytes(report([], { measured: false }), ok, [])).toBeNull();
  });
});

describe('service ids', () => {
  it('maps the engine id of a version to its page and logo', () => {
    expect(['service:php', 'service:php-8.3.14', 'service:mysql-8.4.3', 'service:mariadb', 'service:redis'].map(serviceLogoId)).toEqual(['php', 'php', 'mysql', 'mysql', 'redis']);
    expect(servicePageId({ id: 'service:php-xdebug', helper: true })).toBeNull();
    expect(servicePageId({ id: 'service:redis' })).toBe('redis');
  });
});
