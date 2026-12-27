/**
 * Servers → SSH: the server status row under a terminal (pages/ssh/ServerStats.tsx). Pure helpers: number formats,
 * the warning tones, which chips fit the row's width, and the global switch's small store.
 */
import { useSyncExternalStore } from 'react';
import type { SshDiskStat, SshServerStats } from '@shared/ssh';
import { envkit } from '@/lib/envkit';

/** How often a visible tab asks for numbers. */
export const STATS_POLL_MS = 3000;
/** No new sample for this long while visible: the row dims. */
export const STATS_STALE_MS = 10_000;
/** Failed asks in a row before the row gives up until the tab reconnects (an older envkitd, a broken bridge). */
export const STATS_MAX_ERRORS = 3;
/** Disk chips drawn in the row at most; the rest go into the overflow. */
export const MAX_DISK_CHIPS = 3;
/** CPU tone looks at this many recent samples (15 s), so one spike doesn't colour the chip. */
export const CPU_TONE_SAMPLES = 5;

export type StatsTone = 'normal' | 'warn' | 'danger';

/** ≥ 85 %: warning; ≥ 95 %: danger. */
export function toneFor(pct: number | null | undefined): StatsTone {
  if (pct == null || !Number.isFinite(pct)) return 'normal';
  if (pct >= 95) return 'danger';
  if (pct >= 85) return 'warn';
  return 'normal';
}

/** CPU is high only when it stays high: the mean of the last few samples (the current one when there is no history). */
export function cpuTone(cpu: number | null, history: readonly number[]): StatsTone {
  const recent = history.slice(-CPU_TONE_SAMPLES);
  if (recent.length < 2) return toneFor(cpu);
  return toneFor(recent.reduce((a, b) => a + b, 0) / recent.length);
}

const UNITS = ['KB', 'MB', 'GB', 'TB', 'PB'];

/** Bytes in binary units with two significant decimals at most ("4.38 GB", "512 MB", "0 B"). */
export function formatBytes(n: number | null | undefined): string {
  if (n == null || !Number.isFinite(n) || n < 0) return '–';
  if (n < 1024) return `${Math.round(n)} B`;
  let v = n / 1024;
  let u = 0;
  while (v >= 1024 && u < UNITS.length - 1) {
    v /= 1024;
    u++;
  }
  return `${v < 10 ? v.toFixed(2) : v < 100 ? v.toFixed(1) : Math.round(v)} ${UNITS[u]}`;
}

/** "used / total GB" in the total's unit, so both numbers read in the same scale ("4.38 / 9.71 GB"). */
export function formatUsedTotal(used: number, total: number): string {
  if (!Number.isFinite(used) || !Number.isFinite(total) || total <= 0) return '–';
  let u = -1;
  let div = 1;
  while (u < UNITS.length - 1 && total / (div * 1024) >= 1) {
    div *= 1024;
    u++;
  }
  const fmt = (x: number) => (u < 0 ? String(Math.round(x)) : x < 10 ? x.toFixed(2) : x < 100 ? x.toFixed(1) : String(Math.round(x)));
  return `${fmt(used / div)} / ${fmt(total / div)} ${u < 0 ? 'B' : UNITS[u]}`;
}

/** A rate in bytes per second, the same units as the transfer list ("12.0 KB/s", "0 B/s"). */
export function formatRate(bps: number | null | undefined): string {
  if (bps == null || !Number.isFinite(bps) || bps < 0) return '–';
  if (bps < 1024) return `${Math.round(bps)} B/s`;
  let v = bps / 1024;
  let u = 0;
  while (v >= 1024 && u < UNITS.length - 1) {
    v /= 1024;
    u++;
  }
  return `${v < 100 ? v.toFixed(1) : Math.round(v)} ${UNITS[u]}/s`;
}

/** A percentage with no decimals ("33%"); null: "–". */
export function formatPct(p: number | null | undefined): string {
  if (p == null || !Number.isFinite(p)) return '–';
  return `${Math.round(Math.max(0, Math.min(100, p)))}%`;
}

/** Uptime split for the short chip ("27 d", "5 h", "12 min") and the exact tooltip. */
export function uptimeParts(seconds: number | null | undefined): { d: number; h: number; m: number; unit: 'd' | 'h' | 'm' } | null {
  if (seconds == null || !Number.isFinite(seconds) || seconds < 0) return null;
  const s = Math.floor(seconds);
  const d = Math.floor(s / 86400);
  const h = Math.floor((s % 86400) / 3600);
  const m = Math.floor((s % 3600) / 60);
  return { d, h, m, unit: d > 0 ? 'd' : h > 0 ? 'h' : 'm' };
}

