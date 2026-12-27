import { describe, expect, it } from 'vitest';
import { QUICK_SWITCH_MS, animateSectionEntrance, pageWrapperClass } from '../page-layout';

describe('pageWrapperClass', () => {
  it('lets scrolling pages grow so the bottom padding shows under the last card (#146)', () => {
    for (const section of ['', 'settings', 'tools', 'ai', 'services', 'sites', 'databases', 'cron']) {
      expect(pageWrapperClass(section).split(' ')).not.toContain('h-full');
    }
  });

  it('keeps the viewport-tall pages that scroll inside their own panes', () => {
    for (const section of ['logs', 'dumps', 'mailpit', 'servers']) {
      expect(pageWrapperClass(section).split(' ')).toContain('h-full');
    }
  });
});

describe('section entrance on quick switches', () => {
  it('plays the entrance on the first switch and after a pause', () => {
    expect(animateSectionEntrance(1000, null)).toBe(true);
    expect(animateSectionEntrance(2000, 2000 - QUICK_SWITCH_MS)).toBe(true);
  });

  it('skips it when the previous switch was moments ago', () => {
    expect(animateSectionEntrance(1150, 1000)).toBe(false);
    expect(pageWrapperClass('sites', false)).toBe('');
    expect(pageWrapperClass('logs', false)).toBe('h-full');
  });
});
