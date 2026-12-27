import { describe, expect, it } from 'vitest';
import {
  providerFacts,
  radioKeyTarget,
  readLastShareProvider,
  writeLastShareProvider,
} from '../share-provider-pick';

function memoryStorage(initial: Record<string, string> = {}) {
  const data = { ...initial };
  return {
    data,
    getItem: (k: string) => (k in data ? data[k] : null),
    setItem: (k: string, v: string) => {
      data[k] = v;
    },
  };
}

describe('remembered provider', () => {
  it('round-trips the last choice', () => {
    const storage = memoryStorage();
    writeLastShareProvider('cloudflare', storage);
    expect(readLastShareProvider(storage)).toBe('cloudflare');
  });

  it('falls back to EnvKit Share for nothing stored, junk, or a throwing storage', () => {
    expect(readLastShareProvider(memoryStorage())).toBe('envkit');
    expect(readLastShareProvider(memoryStorage({ 'envkit.share.provider': 'ngrok' }))).toBe('envkit');
    const throwing = {
      getItem: () => {
        throw new Error('SecurityError');
      },
      setItem: () => {
        throw new Error('QuotaExceededError');
      },
    };
    expect(readLastShareProvider(throwing)).toBe('envkit');
    expect(() => writeLastShareProvider('cloudflare', throwing)).not.toThrow();
    expect(readLastShareProvider(null)).toBe('envkit');
  });
});

describe('radio group keys', () => {
  it('Up/Down move through the stack and wrap', () => {
    expect(radioKeyTarget('ArrowDown', 0, 2, false)).toBe(1);
    expect(radioKeyTarget('ArrowDown', 1, 2, false)).toBe(0);
    expect(radioKeyTarget('ArrowUp', 0, 2, false)).toBe(1);
  });

  it('Left/Right follow reading direction, so they swap in RTL', () => {
    expect(radioKeyTarget('ArrowRight', 0, 3, false)).toBe(1);
    expect(radioKeyTarget('ArrowLeft', 0, 3, false)).toBe(2);
    expect(radioKeyTarget('ArrowLeft', 0, 3, true)).toBe(1);
    expect(radioKeyTarget('ArrowRight', 0, 3, true)).toBe(2);
  });

  it('Home/End jump; other keys are not ours', () => {
    expect(radioKeyTarget('End', 0, 3, false)).toBe(2);
    expect(radioKeyTarget('Home', 2, 3, false)).toBe(0);
    expect(radioKeyTarget('Tab', 0, 3, false)).toBeNull();
    expect(radioKeyTarget('ArrowDown', 0, 0, false)).toBeNull();
  });
});

describe('provider facts', () => {
  it('shows the URL form, whether it stays, and whether it takes a password', () => {
    expect(providerFacts('envkit')).toEqual([
      { icon: 'external', key: null, literal: 'yourname.envkit.net' },
      { icon: 'check', key: 'siteDetail.share.provider.factStable' },
      { icon: 'shield', key: 'siteDetail.share.provider.factPassword' },
    ]);
    expect(providerFacts('cloudflare').map((f) => f.key ?? f.literal)).toEqual([
      'random-words.trycloudflare.com',
      'siteDetail.share.provider.factNewLink',
      'siteDetail.share.provider.factNoPassword',
    ]);
  });
});