/** The sparkline's polyline points in a w×h box (0 % at the bottom); empty below two samples. */
export function sparklinePoints(values: readonly number[], w: number, h: number, max = 40): string {
  const v = values.slice(-max);
  if (v.length < 2) return '';
  const step = w / (max - 1);
  const x0 = w - step * (v.length - 1);
  return v
    .map((p, i) => {
      const y = h - (Math.max(0, Math.min(100, p)) / 100) * (h - 1) - 0.5;
      return `${(x0 + step * i).toFixed(1)},${y.toFixed(1)}`;
    })
    .join(' ');
}

/** The chips of the row, in the order drawn (start to end). */
export type ChipId = 'host' | 'cpu' | 'ram' | 'up' | 'down' | 'uptime' | 'user' | `disk:${string}`;

export interface ChipSpec {
  id: ChipId;
  /** Estimated width in px. Fixed per kind (numbers use fixed-width slots), so a changing value never moves the cut. */
  width: number;
}

const CH = 7.2; // one character of the 12 px mono numbers
const CHIP = 22 + 12; // icon + gaps + the separator between chips

/** The row's chips and their widths for these numbers (disks only once known). */
export function chipSpecs(s: { host: string | null; user: string | null; disks: SshDiskStat[] | null }): ChipSpec[] {
  const out: ChipSpec[] = [];
  if (s.host) out.push({ id: 'host', width: CHIP + Math.min(s.host.length, 22) * CH });
  out.push({ id: 'cpu', width: CHIP + 4 * CH + 48 + 6 });
  out.push({ id: 'ram', width: CHIP + 15 * CH });
  out.push({ id: 'up', width: CHIP + 10 * CH });
  out.push({ id: 'down', width: CHIP + 10 * CH });
  out.push({ id: 'uptime', width: CHIP + 6 * CH });
  if (s.user) out.push({ id: 'user', width: CHIP + Math.min(s.user.length, 16) * CH });
  for (const d of s.disks ?? []) out.push({ id: `disk:${d.mount}`, width: CHIP + (Math.min(d.mount.length, 18) + 4) * CH });
  return out;
}

/** Dropped first when the row is narrow (the end of the row goes first). */
const DROP_ORDER: readonly string[] = ['disk', 'user', 'uptime', 'down', 'up'];
/**
 * When even CPU, RAM and the host name don't fit: the host name truncates down to this (icon and three characters),
 * then goes, then RAM, then CPU, so no chip ever runs under another or under the "+N" button.
 */
export const HOST_MIN_WIDTH = CHIP + 3 * CH;
const LAST_ORDER: readonly ChipId[] = ['host', 'ram', 'cpu'];
const kindOf = (id: ChipId) => (id.startsWith('disk:') ? 'disk' : id);

/** Width of the overflow button ("+3"). */
export const MORE_WIDTH = 44;

/**
 * Which chips are drawn in a row `width` px wide, and which go into the overflow. Disks past the third always go to the
 * overflow. Dropping follows DROP_ORDER, the last disk first; then the host name truncates (HOST_MIN_WIDTH) and, only
 * when even that is too wide, the host, RAM and CPU go as well. What is drawn plus the "+N" button never exceeds
 * `width` (the host counted at its truncated width). `moreWidth` is the button as measured, when it is.
 */
export function fitChips(specs: readonly ChipSpec[], width: number, moreWidth = MORE_WIDTH): { shown: ChipId[]; more: ChipId[] } {
  const more = new Set<ChipId>();
  let disks = 0;
  for (const c of specs) {
    if (kindOf(c.id) === 'disk' && ++disks > MAX_DISK_CHIPS) more.add(c.id);
  }
  let hostMin = false;
  const chipWidth = (c: ChipSpec) => (hostMin && c.id === 'host' ? Math.min(c.width, HOST_MIN_WIDTH) : c.width);
  const used = () => specs.filter((c) => !more.has(c.id)).reduce((a, c) => a + chipWidth(c), 0) + (more.size ? moreWidth : 0);
  const result = () => ({ shown: specs.filter((c) => !more.has(c.id)).map((c) => c.id), more: specs.filter((c) => more.has(c.id)).map((c) => c.id) });
  for (const kind of DROP_ORDER) {
    const ofKind = specs.filter((c) => kindOf(c.id) === kind && !more.has(c.id)).reverse();
    for (const c of ofKind) {
      if (used() <= width) return result();
      more.add(c.id);
    }
  }
  if (used() <= width) return result();
  hostMin = true;
  for (const id of LAST_ORDER) {
    if (used() <= width) break;
    if (specs.some((c) => c.id === id)) more.add(id);
  }
  return result();
}

