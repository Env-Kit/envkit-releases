import { describe, expect, it } from 'vitest';
import { edgeEnabled, groupRuns, isTypeAheadKey, stepEnabled, typeAheadIndex } from '../dropdown-model';
import { platformName } from '../format';

const items = [
  { label: 'PHP 8.4', group: 'Current' },
  { label: 'PHP 8.3', group: 'Current' },
  { label: 'PHP 7.4', group: 'Old', disabled: true },
  { label: 'Perl', group: 'Old' },
  { label: 'Élan' },
];

describe('picker keyboard model', () => {
  it('steps over disabled options and stays put at the ends', () => {
    expect(stepEnabled(items, 1, 1)).toBe(3);
    expect(stepEnabled(items, 3, -1)).toBe(1);
    expect(stepEnabled(items, 4, 1)).toBe(4);
    expect(stepEnabled(items, 0, -1)).toBe(0);
  });

  it('finds the first and last enabled option', () => {
    expect(edgeEnabled(items)).toBe(0);
    expect(edgeEnabled(items, true)).toBe(4);
    expect(edgeEnabled([{ label: 'a', disabled: true }])).toBe(-1);
  });
});

describe('type-ahead (native <select> rules)', () => {
  it('a repeated letter cycles through the options starting with it, skipping disabled ones', () => {
    expect(typeAheadIndex(items, 'p', 0)).toBe(1);
    expect(typeAheadIndex(items, 'pp', 1)).toBe(3);
    expect(typeAheadIndex(items, 'ppp', 3)).toBe(0);
  });

  it('a longer word keeps the current match while it still fits', () => {
    expect(typeAheadIndex(items, 'php 8.3', 0)).toBe(1);
    expect(typeAheadIndex(items, 'php 8', 1)).toBe(1);
    expect(typeAheadIndex(items, 'pe', 0)).toBe(3);
  });

  it('ignores case and accents, and returns -1 on no match', () => {
    expect(typeAheadIndex(items, 'e', 0)).toBe(4);
    expect(typeAheadIndex(items, 'z', 0)).toBe(-1);
    expect(typeAheadIndex([], 'a', 0)).toBe(-1);
  });

  it('only plain typed characters count as type-ahead', () => {
    const k = (key: string, mods: Partial<{ ctrlKey: boolean; metaKey: boolean; altKey: boolean }> = {}) =>
      isTypeAheadKey({ key, ctrlKey: false, metaKey: false, altKey: false, ...mods });
    expect(k('a')).toBe(true);
    expect(k('ب')).toBe(true);
    expect(k(' ')).toBe(false);
    // Space continues a word being typed ("php 8.3"), and only then.
    expect(isTypeAheadKey({ key: ' ', ctrlKey: false, metaKey: false, altKey: false }, true)).toBe(true);
    expect(k('Enter')).toBe(false);
    expect(k('c', { metaKey: true })).toBe(false);
  });
});

describe('option groups (the native <optgroup>)', () => {
  it('runs of the same group keep their order and indexes', () => {
    const runs = groupRuns(items);
    expect(runs.map((r) => [r.group, r.items.map((x) => x.index)])).toEqual([
      ['Current', [0, 1]],
      ['Old', [2, 3]],
      [undefined, [4]],
    ]);
  });
});

describe('platformName', () => {
  it('names the OS the About subtitle shows', () => {
    expect(platformName('darwin')).toBe('macOS');
    expect(platformName('win32')).toBe('Windows');
    expect(platformName('linux')).toBe('Linux');
  });
});
