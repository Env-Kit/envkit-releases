import { describe, expect, it } from 'vitest';
import { noteRecentSite, readRecentSites } from '../recent-sites';

function storage(start?: string) {
  let v: string | null = start ?? null;
  return { getItem: () => v, setItem: (_: string, next: string) => void (v = next) };
}

describe('recent sites', () => {
  it('keeps the last one first, once', () => {
    const s = storage();
    for (const n of ['a', 'b', 'a', 'c']) noteRecentSite(n, s);
    expect(readRecentSites(s)).toEqual(['c', 'a', 'b']);
  });
  it('reads anything else as none', () => {
    expect(readRecentSites(storage('{"a":1}'))).toEqual([]);
    expect(readRecentSites(storage('nope'))).toEqual([]);
  });
});
