/** The sites worked on last, for the Dashboard: names only, on this computer. */
const KEY = 'envkit.recentSites';
const MAX = 20;

type KV = Pick<Storage, 'getItem' | 'setItem'>;

function local(): KV | null {
  try {
    return window.localStorage;
  } catch {
    return null;
  }
}

export function readRecentSites(storage: KV | null = local()): string[] {
  try {
    const list: unknown = JSON.parse(storage?.getItem(KEY) ?? '[]');
    return Array.isArray(list) ? list.filter((n): n is string => typeof n === 'string') : [];
  } catch {
    return [];
  }
}

/** Its page, address or editor was opened. */
export function noteRecentSite(name: string, storage: KV | null = local()): void {
  const list = [name, ...readRecentSites(storage).filter((n) => n !== name)].slice(0, MAX);
  try {
    storage?.setItem(KEY, JSON.stringify(list));
  } catch {
    // storage full / unavailable: the order just stays as it was
  }
}
