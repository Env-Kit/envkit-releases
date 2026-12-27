import { describe, expect, it } from 'vitest';
import { newestFirst, newestFirstText } from '../log-order';

describe('newestFirst', () => {
  it('puts the last item first and leaves each item alone', () => {
    expect(newestFirst(['early', 'mid', 'late'])).toEqual(['late', 'mid', 'early']);
    expect(newestFirst(['only'])).toEqual(['only']);
    expect(newestFirst([])).toEqual([]);
  });

  it('reverses lines of a log, dropping the trailing newline', () => {
    expect(newestFirstText('first\nsecond\nthird\n')).toBe('third\nsecond\nfirst');
    expect(newestFirstText('')).toBe('');
  });
});
