import type { AgentInfo, AiOpsSettings } from '@shared/ai-ops';

/**
 * The AI agents (AI → Connect, the Bots tab's agent bar, a site's AI section) and the bots'
 * settings, shared by every place that shows them and kept between visits and launches.
 * A page renders the last known list at once and refreshes it in the background; rows
 * update in place. A list younger than {@link AGENTS_MAX_AGE_MS} is not read again on a visit.
 */

export interface AgentsSnapshot {
  agents: AgentInfo[] | null;
  settings: AiOpsSettings | null;
  /** When the list was last read (ms), 0 = never. */
  at: number;
  /** Why the last read failed; the last good list stays. */
  error: string | null;
}

export interface AgentsSource {
  agents: (opts?: { fresh?: boolean }) => Promise<AgentInfo[]>;
  settings: () => Promise<AiOpsSettings>;
}

/** A visit within this long of the last read shows it without reading again. */
export const AGENTS_MAX_AGE_MS = 60_000;
/** While a row is still being checked, the list is read again this often… */
export const FOLLOW_UP_MS = 1_500;
/** …at most this many times. */
export const MAX_FOLLOW_UPS = 20;

const STORAGE_KEY = 'envkit.aiAgents.v1';

export function isFresh(at: number, now: number, maxAge = AGENTS_MAX_AGE_MS): boolean {
  return at > 0 && now - at >= 0 && now - at < maxAge;
}

/** A row the engine is still working on: its lookup, or its model list. */
export function needsFollowUp(agents: AgentInfo[] | null): boolean {
  return Boolean(agents?.some((a) => a.checking || a.modelsLoading));
}

/** The stored list, or an empty snapshot when there is none or it doesn't parse. */
export function parseStored(raw: string | null): AgentsSnapshot {
  const empty: AgentsSnapshot = { agents: null, settings: null, at: 0, error: null };
  if (!raw) return empty;
  try {
    const v = JSON.parse(raw) as Partial<AgentsSnapshot>;
    if (!Array.isArray(v.agents) || !v.settings || typeof v.settings !== 'object' || typeof v.at !== 'number') return empty;
    // A stored row never says "checking": that was the engine's state at the time.
    const agents = v.agents.filter((a) => a && typeof a.id === 'string').map(({ checking: _c, modelsLoading: _m, ...a }) => a as AgentInfo);
    return { agents, settings: v.settings as AiOpsSettings, at: v.at, error: null };
  } catch {
    return empty;
  }
}

function storage(): Storage | null {
  try {
    return typeof localStorage === 'undefined' ? null : localStorage;
  } catch {
    return null;
  }
}

export interface AgentsStore {
  get: () => AgentsSnapshot;
  subscribe: (fn: () => void) => () => void;
  /**
   * Reads the list unless the last read is fresh. `force`: read anyway (window focus);
   * `fresh`: "Check again", the engine also re-lists models. Calls while a read runs share it.
   */
  load: (opts?: { force?: boolean; fresh?: boolean }) => Promise<void>;
  setSettings: (settings: AiOpsSettings) => void;
}

export function createAgentsStore(source: () => AgentsSource, deps: { now?: () => number; store?: () => Storage | null; setTimer?: (fn: () => void, ms: number) => unknown } = {}): AgentsStore {
  const now = deps.now ?? Date.now;
  const store = deps.store ?? storage;
  const setTimer = deps.setTimer ?? ((fn, ms) => setTimeout(fn, ms));
  let snap: AgentsSnapshot = parseStored(store()?.getItem(STORAGE_KEY) ?? null);
  const listeners = new Set<() => void>();
  let inflight: Promise<void> | null = null;
  let followUps = 0;
  let followUpPending = false;

  const set = (next: AgentsSnapshot) => {
    snap = next;
    if (next.agents && next.settings && !next.error) {
      try {
        store()?.setItem(STORAGE_KEY, JSON.stringify({ agents: next.agents, settings: next.settings, at: next.at }));
      } catch {
        /* storage full or off: the list just isn't kept */
      }
    }
    for (const fn of listeners) fn();
  };

  const read = async (fresh: boolean) => {
    try {
      const src = source();
      const [agents, settings] = await Promise.all([src.agents(fresh ? { fresh: true } : undefined), src.settings()]);
      set({ agents, settings, at: now(), error: null });
      if (needsFollowUp(agents)) {
        if (followUps < MAX_FOLLOW_UPS && !followUpPending) {
          followUps += 1;
          followUpPending = true;
          setTimer(() => {
            followUpPending = false;
            void load({ force: true });
          }, FOLLOW_UP_MS);
        }
      } else {
        followUps = 0;
      }
    } catch (err) {
      set({ ...snap, error: err instanceof Error ? err.message : String(err) });
    }
  };

  const load: AgentsStore['load'] = async (opts = {}) => {
    if (inflight) {
      await inflight;
      // "Check again" during a plain read still re-lists the models.
      if (!opts.fresh) return;
      if (inflight) return inflight;
    } else if (!opts.force && !opts.fresh && isFresh(snap.at, now()) && snap.agents && snap.settings && !snap.error) {
      return;
    }
    if (opts.fresh) followUps = 0;
    inflight = read(Boolean(opts.fresh)).finally(() => {
      inflight = null;
    });
    await inflight;
  };

  return {
    get: () => snap,
    subscribe: (fn) => {
      listeners.add(fn);
      return () => listeners.delete(fn);
    },
    load,
    setSettings: (settings) => set({ ...snap, settings, error: null, at: snap.at || now() }),
  };
}
