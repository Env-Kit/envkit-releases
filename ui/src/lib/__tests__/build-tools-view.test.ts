import { describe, expect, it } from 'vitest';
import type { BuildToolsStatus } from '@shared/laravel-rust';
import { buildToolsUnanswered, shownBuildTools } from '../build-tools-view';

const xcode = (installed: boolean | null): BuildToolsStatus => ({ kind: 'xcode', installed, installable: true, label: 'Command Line Tools for Xcode' });

describe('build tools without an answer', () => {
  it('is neither installed nor missing', () => {
    expect(buildToolsUnanswered(null)).toBe(true);
    expect(buildToolsUnanswered(xcode(null))).toBe(true);
    expect(buildToolsUnanswered(xcode(false))).toBe(false);
    expect(buildToolsUnanswered(xcode(true))).toBe(false);
  });

  it('is left out of the create form, which still opens', () => {
    expect(shownBuildTools({ needed: true, status: null })).toBeNull();
    expect(shownBuildTools({ needed: true, status: xcode(null) })).toBeNull();
    expect(shownBuildTools({ needed: true, status: xcode(false) })).toEqual(xcode(false));
    expect(shownBuildTools({ needed: false, status: xcode(true) })).toBeNull();
  });
});
