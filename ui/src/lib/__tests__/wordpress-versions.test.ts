import { describe, expect, it } from 'vitest';
import {
  WP_VERSION_LATEST,
  WP_VERSION_PINNED,
  wordPressVersionOptions,
  wordPressVersionParam,
  wordPressVersionShown,
  wordPressVersionSnapped,
} from '../wordpress-versions';

const t = (key: string, opts?: Record<string, unknown>) => (opts?.version ? `${key}:${opts.version}` : key);
const online = { pinned: '7.1.4', latest: '7.1.5', versions: ['7.1.5', '7.1.4', '7.0.9', '6.9.12'] };

describe('wordPressVersionOptions', () => {
  it('offers the pinned release first, then latest and the recent releases', () => {
    const opts = wordPressVersionOptions('7.1.4', online, t);
    expect(opts.map((o) => o.value)).toEqual([WP_VERSION_PINNED, WP_VERSION_LATEST, '7.1.5', '7.0.9', '6.9.12']);
    expect(opts[0].label).toBe('sites.wpVersionPinned:7.1.4');
    expect(opts[1].label).toBe('sites.wpVersionLatest:7.1.5');
    expect(opts.slice(2).every((o) => o.group === 'sites.wpVersionRecent')).toBe(true);
  });

  it("leaves out 'Latest' when wordpress.org's newest is the pinned release", () => {
    const same = { pinned: '7.1.4', latest: '7.1.4', versions: ['7.1.4', '7.0.9'] };
    expect(wordPressVersionOptions('7.1.4', same, t).map((o) => o.value)).toEqual([WP_VERSION_PINNED, '7.0.9']);
  });

  it('offers only the pinned release while loading, without support or offline', () => {
    expect(wordPressVersionOptions('7.1.4', null, t).map((o) => o.value)).toEqual([WP_VERSION_PINNED]);
    const offline = { pinned: '7.1.4', latest: null, versions: [], error: 'dns error' };
    expect(wordPressVersionOptions('7.1.4', offline, t).map((o) => o.value)).toEqual([WP_VERSION_PINNED]);
  });
});

describe('wordPressVersionSnapped', () => {
  it('falls back to the pinned release when the choice is no longer offered', () => {
    const offlineOpts = wordPressVersionOptions('7.1.4', { pinned: '7.1.4', latest: null, versions: [] }, t);
    expect(wordPressVersionSnapped('6.9.12', offlineOpts)).toBe(WP_VERSION_PINNED);
    expect(wordPressVersionSnapped(WP_VERSION_LATEST, offlineOpts)).toBe(WP_VERSION_PINNED);
    const onlineOpts = wordPressVersionOptions('7.1.4', online, t);
    expect(wordPressVersionSnapped('6.9.12', onlineOpts)).toBe('6.9.12');
    expect(wordPressVersionSnapped(WP_VERSION_LATEST, onlineOpts)).toBe(WP_VERSION_LATEST);
  });
});

describe('wordPressVersionParam / wordPressVersionShown', () => {
  it('sends nothing for the pinned release, so the engine default is unchanged', () => {
    expect(wordPressVersionParam(WP_VERSION_PINNED)).toBeUndefined();
    expect(wordPressVersionParam(WP_VERSION_LATEST)).toBe('latest');
    expect(wordPressVersionParam('6.9.12')).toBe('6.9.12');
  });

  it('names the version the note talks about', () => {
    expect(wordPressVersionShown(WP_VERSION_PINNED, '7.1.4', online)).toBe('7.1.4');
    expect(wordPressVersionShown(WP_VERSION_LATEST, '7.1.4', online)).toBe('7.1.5');
    expect(wordPressVersionShown(WP_VERSION_LATEST, '7.1.4', null)).toBe('7.1.4');
    expect(wordPressVersionShown('6.9.12', '7.1.4', online)).toBe('6.9.12');
  });
});