export type StatsAnswer = Extract<SshServerStats, { supported: true; pending?: undefined }>;

/** What the row does with an answer: draw it, keep the last numbers (a sample still running), or go away. */
export function classifyAnswer(a: SshServerStats): 'show' | 'keep' | 'hide' {
  if (!a.supported) return 'hide';
  if (a.pending) return 'keep';
  return 'show';
}

/** Whether a visible tab should ask for numbers right now. */
export function shouldPoll(o: { connected: boolean; hidden: boolean; capable: boolean; globalOn: boolean | null; unsupported: boolean; gaveUp: boolean }): boolean {
  return o.connected && !o.hidden && o.capable && o.globalOn === true && !o.unsupported && !o.gaveUp;
}

/**
 * Asks for numbers now and then every `ms` until the returned stop is called: never two asks at once, an answer of
 * "not supported" stops it, STATS_MAX_ERRORS failed asks in a row stop it (onGiveUp). onStale fires on a tick when the
 * last answer with numbers is older than STATS_STALE_MS. The caller starts it only while the tab is visible.
 */
export function startStatsPoller(o: {
  ask: () => Promise<SshServerStats>;
  onAnswer: (a: SshServerStats) => void;
  onGiveUp: () => void;
  onStale: () => void;
  ms?: number;
  now?: () => number;
}): () => void {
  const now = o.now ?? Date.now;
  let stopped = false;
  let inflight = false;
  let errors = 0;
  let lastOk = now();
  let timer: ReturnType<typeof setInterval> | null = null;
  const stop = () => {
    stopped = true;
    if (timer !== null) clearInterval(timer);
    timer = null;
  };
  const tick = () => {
    if (stopped) return;
    if (now() - lastOk > STATS_STALE_MS) o.onStale();
    if (inflight) return;
    inflight = true;
    o.ask()
      .then((a) => {
        if (stopped) return;
        errors = 0;
        if (a.supported && !a.pending) lastOk = now();
        o.onAnswer(a);
        if (!a.supported) stop();
      })
      .catch(() => {
        if (stopped) return;
        if (++errors >= STATS_MAX_ERRORS) {
          stop();
          o.onGiveUp();
        }
      })
      .finally(() => {
        inflight = false;
      });
  };
  tick();
  if (!stopped) timer = setInterval(tick, o.ms ?? STATS_POLL_MS);
  return stop;
}

/* ---- the global switch (ssh.prefs), read once and shared by every tab of this window ---- */

let prefsOn: boolean | null = null;
let prefsLoading: Promise<void> | null = null;
const listeners = new Set<() => void>();
const emit = () => listeners.forEach((l) => l());

/** The global switch (null until read; an envkitd without ssh.prefs: off). */
export function useServerStatsPref(): boolean | null {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      if (prefsOn === null && !prefsLoading) void loadServerStatsPref();
      return () => listeners.delete(l);
    },
    () => prefsOn,
    () => prefsOn,
  );
}

export function loadServerStatsPref(waited = false): Promise<void> {
  const api = envkit.ssh;
  // The op list not in yet (a window opened later): "off" would stick, so wait for it first.
  if (!waited && api?.capsKnown && !api.capsKnown() && api.capsReady) {
    prefsLoading = api
      .capsReady()
      .catch(() => {})
      .then(() => loadServerStatsPref(true));
    return prefsLoading;
  }
  if (!api?.prefs || !api.caps?.().stats) {
    prefsOn = false;
    emit();
    return Promise.resolve();
  }
  prefsLoading = api
    .prefs()
    .then((p) => {
      prefsOn = p.serverStats !== false;
    })
    .catch(() => {
      prefsOn = false;
    })
    .finally(() => {
      prefsLoading = null;
      emit();
    });
  return prefsLoading;
}

/** Turns the row on or off in every window (kept in the sessions file). */
export async function setServerStatsPref(on: boolean): Promise<void> {
  const prev = prefsOn;
  prefsOn = on;
  emit();
  try {
    const p = await envkit.ssh?.setPrefs?.({ serverStats: on });
    if (p) prefsOn = p.serverStats !== false;
  } catch (e) {
    prefsOn = prev;
    throw e;
  } finally {
    emit();
  }
}

/** Tests: forget the cached switch. */
export function resetServerStatsPrefForTests(): void {
  prefsOn = null;
  prefsLoading = null;
  listeners.clear();
}
