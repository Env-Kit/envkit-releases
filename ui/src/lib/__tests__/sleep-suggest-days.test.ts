import { describe, expect, it } from 'vitest';
import { commitSleepSuggestDaysDraft } from '../sleep-suggestion';

describe('commitSleepSuggestDaysDraft (Settings: days unvisited)', () => {
  it('saves a plain whole number, clamped to 1-365', () => {
    expect(commitSleepSuggestDaysDraft('30', 14)).toEqual({ draft: '30', save: 30 });
    expect(commitSleepSuggestDaysDraft(' 7 ', 14)).toEqual({ draft: '7', save: 7 });
    expect(commitSleepSuggestDaysDraft('999', 14)).toEqual({ draft: '365', save: 365 });
    expect(commitSleepSuggestDaysDraft('0', 14)).toEqual({ draft: '1', save: 1 });
  });

  it('reverts partial or non-integer input without saving (parseInt would have read "12abc" as 12)', () => {
    for (const bad of ['12abc', '1e2', '3.5', '-4', '', '  ', 'abc', '+5', '0x10']) {
      expect(commitSleepSuggestDaysDraft(bad, 14), bad).toEqual({ draft: '14', save: null });
    }
  });

  it('does not save the value already saved', () => {
    expect(commitSleepSuggestDaysDraft('14', 14)).toEqual({ draft: '14', save: null });
    expect(commitSleepSuggestDaysDraft('014', 14)).toEqual({ draft: '14', save: null });
  });
});
