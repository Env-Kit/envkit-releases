const STORAGE_KEY = 'envkit-tinker-sessions';

export interface TinkerSession {
  code: string;
  output: string | null;
}

type TinkerSessionStore = Record<string, TinkerSession>;

function readStore(): TinkerSessionStore {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw) as unknown;
    if (!parsed || typeof parsed !== 'object') return {};
    return parsed as TinkerSessionStore;
  } catch {
    return {};
  }
}

function writeStore(store: TinkerSessionStore): void {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(store));
  } catch {
    // ignore — localStorage may be unavailable
  }
}

export function loadTinkerSession(siteName: string): TinkerSession | null {
  const entry = readStore()[siteName];
  if (!entry || typeof entry.code !== 'string') return null;
  return {
    code: entry.code,
    output: typeof entry.output === 'string' ? entry.output : null,
  };
}

export function saveTinkerSession(
  siteName: string,
  patch: Partial<TinkerSession>,
): void {
  const store = readStore();
  const prev = store[siteName];
  store[siteName] = {
    code: patch.code ?? prev?.code ?? '',
    output: patch.output !== undefined ? patch.output : (prev?.output ?? null),
  };
  writeStore(store);
}

export function clearTinkerSession(siteName: string): void {
  const store = readStore();
  delete store[siteName];
  writeStore(store);
}
