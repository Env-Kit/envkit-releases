import { describe, expect, it } from 'vitest';
import { urlAtColumn } from '../terminal-link';

describe('urlAtColumn', () => {
  const line = 'visit https://example.com/a?b=1 now';
  it('finds the URL under the column', () => {
    expect(urlAtColumn(line, 6)).toBe('https://example.com/a?b=1');
    expect(urlAtColumn(line, 30)).toBe('https://example.com/a?b=1');
  });
  it('is null outside a URL', () => {
    expect(urlAtColumn(line, 2)).toBeNull();
    expect(urlAtColumn(line, 32)).toBeNull();
  });
  it('drops sentence punctuation but keeps balanced parentheses', () => {
    expect(urlAtColumn('see http://a.test/x.', 10)).toBe('http://a.test/x');
    expect(urlAtColumn('(http://a.test/x)', 3)).toBe('http://a.test/x');
    expect(urlAtColumn('http://w.test/wiki/A_(b)', 3)).toBe('http://w.test/wiki/A_(b)');
  });
  it('picks the right one of two', () => {
    const two = 'http://one.test and https://two.test';
    expect(urlAtColumn(two, 2)).toBe('http://one.test/');
    expect(urlAtColumn(two, 22)).toBe('https://two.test/');
  });
  it('ignores non-http schemes', () => {
    expect(urlAtColumn('file:///etc/hosts', 3)).toBeNull();
  });
});
