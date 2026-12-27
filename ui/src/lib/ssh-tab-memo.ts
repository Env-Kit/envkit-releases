/**
 * Servers → SSH: what a tab's view showed last (its files listing and folder, its server status
 * numbers), kept while the tab is open. Only the tab in front is mounted: switching back, or
 * coming back to the Servers page, starts from these instead of an empty panel, and refreshes in
 * the background. Dropped when the tab is no longer open.
 *
 * A tab moving to another window carries its memos and whether its files panel was hidden
 * (`sshCarry`, lib/tab-carry.ts `ssh:<tab>`): the window it lands in starts from them too.
 */
import { carriesWith, onCarry, peekCarry } from './tab-carry';
import { sshTabs } from './ssh';

export interface TabMemo<T> {
  get: (tab: string) => T | undefined;
  set: (tab: string, value: T) => void;
  delete: (tab: string) => void;
}

/** A Servers tab's carry: its named memos, and whether its files panel was hidden. */
export interface SshTabCarry {
  v: 1;
  memos: Record<string, unknown>;
  noPanel: boolean;
}

const named = new Map<string, TabMemo<unknown>>();

const asCarry = (v: unknown): SshTabCarry | null => {
  const c = v as SshTabCarry | null;
  return c && typeof c === 'object' && c.v === 1 && c.memos && typeof c.memos === 'object' ? c : null;
};

/**
 * `name`: the memo moves with its tab to another window (snapshotted by `sshCarry`, read back in
 * the window it lands in).
 */
export function tabMemo<T>(subscribe: typeof sshTabs.subscribe | null = sshTabs.subscribe, open: () => string[] = () => sshTabs.get().tabs.map((x) => x.tab), name?: string): TabMemo<T> {
  const m = new Map<string, T>();
  subscribe?.(() => {
    if (m.size === 0) return;
    const keep = new Set(open());
    for (const k of [...m.keys()]) if (!keep.has(k)) m.delete(k);
  });
  const memo: TabMemo<T> = {
    // Not seen here yet: what the tab carried from another window.
    get: (tab) => m.get(tab) ?? (name ? (asCarry(peekCarry(`ssh:${tab}`))?.memos[name] as T | undefined) : undefined),
    set: (tab, value) => void m.set(tab, value),
    delete: (tab) => void m.delete(tab),
  };
  if (name) named.set(name, memo as TabMemo<unknown>);
  return memo;
}

/** What tab `tab` carries to another window. */
export function sshCarry(tab: string, noPanel: boolean): SshTabCarry {
  const memos: Record<string, unknown> = {};
  for (const [name, memo] of named) {
    const v = memo.get(tab);
    if (v !== undefined) memos[name] = v;
  }
  return { v: 1, memos, noPanel };
}

/** A carry that came in: newer than what this window kept for the tab. */
export function applySshCarry(key: string, value: unknown) {
  const c = asCarry(value);
  if (!c || !key.startsWith('ssh:')) return;
  const tab = key.slice(4);
  for (const [name, v] of Object.entries(c.memos)) named.get(name)?.set(tab, v);
  if (!!sshTabs.get().noPanel[tab] !== c.noPanel) sshTabs.setPanel(tab, !c.noPanel);
}

for (const [k, v] of carriesWith('ssh:')) applySshCarry(k, v);
onCarry(applySshCarry);
