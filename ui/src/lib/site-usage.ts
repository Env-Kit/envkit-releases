/**
 * Site Sleep — live usage on the Sites page: formatters, the amber threshold,
 * relative times, and ONE visibility-aware poller for `envkit.site.usage()`.
 *
 * The poller is a pure scheduler (`createUsagePoller`) with injected timers,
 * visibility and fetch so it is unit-tested without a DOM; `useSitesUsage`
 * is the thin React wrapper the Sites page mounts once (never per card).
 */
import { useEffect, useState } from 'react';
import type { SiteUsageReport } from '@shared/site-usage-types';

export type SitesUsage = Record<string, SiteUsageReport>;

const KB = 1024;
const MB = 1024 * KB;
const GB = 1024 * MB;

/** Usage polls every 10 s — usage is a slow-moving reading, not a live meter. */
export const USAGE_POLL_MS = 10_000;

/** On Windows each reading spawns PowerShell (Get-CimInstance), so poll a third as often. */
export const USAGE_POLL_MS_WINDOWS = 30_000;

/** The poll interval for a platform (`envkit.platform`). */
export function usagePollMs(platform: string | undefined): number {
  return platform === 'win32' ? USAGE_POLL_MS_WINDOWS : USAGE_POLL_MS;
}

/** At or above this a site's pill turns amber (`--warning`). */
export const HIGH_USAGE_BYTES = 500 * MB;

/** "1.1 GB", "104 MB", "512 KB" (base 1024; one decimal for GB, none below). */
export function formatBytes(n: number): string {
  const bytes = Number.isFinite(n) && n > 0 ? n : 0;
  // Round first so a value that rounds up to the next unit is shown in it
  // ("1.0 GB", never "1024 MB").
  if (Math.round(bytes / MB) >= 1024) return `${(bytes / GB).toFixed(1)} GB`;
  if (Math.round(bytes / KB) >= 1024) return `${Math.round(bytes / MB)} MB`;
  if (bytes === 0) return '0 KB';
  return `${Math.max(1, Math.round(bytes / KB))} KB`;
}

/** "0.8%" (one decimal). */
export function formatCpu(p: number): string {
  const v = Number.isFinite(p) && p > 0 ? p : 0;
  return `${v.toFixed(1)}%`;
}

/**
 * What a site's pill shows: `measured` (memory · CPU), `unmeasured` (its
 * processes run but the OS listing failed, so only their count is known), or
 * `idle` (nothing runs in the background). Every site gets one of the three.
 */
export type UsagePillState = 'measured' | 'unmeasured' | 'idle';

export function usagePillState(usage: Pick<SiteUsageReport, 'rssBytes' | 'running'>): UsagePillState {
  if (usage.rssBytes > 0) return 'measured';
  return usage.running > 0 ? 'unmeasured' : 'idle';
}

export function usageTone(bytes: number): 'normal' | 'high' {
  return bytes >= HIGH_USAGE_BYTES ? 'high' : 'normal';
}

type Unit = 'minute' | 'hour' | 'day';

/** The coarsest unit that keeps the number readable: minutes < 1 h, hours < 1 day, then days. */
function pickUnit(ms: number): { value: number; unit: Unit } {
  const minutes = Math.max(0, Math.floor(ms / 60_000));
  if (minutes < 60) return { value: Math.max(1, minutes), unit: 'minute' };
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return { value: hours, unit: 'hour' };
  return { value: Math.floor(hours / 24), unit: 'day' };
}

function elapsed(iso: string, now: Date): number | null {
  const t = Date.parse(iso);
  return Number.isNaN(t) ? null : Math.max(0, now.getTime() - t);
}

/** "19 days ago", localized via Intl (ar/de/fa/es for free); null when unparseable. */
export function relativeFrom(iso: string, now: Date, lng: string): string | null {
  const ms = elapsed(iso, now);
  if (ms === null) return null;
  const { value, unit } = pickUnit(ms);
  try {
    return new Intl.RelativeTimeFormat(lng, { numeric: 'always' }).format(-value, unit);
  } catch {
    return new Intl.RelativeTimeFormat('en', { numeric: 'always' }).format(-value, unit);
  }
}

/** A bare localized duration ("3 days") for the "Asleep · 3 days" badge; null when unparseable
 * or under a minute (a site just put to sleep is not "Asleep · 1 minute"). */
export function durationSince(iso: string, now: Date, lng: string): string | null {
  const ms = elapsed(iso, now);
  if (ms === null || ms < 60_000) return null;
  const { value, unit } = pickUnit(ms);
  const opts = { style: 'unit', unit, unitDisplay: 'long' } as const;
  try {
    return new Intl.NumberFormat(lng, opts).format(value);
  } catch {
    return new Intl.NumberFormat('en', opts).format(value);
  }
}

export interface UsagePollerDeps<T = SitesUsage> {
  fetch: () => Promise<T>;
  onData: (data: T) => void;
  /** A read that failed (the last reading is kept either way). */
  onError?: (err: unknown) => void;
  isHidden: () => boolean;
  setInterval: (fn: () => void, ms: number) => number;
  clearInterval: (id: number) => void;
  /** Subscribe to visibility changes; returns the unsubscribe. */
  onVisibilityChange: (fn: () => void) => () => void;
  intervalMs?: number;
}

