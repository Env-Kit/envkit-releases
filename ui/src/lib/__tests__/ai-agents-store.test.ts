import { describe, expect, it, vi } from 'vitest';
import type { AgentInfo, AiOpsSettings } from '@shared/ai-ops';
import { AGENTS_MAX_AGE_MS, createAgentsStore, FOLLOW_UP_MS, isFresh, MAX_FOLLOW_UPS, needsFollowUp, parseStored, type AgentsSource } from '../ai-agents-store';

const claude: AgentInfo = { id: 'claudeCode', name: 'Claude Code', installed: true, path: '/bin/claude', models: [] };
const codex: AgentInfo = { id: 'codex', name: 'Codex', installed: false, models: [] };
const settings: AiOpsSettings = { agent: 'claudeCode', models: {} };

function memStorage(init: Record<string, string> = {}): Storage {
  const m = new Map(Object.entries(init));
  return {
    get length() {
      return m.size;
    },
    clear: () => m.clear(),
    getItem: (k) => m.get(k) ?? null,
    key: (i) => [...m.keys()][i] ?? null,
    removeItem: (k) => void m.delete(k),
    setItem: (k, v) => void m.set(k, v),
  };
}

function setup(opts: { agents?: AgentInfo[][]; storage?: Storage; now?: { t: number } } = {}) {
  const queue = [...(opts.agents ?? [[claude, codex]])];
  const source: AgentsSource = {
    agents: vi.fn(async () => queue.length > 1 ? queue.shift()! : queue[0]),
    settings: vi.fn(async () => settings),
  };
  const timers: (() => void)[] = [];
  const clock = opts.now ?? { t: 1_000_000 };
  const storage = opts.storage ?? memStorage();
  const store = createAgentsStore(() => source, { now: () => clock.t, store: () => storage, setTimer: (fn) => void timers.push(fn) });
  return { store, source, timers, clock, storage };
}

describe('ai agents store', () => {
  it('freshness: a minute', () => {
    expect(isFresh(0, 5)).toBe(false);
    expect(isFresh(1000, 1000 + AGENTS_MAX_AGE_MS - 1)).toBe(true);
    expect(isFresh(1000, 1000 + AGENTS_MAX_AGE_MS)).toBe(false);
    expect(isFresh(5000, 1000), 'a clock that went back').toBe(false);
  });

  it('follow-up only while a row is checking or its models are loading', () => {
    expect(needsFollowUp(null)).toBe(false);
    expect(needsFollowUp([claude, codex])).toBe(false);
    expect(needsFollowUp([claude, { ...codex, checking: true }])).toBe(true);
    expect(needsFollowUp([{ ...claude, modelsLoading: true }])).toBe(true);
  });

  it('a stored list renders at once, without its checking flags', () => {
    const raw = JSON.stringify({ agents: [{ ...claude, modelsLoading: true }, { ...codex, checking: true }], settings, at: 42 });
    const s = parseStored(raw);
    expect(s.agents).toEqual([claude, codex]);
    expect(s.settings).toEqual(settings);
    expect(s.at).toBe(42);
    expect(parseStored('{bad').agents).toBeNull();
    expect(parseStored(JSON.stringify({ agents: 'x', settings, at: 1 })).agents).toBeNull();
    expect(parseStored(null).agents).toBeNull();
  });

  it('reads once, keeps the list, and a visit within a minute does not read again', async () => {
    const { store, source, clock, storage } = setup();
    expect(store.get().agents).toBeNull();
    await store.load();
    expect(store.get().agents).toEqual([claude, codex]);
    expect(source.agents).toHaveBeenCalledTimes(1);
    expect(JSON.parse(storage.getItem('envkit.aiAgents.v1')!).agents).toEqual([claude, codex]);

    clock.t += AGENTS_MAX_AGE_MS - 1;
    await store.load();
    expect(source.agents).toHaveBeenCalledTimes(1);
    clock.t += 1;
    await store.load();
    expect(source.agents).toHaveBeenCalledTimes(2);
  });

  it('a new launch shows the stored list before any read', async () => {
    const first = setup();
    await first.store.load();
    const { store, source } = setup({ storage: first.storage, now: first.clock });
    expect(store.get().agents).toEqual([claude, codex]);
    await store.load();
    expect(source.agents).not.toHaveBeenCalled();
  });

  it('places that mount together share one read', async () => {
    const { store, source } = setup();
    await Promise.all([store.load(), store.load(), store.load()]);
    expect(source.agents).toHaveBeenCalledTimes(1);
  });

  it('"Check again" reads with fresh even when the list is new, and after a read in flight', async () => {
    const { store, source } = setup();
    await store.load();
    await store.load({ force: true, fresh: true });
    expect(source.agents).toHaveBeenLastCalledWith({ fresh: true });
    expect(source.agents).toHaveBeenCalledTimes(2);
    const plain = store.load({ force: true });
    await store.load({ force: true, fresh: true });
    await plain;
    expect(source.agents).toHaveBeenCalledTimes(4);
    expect(source.agents).toHaveBeenLastCalledWith({ fresh: true });
  });

  it('a row still checking is read again until it settles, rows updated in place', async () => {
    const loading = [claude, { ...codex, checking: true }];
    const { store, source, timers } = setup({ agents: [loading, loading, [claude, codex]] });
    const seen: number[] = [];
    store.subscribe(() => seen.push(store.get().agents!.length));
    await store.load();
    expect(store.get().agents![1].checking).toBe(true);
    expect(timers).toHaveLength(1);
    timers.shift()!();
    await vi.waitFor(() => expect(timers).toHaveLength(1));
    expect(source.agents).toHaveBeenCalledTimes(2);
    timers.shift()!();
    await vi.waitFor(() => expect(store.get().agents![1].checking).toBeUndefined());
    expect(timers).toHaveLength(0);
    expect(seen.every((n) => n === 2)).toBe(true);
    expect(FOLLOW_UP_MS).toBeGreaterThan(0);
  });

  it('follow-ups stop after a bound', async () => {
    const loading = [{ ...claude, modelsLoading: true }];
    const { store, timers } = setup({ agents: [loading] });
    await store.load();
    for (let i = 0; i < MAX_FOLLOW_UPS + 5 && timers.length; i++) {
      timers.shift()!();
      await new Promise((r) => setTimeout(r, 0));
    }
    expect(timers).toHaveLength(0);
  });

  it('a failed read keeps the last list', async () => {
    const { store, source } = setup();
    await store.load();
    vi.mocked(source.agents).mockRejectedValueOnce(new Error('daemon down'));
    await store.load({ force: true });
    expect(store.get().agents).toEqual([claude, codex]);
    expect(store.get().error).toBe('daemon down');
    await store.load({ force: true });
    expect(store.get().error).toBeNull();
  });
});
