import { describe, expect, it } from 'vitest';
import {
  buildKeyTree,
  formatDuration,
  formatHitRatio,
  hasBinary,
  parseEditText,
  prettyJson,
  toEditText,
} from '../redis-browser';

describe('buildKeyTree', () => {
  it('groups by ":" with folder counts, folders before keys, keys by full name', () => {
    const tree = buildKeyTree(['user:43:session', 'cache:a', 'user:42:session', 'plain', 'cache:b', 'user:42:cart']);
    expect(tree.map((n) => n.label)).toEqual(['cache', 'user', 'plain']);
    const [cache, user, plain] = tree;
    expect(cache).toMatchObject({ id: 'cache:', count: 2 });
    expect(cache!.children!.map((n) => n.key)).toEqual(['cache:a', 'cache:b']);
    expect(user).toMatchObject({ id: 'user:', count: 3 });
    expect(user!.children!.map((n) => n.label)).toEqual(['42', '43']);
    expect(user!.children![0]!.children!.map((n) => n.key)).toEqual(['user:42:cart', 'user:42:session']);
    expect(plain).toEqual({ label: 'plain', id: 'plain', key: 'plain' });
  });

  it('keeps a key that is also a prefix next to its folder', () => {
    const tree = buildKeyTree(['a', 'a:b']);
    expect(tree.map((n) => n.id)).toEqual(['a:', 'a']);
  });

  it('sorts numerically', () => {
    expect(buildKeyTree(['k10', 'k9', 'k100']).map((n) => n.key)).toEqual(['k9', 'k10', 'k100']);
  });
});

describe('formatting', () => {
  it('formats durations in the largest whole unit', () => {
    expect(formatDuration(240, 'en')).toBe('4 min');
    expect(formatDuration(7200, 'en')).toBe('2 hr');
    expect(formatDuration(86_400 * 3, 'en')).toBe('3 days');
    expect(formatDuration(5, 'en')).toBe('5 sec');
  });
  it('formats the hit ratio as a whole percent', () => {
    expect(formatHitRatio(0.9412, 'en')).toBe('94%');
    expect(formatHitRatio(null, 'en')).toBeNull();
  });
  it('pretty-prints JSON objects/arrays only', () => {
    expect(prettyJson('{"id":42}')).toBe('{\n  "id": 42\n}');
    expect(prettyJson('42')).toBeNull();
    expect(prettyJson('{oops')).toBeNull();
  });
});

describe('edit text', () => {
  const base = { ttlSeconds: null, length: 1, truncated: false };
  it('round-trips each writable type', () => {
    const hash = toEditText({ ...base, type: 'hash', value: [['a', '1']] });
    expect(parseEditText('hash', hash)).toEqual({ ok: true, value: { type: 'hash', value: [['a', '1']] } });
    const zset = toEditText({ ...base, type: 'zset', value: [['m', '1.5']] });
    expect(parseEditText('zset', zset)).toEqual({ ok: true, value: { type: 'zset', value: [['m', 1.5]] } });
    const list = toEditText({ ...base, type: 'list', value: ['x', 'y'] });
    expect(parseEditText('list', list)).toEqual({ ok: true, value: { type: 'list', value: ['x', 'y'] } });
    expect(parseEditText('string', ' raw ')).toEqual({ ok: true, value: { type: 'string', value: ' raw ' } });
  });

  it('explains bad text', () => {
    expect(parseEditText('hash', '{oops')).toEqual({ ok: false, error: 'json' });
    expect(parseEditText('hash', '["a"]')).toEqual({ ok: false, error: 'shape' });
    expect(parseEditText('set', '[]')).toEqual({ ok: false, error: 'empty' });
    expect(parseEditText('zset', '{"m":"x"}')).toEqual({ ok: false, error: 'shape' });
    expect(parseEditText('list', '[{"a":1}]')).toEqual({ ok: false, error: 'shape' });
  });
});

describe('hasBinary', () => {
  const key = { ttlSeconds: null, length: 3, truncated: false };

  it('is a value the engine marks, or one that came with replacement characters', () => {
    expect(hasBinary({ ...key, type: 'string', value: 'abc', binary: true })).toBe(true);
    expect(hasBinary({ ...key, type: 'string', value: 'a\uFFFDc' })).toBe(true);
    expect(hasBinary({ ...key, type: 'hash', value: [['field', '\uFFFD']] })).toBe(true);
    expect(hasBinary({ ...key, type: 'set', value: ['a', 'b\uFFFD'] })).toBe(true);
  });

  it('is not text in any language', () => {
    expect(hasBinary({ ...key, type: 'string', value: 'قيمة \u0000 😀' })).toBe(false);
  });
});