/**
 * Poll `fetch` every `intervalMs` ONLY while visible: no timer at all while
 * hidden, one immediate fetch on becoming visible again. A failed fetch keeps
 * the previous reading. Returns `stop`, after which late results are dropped.
 */
export function createUsagePoller<T = SitesUsage>(deps: UsagePollerDeps<T>): () => void {
  const ms = deps.intervalMs ?? USAGE_POLL_MS;
  let timer: number | null = null;
  let stopped = false;

  const poll = () => {
    if (stopped || deps.isHidden()) return;
    deps.fetch().then(
      (data) => {
        if (!stopped) deps.onData(data);
      },
      (err) => {
        // keep the last reading; the next tick retries
        if (!stopped) deps.onError?.(err);
      },
    );
  };
  const start = () => {
    if (timer === null) timer = deps.setInterval(poll, ms);
  };
  const stopTimer = () => {
    if (timer !== null) {
      deps.clearInterval(timer);
      timer = null;
    }
  };
  const unsubscribe = deps.onVisibilityChange(() => {
    if (deps.isHidden()) {
      stopTimer();
    } else {
      poll();
      start();
    }
  });

  if (!deps.isHidden()) {
    poll();
    start();
  }

  return () => {
    stopped = true;
    stopTimer();
    unsubscribe();
  };
}

/** Relative times ("last opened 5 minutes ago", "Asleep · 3 days") re-render once a minute. */
export const MINUTE_TICK_MS = 60_000;

export interface MinuteTickerDeps {
  onTick: () => void;
  isHidden: () => boolean;
  setInterval: (fn: () => void, ms: number) => number;
  clearInterval: (id: number) => void;
  onVisibilityChange: (fn: () => void) => () => void;
}

/**
 * One shared minute clock: ticks every minute ONLY while visible (no timer
 * while hidden), and once on becoming visible again so stale text catches up.
 * Returns `stop`.
 */
export function createMinuteTicker(deps: MinuteTickerDeps): () => void {
  let timer: number | null = null;
  let stopped = false;
  const tick = () => {
    if (!stopped && !deps.isHidden()) deps.onTick();
  };
  const start = () => {
    if (timer === null) timer = deps.setInterval(tick, MINUTE_TICK_MS);
  };
  const stopTimer = () => {
    if (timer !== null) {
      deps.clearInterval(timer);
      timer = null;
    }
  };
  const unsubscribe = deps.onVisibilityChange(() => {
    if (deps.isHidden()) {
      stopTimer();
    } else {
      tick();
      start();
    }
  });
  if (!deps.isHidden()) start();
  return () => {
    stopped = true;
    stopTimer();
    unsubscribe();
  };
}

/**
 * The current time, refreshed once a minute while the page is visible. Mount
 * ONCE per page and pass `now` down (never a timer per card).
 */
export function useMinuteNow(): Date {
  const [now, setNow] = useState(() => new Date());
  useEffect(
    () =>
      createMinuteTicker({
        onTick: () => setNow(new Date()),
        isHidden: () => document.hidden,
        setInterval: (fn, ms) => window.setInterval(fn, ms),
        clearInterval: (id) => window.clearInterval(id),
        onVisibilityChange: (fn) => {
          document.addEventListener('visibilitychange', fn);
          return () => document.removeEventListener('visibilitychange', fn);
        },
      }),
    [],
  );
  return now;
}

/**
 * Live usage for every site, or null before the first reading. Mount ONCE per
 * page (the Sites page passes each card its entry). `refreshKey` changes force
 * an immediate re-read (after a sleep/wake). `intervalMs` defaults to the
 * platform's interval (30 s on Windows, 10 s elsewhere).
 */
export function useSitesUsage(
  refreshKey = 0,
  intervalMs: number = usagePollMs(window.envkit?.platform),
): SitesUsage | null {
  const [data, setData] = useState<SitesUsage | null>(null);
  useEffect(
    () =>
      createUsagePoller({
        fetch: () => window.envkit.site.usage(),
        onData: (next) => setData((prev) => stabilizeUsage(prev, next)),
        isHidden: () => document.hidden,
        setInterval: (fn, ms) => window.setInterval(fn, ms),
        clearInterval: (id) => window.clearInterval(id),
        onVisibilityChange: (fn) => {
          document.addEventListener('visibilitychange', fn);
          return () => document.removeEventListener('visibilitychange', fn);
        },
        intervalMs,
      }),
    [refreshKey, intervalMs],
  );
  return data;
}

/**
 * Reuse the previous entry object for every site whose reading is unchanged,
 * so memoized cards receiving `usage[site]` skip re-rendering on an idle tick.
 */
export function stabilizeUsage<T>(prev: Record<string, T> | null, next: Record<string, T>): Record<string, T> {
  if (!prev) return next;
  const out: Record<string, T> = {};
  for (const [name, entry] of Object.entries(next)) {
    const old = prev[name];
    out[name] = old && JSON.stringify(old) === JSON.stringify(entry) ? old : entry;
  }
  return out;
}
