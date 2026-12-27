import { describe, expect, it } from 'vitest';
import type { MonitorGroup, ProcessMonitorReport } from '@shared/process-monitor-types';
import { memoryShare, monitorPollMs, needsCpuFollowUp, stabilizeReport } from '../process-monitor';

const group = (id: string, rssBytes: number): MonitorGroup => ({
  id,
  kind: 'service',
  label: id,
  rssBytes,
  cpuPercent: 0,
  processes: [{ pid: rssBytes, name: 'x', rssBytes, cpuPercent: 0 }],
});

const report = (groups: MonitorGroup[]): ProcessMonitorReport => ({
  measured: true,
  cpuReady: true,
  memoryMetric: 'rss',
  rssBytes: groups.reduce((n, g) => n + g.rssBytes, 0),
  cpuPercent: 0,
  processCount: groups.length,
  groups,
  sampledAt: '2026-10-27T00:00:00.000Z',
});

describe('stabilizeReport', () => {
  it('keeps the previous object for an unchanged group so its memoized row skips the tick', () => {
    const prev = report([group('service:nginx', 10), group('service:redis', 20)]);
    const next = stabilizeReport(prev, report([group('service:redis', 25), group('service:nginx', 10)]));
    expect(next.groups[1]).toBe(prev.groups[0]);
    expect(next.groups[0]).not.toBe(prev.groups[1]);
    expect(next.groups.map((g) => g.id)).toEqual(['service:redis', 'service:nginx']);
  });

  it('takes the first reading as is', () => {
    const first = report([group('app', 1)]);
    expect(stabilizeReport(null, first)).toBe(first);
  });
});

describe('memoryShare', () => {
  it('is the group\'s fraction of the total, 0 when nothing is measured', () => {
    expect(memoryShare({ rssBytes: 25 }, 100)).toBe(0.25);
    expect(memoryShare({ rssBytes: 25 }, 0)).toBe(0);
    expect(memoryShare({ rssBytes: 0 }, 100)).toBe(0);
  });
});

describe('monitorPollMs', () => {
  it('polls Windows a third as often (each reading spawns PowerShell)', () => {
    expect(monitorPollMs('win32')).toBe(15_000);
    expect(monitorPollMs('darwin')).toBe(5_000);
  });
});

describe('needsCpuFollowUp', () => {
  it('reads once more soon after a first reading without CPU, and only once', () => {
    const first = { ...report([group('app', 1)]), cpuReady: false };
    expect(needsCpuFollowUp(first, false)).toBe(true);
    expect(needsCpuFollowUp(first, true)).toBe(false);
    expect(needsCpuFollowUp(report([group('app', 1)]), false)).toBe(false);
  });

  it('never follows up a failed listing (that would poll PowerShell every 2 s)', () => {
    expect(needsCpuFollowUp({ ...report([]), measured: false, cpuReady: false }, false)).toBe(false);
    expect(needsCpuFollowUp(null, false)).toBe(false);
  });
});
