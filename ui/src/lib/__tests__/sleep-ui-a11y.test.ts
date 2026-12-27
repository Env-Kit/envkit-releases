import fs from 'fs';
import path from 'path';
import { describe, expect, it } from 'vitest';

/**
 * The renderer suite runs without a DOM, so these pin the Site Sleep UI wiring
 * that has no pure seam: where the usage popover listens for Esc, the Settings
 * draft handling, the suggestion gate freeze, and the "Never for this site" hit area.
 */
const read = (rel: string) => fs.readFileSync(path.join(__dirname, '..', '..', rel), 'utf8');

describe('SiteUsagePill Esc handling', () => {
  const src = read('components/SiteUsagePill.tsx');

  it('listens on the capture phase and stops other Esc handlers only when it closes its own popover', () => {
    expect(src).toMatch(/document\.addEventListener\('keydown', onKey, true\)/);
    expect(src).toMatch(/document\.removeEventListener\('keydown', onKey, true\)/);
    // The listener is only attached while the popover is open, and returns early for other keys.
    expect(src).toMatch(/if \(!open\) return;[\s\S]{0,400}if \(e\.key !== 'Escape'\) return;\s*e\.stopImmediatePropagation\(\)/);
  });
});

describe('Settings: days-unvisited field', () => {
  const src = read('pages/Settings.tsx');
  const field = src.slice(src.indexOf('function SleepSuggestDaysField'), src.indexOf('function PerformanceSection'));

  it('commits through commitSleepSuggestDaysDraft (digits only), not parseInt', () => {
    expect(field).toContain('commitSleepSuggestDaysDraft(draft, saved)');
    expect(field).not.toContain('parseInt');
  });

  it('saves through one serial saver (no overlapping runAction), resetting the draft only on a real failure', () => {
    expect(field).toContain('createSerialDaysSaver(');
    expect(field).toMatch(/setDraft\(String\(savedRef\.current\)\)/);
    // A deduplicated runAction (undefined) is no longer read as a failure.
    expect(field).not.toMatch(/\.then\(\(ok\) => \{[\s\S]*?if \(ok !== true\) setDraft/);
  });
});

describe('SleepSuggestion: the review dialog is always released', () => {
  const src = read('components/dashboard/SleepSuggestion.tsx');
  const fn = src.slice(src.indexOf('const sleepSelected'), src.indexOf('return (', src.indexOf('const sleepSelected')));

  it('runs the post-loop sequence through finishSleepRun, releasing in its finally', () => {
    expect(fn).toContain('await finishSleepRun({');
    expect(fn).toMatch(/release: \(\) => \{\s*setProgress\(null\);\s*setUnchecked\(new Set\(\)\);\s*onClose\(\);/);
  });

  it('surfaces a failed refresh through runAction (toast) rather than swallowing it', () => {
    expect(fn).toMatch(/refresh: \(\) =>\s*runAction\(\{[\s\S]*?key: 'sleep-suggest-refresh'[\s\S]*?run: refresh/);
  });
});

describe('SleepSuggestion gate freeze wiring', () => {
  it('the outer gate goes through keepSuggestionMounted with the review-open flag', () => {
    const src = read('components/dashboard/SleepSuggestion.tsx');
    expect(src).toContain('keepSuggestionMounted(poll, reviewOpen)');
    expect(src).toMatch(/onReviewOpenChange\(reviewOpen\)/);
  });
});

describe('"Never for this site" target size (WCAG 2.2 2.5.8)', () => {
  it('is at least 24×24 px (min-h-6 min-w-6 with padding) and keeps the small text style', () => {
    const src = read('components/dashboard/SleepSuggestion.tsx');
    const m = /onClick=\{\(\) => void neverForSite\(name\)\}\s*\/\/[^\n]*\n\s*className="([^"]+)"/.exec(src);
    expect(m).not.toBeNull();
    const classes = m![1]!.split(/\s+/);
    for (const c of ['min-h-6', 'min-w-6', 'text-xs', 'font-medium']) expect(classes).toContain(c);
    expect(classes.some((c) => /^p[xy]?-/.test(c))).toBe(true);
  });
});
