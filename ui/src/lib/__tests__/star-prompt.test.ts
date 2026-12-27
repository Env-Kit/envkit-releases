import { describe, expect, it } from 'vitest';
import { starPromptSource, type StarPromptInput } from '../star-prompt';

const milestone: StarPromptInput = {
  outcome: null,
  ratedHigh: false,
  siteCount: 1,
  webServerRunning: true,
  activeDays: 3,
  busy: false,
};

describe('starPromptSource', () => {
  it('shows for real use: a site, the web server running and 3+ days of use', () => {
    expect(starPromptSource(milestone)).toBe('milestone');
    expect(starPromptSource({ ...milestone, activeDays: 9, siteCount: 4 })).toBe('milestone');
  });

  it('waits for every part of the milestone', () => {
    expect(starPromptSource({ ...milestone, siteCount: 0 })).toBeNull();
    expect(starPromptSource({ ...milestone, webServerRunning: false })).toBeNull();
    expect(starPromptSource({ ...milestone, activeDays: 2 })).toBeNull();
  });

  it('shows right after a 4–5★ rating, whatever the usage', () => {
    expect(starPromptSource({ ...milestone, ratedHigh: true, siteCount: 0, webServerRunning: false, activeDays: 0 })).toBe('rating');
    expect(starPromptSource({ ...milestone, ratedHigh: true })).toBe('rating');
  });

  it('shows once ever: any recorded outcome ends both triggers', () => {
    for (const outcome of ['shown', 'dismissed', 'clicked', 'starred'] as const) {
      expect(starPromptSource({ ...milestone, outcome })).toBeNull();
      expect(starPromptSource({ ...milestone, outcome, ratedHigh: true })).toBeNull();
    }
    expect(starPromptSource({ ...milestone, outcome: undefined })).toBe('milestone');
  });

  it('never shows while something else holds the user (dialogs, the tour, the rating card)', () => {
    expect(starPromptSource({ ...milestone, busy: true })).toBeNull();
    expect(starPromptSource({ ...milestone, busy: true, ratedHigh: true })).toBeNull();
  });
});
