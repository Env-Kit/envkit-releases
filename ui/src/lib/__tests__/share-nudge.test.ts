import { describe, expect, it } from 'vitest';
import {
  SHARE_NUDGE_KEY,
  SHARE_NUDGE_MAX_DISMISSALS,
  noteNudgeDismissed,
  noteNudgeShown,
  noteShared,
  noteSiteOpened,
  readShareNudge,
  shareNudgeEligible,
  siteHost,
} from '../share-nudge';

function memoryStorage(initial: Record<string, string> = {}) {
  const data = new Map(Object.entries(initial));
  return {
    getItem: (k: string) => data.get(k) ?? null,
    setItem: (k: string, v: string) => void data.set(k, v),
  };
}

const URL_A = 'https://shop.test';
const URL_B = 'http://blog.test:8080/';

describe('share nudge rules', () => {
  it('waits until the site has been opened at least once', () => {
    const s = memoryStorage();
    expect(shareNudgeEligible(readShareNudge(s), 'shop.test')).toBe(false);
    expect(noteSiteOpened(s, URL_A)).toBe(true);
    expect(noteSiteOpened(s, URL_A)).toBe(false); // already recorded
    expect(shareNudgeEligible(readShareNudge(s), 'shop.test')).toBe(true);
    expect(shareNudgeEligible(readShareNudge(s), 'blog.test')).toBe(false);
  });

  it('shows at most once per site', () => {
    const s = memoryStorage();
    noteSiteOpened(s, URL_A);
    noteSiteOpened(s, URL_B);
    noteNudgeShown(s, 'shop.test');
    expect(shareNudgeEligible(readShareNudge(s), 'shop.test')).toBe(false);
    expect(shareNudgeEligible(readShareNudge(s), 'blog.test')).toBe(true);
  });

  it('retires for good after two dismissals across sites', () => {
    const s = memoryStorage();
    noteSiteOpened(s, URL_A);
    noteSiteOpened(s, URL_B);
    expect(noteNudgeDismissed(s)).toBe(1);
    expect(shareNudgeEligible(readShareNudge(s), 'blog.test')).toBe(true);
    expect(noteNudgeDismissed(s)).toBe(SHARE_NUDGE_MAX_DISMISSALS);
    expect(shareNudgeEligible(readShareNudge(s), 'blog.test')).toBe(false);
  });

  it('retires for good once the user has shared', () => {
    const s = memoryStorage();
    noteSiteOpened(s, URL_A);
    expect(noteShared(s)).toBe(true);
    expect(noteShared(s)).toBe(false);
    expect(shareNudgeEligible(readShareNudge(s), 'shop.test')).toBe(false);
    // Opens after sharing are not even recorded.
    expect(noteSiteOpened(s, URL_B)).toBe(false);
  });

  it('survives corrupt storage', () => {
    for (const raw of ['{', 'null', '[]', '{"opened":"x","dismissals":"lots"}']) {
      const state = readShareNudge(memoryStorage({ [SHARE_NUDGE_KEY]: raw }));
      expect(state).toEqual({ opened: [], shown: [], dismissals: 0, shared: false });
    }
  });

  it('keys sites by lowercased hostname and rejects junk URLs', () => {
    expect(siteHost('HTTPS://Shop.Test/path?x=1')).toBe('shop.test');
    expect(siteHost(URL_B)).toBe('blog.test');
    expect(siteHost('not a url')).toBeNull();
    expect(shareNudgeEligible(readShareNudge(memoryStorage()), null)).toBe(false);
  });
});
