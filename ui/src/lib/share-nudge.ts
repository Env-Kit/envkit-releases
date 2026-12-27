/**
 * The site page's one-time "Share this site with a public link" hint.
 *
 * Rules (all local, in localStorage — nothing here is telemetry):
 * - a site qualifies once it has been opened in the browser at least once
 *   (every `site.open` records its hostname, see trackSiteOpen);
 * - the hint is shown at most once per site;
 * - it never shows again after the user has dismissed it twice (across all
 *   sites) or has shared any site once.
 *
 * Pure functions over an injected storage so they run under the node test env.
 */

export const SHARE_NUDGE_KEY = 'envkit.shareNudge';
/** Fired on window whenever the stored state changes, so a mounted hint re-reads it. */
export const SHARE_NUDGE_EVENT = 'envkit:share-nudge-changed';
export const SHARE_NUDGE_MAX_DISMISSALS = 2;
/** Hostnames kept per list; the oldest fall off (a hostname is ~30 bytes). */
const MAX_HOSTS = 200;

export interface ShareNudgeState {
  /** Hostnames of sites opened in the browser at least once. */
  opened: string[];
  /** Hostnames the hint has already been shown for. */
  shown: string[];
  /** Global dismiss count. */
  dismissals: number;
  /** The user has started a public share at least once. */
  shared: boolean;
}

type KV = Pick<Storage, 'getItem' | 'setItem'>;

const EMPTY: ShareNudgeState = { opened: [], shown: [], dismissals: 0, shared: false };

function strings(v: unknown): string[] {
  return Array.isArray(v) ? v.filter((s): s is string => typeof s === 'string' && s.length > 0) : [];
}

export function readShareNudge(storage: KV): ShareNudgeState {
  try {
    const raw = storage.getItem(SHARE_NUDGE_KEY);
    if (!raw) return { ...EMPTY };
    const o = JSON.parse(raw) as Record<string, unknown>;
    if (!o || typeof o !== 'object') return { ...EMPTY };
    const dismissals = Number(o.dismissals);
    return {
      opened: strings(o.opened),
      shown: strings(o.shown),
      dismissals: Number.isFinite(dismissals) && dismissals > 0 ? Math.floor(dismissals) : 0,
      shared: o.shared === true,
    };
  } catch {
    return { ...EMPTY };
  }
}

function write(storage: KV, state: ShareNudgeState): void {
  try {
    storage.setItem(SHARE_NUDGE_KEY, JSON.stringify(state));
  } catch {
    // storage full / unavailable: the hint just won't show
  }
}

function addHost(list: string[], host: string): string[] {
  if (list.includes(host)) return list;
  return [...list, host].slice(-MAX_HOSTS);
}

/** Lowercased hostname of a site URL, or null when it doesn't parse. */
export function siteHost(url: string): string | null {
  try {
    const host = new URL(url).hostname.toLowerCase();
    return host || null;
  } catch {
    return null;
  }
}

/** Record that a site was opened in the browser. Returns true when the state changed. */
export function noteSiteOpened(storage: KV, url: string): boolean {
  const host = siteHost(url);
  if (!host) return false;
  const state = readShareNudge(storage);
  if (state.shared || state.opened.includes(host)) return false;
  write(storage, { ...state, opened: addHost(state.opened, host) });
  return true;
}

export function noteNudgeShown(storage: KV, host: string): void {
  const state = readShareNudge(storage);
  if (state.shown.includes(host)) return;
  write(storage, { ...state, shown: addHost(state.shown, host) });
}

/** Count a dismissal; returns the new global count. */
export function noteNudgeDismissed(storage: KV): number {
  const state = readShareNudge(storage);
  const dismissals = state.dismissals + 1;
  write(storage, { ...state, dismissals });
  return dismissals;
}

/** The user shared a site: the hint is retired for good. Returns true when the state changed. */
export function noteShared(storage: KV): boolean {
  const state = readShareNudge(storage);
  if (state.shared) return false;
  write(storage, { ...state, shared: true });
  return true;
}

/** Retired for good: shared once, or dismissed the maximum number of times. */
export function shareNudgeRetired(state: ShareNudgeState): boolean {
  return state.shared || state.dismissals >= SHARE_NUDGE_MAX_DISMISSALS;
}

/** May the hint appear (for the first time) on this site's page? */
export function shareNudgeEligible(state: ShareNudgeState, host: string | null): boolean {
  if (!host || shareNudgeRetired(state)) return false;
  return state.opened.includes(host) && !state.shown.includes(host);
}

// ---------------------------------------------------------------------------
// Browser wrappers (window.localStorage + a change event). Only called at
// runtime, so the module still imports cleanly under the node test env.
// ---------------------------------------------------------------------------

export function browserStorage(): Storage | null {
  try {
    return window.localStorage;
  } catch {
    return null;
  }
}

export function emitShareNudgeChange(): void {
  try {
    window.dispatchEvent(new Event(SHARE_NUDGE_EVENT));
  } catch {
    // ignore
  }
}

/** A site was opened in the browser (called from trackSiteOpen). */
export function rememberSiteOpened(url: string): void {
  const s = browserStorage();
  if (s && noteSiteOpened(s, url)) emitShareNudgeChange();
}

/** A public share exists / was started: retire the hint for good. */
export function rememberShared(): void {
  const s = browserStorage();
  if (s && noteShared(s)) emitShareNudgeChange();
}
