/**
 * Monitor page: ONE visibility-aware poller for `envkit.monitor.processes()`
 * (the Site Sleep scheduler, `createUsagePoller`), plus pure helpers so an
 * idle tick re-renders nothing and each group's memory bar has its share.
 */
import { useCallback, useEffect, useRef, useState } from 'react';
import type { MonitorGroup, ProcessMonitorReport } from '@shared/process-monitor-types';
import { createUsagePoller } from './site-usage';
import { errorMessage } from './error-text';

/** The page is open and the user is watching: refresh faster than the Sites pill. */
export const MONITOR_POLL_MS = 5_000;

/** Each reading spawns PowerShell (Get-CimInstance) on Windows, so poll a third as often. */
export const MONITOR_POLL_MS_WINDOWS = 15_000;

/**
 * The first reading of a session has no CPU window (CPU reads "not yet"): read
 * once more this soon instead of waiting a whole interval (15 s on Windows).
 */
export const CPU_FOLLOW_UP_MS = 2_000;

/** Whether a reading calls for that one early follow-up (never after a failed listing, never twice). */
export function needsCpuFollowUp(report: ProcessMonitorReport | null, alreadyFollowedUp: boolean): boolean {
  return report !== null && report.measured && !report.cpuReady && !alreadyFollowedUp;
}

export function monitorPollMs(platform: string | undefined): number {
  return platform === 'win32' ? MONITOR_POLL_MS_WINDOWS : MONITOR_POLL_MS;
}

/**
 * Reuse the previous group object for every group whose reading is unchanged,
 * so memoized rows skip re-rendering. Keeps `next`'s order.
 */
export function stabilizeReport(
  prev: ProcessMonitorReport | null,
  next: ProcessMonitorReport,
): ProcessMonitorReport {
  if (!prev) return next;
  const old = new Map(prev.groups.map((g) => [g.id, g]));
  const groups = next.groups.map((g) => {
    const before = old.get(g.id);
    return before && JSON.stringify(before) === JSON.stringify(g) ? before : g;
  });
  return { ...next, groups };
}

/** A group's share of the total memory, 0..1 (0 when nothing is measured). */
export function memoryShare(group: Pick<MonitorGroup, 'rssBytes'>, totalBytes: number): number {
  if (!(totalBytes > 0) || !(group.rssBytes > 0)) return 0;
  return Math.min(1, group.rssBytes / totalBytes);
}

/**
 * The latest reading (null before the first), polled while the page is
 * visible. `refresh` reads again now; `accept` takes a reading made elsewhere. Mount ONCE per page.
 */
export function useProcessMonitor(
  intervalMs: number = monitorPollMs(window.envkit?.platform),
): { report: ProcessMonitorReport | null; refresh: () => void; accept: (next: ProcessMonitorReport) => void; error: string | null; refreshing: boolean } {
  const [report, setReport] = useState<ProcessMonitorReport | null>(null);
  // Why the last read failed. The page shows it only while there is no reading at all: a later
  // failure keeps the last reading on screen.
  const [error, setError] = useState<string | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const accept = useCallback((next: ProcessMonitorReport) => {
    setError(null);
    setReport((prev) => stabilizeReport(prev, next));
  }, []);
  useEffect(
    () =>
      createUsagePoller<ProcessMonitorReport>({
        fetch: () => window.envkit.monitor.processes(),
        onData: accept,
        onError: (e) => setError(errorMessage(e)),
        isHidden: () => document.hidden,
        setInterval: (fn, ms) => window.setInterval(fn, ms),
        clearInterval: (id) => window.clearInterval(id),
        onVisibilityChange: (fn) => {
          document.addEventListener('visibilitychange', fn);
          return () => document.removeEventListener('visibilitychange', fn);
        },
        intervalMs,
      }),
    [intervalMs, accept],
  );
  const followedUp = useRef(false);
  useEffect(() => {
    if (!needsCpuFollowUp(report, followedUp.current)) return;
    // The flag is set when the timer fires, not here: StrictMode's dev double
    // effect run would otherwise clear the only timer and never schedule again.
    const id = window.setTimeout(() => {
      followedUp.current = true;
      if (document.hidden) return;
      window.envkit.monitor.processes().then(
        (next) => setReport((prev) => stabilizeReport(prev, next)),
        () => undefined,
      );
    }, CPU_FOLLOW_UP_MS);
    return () => window.clearTimeout(id);
  }, [report]);
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);
  const refresh = useCallback(() => {
    setRefreshing(true);
    window.envkit.monitor
      .processes()
      .then(
        (next) => {
          if (alive.current) accept(next);
        },
        (e) => {
          if (alive.current) setError(errorMessage(e));
        },
      )
      .finally(() => {
        if (alive.current) setRefreshing(false);
      });
  }, [accept]);
  return { report, refresh, accept, error, refreshing };
}
