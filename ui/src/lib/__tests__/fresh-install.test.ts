import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { FOLDED_GROUPS_KEY, parseFoldedGroups } from '@/components/shell/nav';
import { navBadgeId, startFreshInstall } from '../fresh-install';
import { isFeatureSeen } from '../seen-feature';

function memoryStorage(init: Record<string, string> = {}): Storage {
  const m = new Map(Object.entries(init));
  return {
    get length() {
      return m.size;
    },
    key: (i: number) => [...m.keys()][i] ?? null,
    getItem: (k: string) => m.get(k) ?? null,
    setItem: (k: string, v: string) => void m.set(k, v),
    removeItem: (k: string) => void m.delete(k),
    clear: () => m.clear(),
  };
}

describe('startFreshInstall', () => {
  let store: Storage;
  beforeEach(() => {
    store = memoryStorage();
    vi.stubGlobal('localStorage', store);
  });
  afterEach(() => vi.unstubAllGlobals());

  it('marks nothing as new on a first run, but still marks what a later release adds', () => {
    expect(startFreshInstall(store, ['feat-a', 'feat-ab'])).toBe(true);
    expect(isFeatureSeen('feat-a')).toBe(true);
    expect(isFeatureSeen(navBadgeId('/secrets'))).toBe(true);
    expect(isFeatureSeen('feat-later')).toBe(false);
    // Whole ids only: a later "feat" must not match inside a known one.
    expect(isFeatureSeen('feat')).toBe(false);
    expect([...parseFoldedGroups(store.getItem(FOLDED_GROUPS_KEY))]).toEqual(['more']);
  });

  it('is still a first run when only the language was detected', () => {
    store.setItem('envkit-language', 'ar');
    expect(startFreshInstall(store, ['feat-a'])).toBe(true);
  });

  it('leaves someone who already uses EnvKit exactly as they were', () => {
    store.setItem('envkit-onboarded', '1');
    expect(startFreshInstall(store, ['feat-a'])).toBe(false);
    expect(store.length).toBe(1);
    expect(isFeatureSeen('feat-a')).toBe(false);
  });
});
