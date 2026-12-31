import { describe, expect, it } from 'vitest';
import { requiredCountdownRuns, UPDATE_NOTICE_CHOICES, UPDATE_NOTICE_WEEK_MS, updateNoticeChoice, updateNoticeHidden } from '../update-notice-visibility';

const NOW = Date.UTC(2026, 11, 30, 12);
const HOUR = 60 * 60 * 1000;
const fresh = { choice: 'all', byHand: false, onScreen: false, lastShown: null, now: NOW } as const;

// #151: "Update ready — Later" did nothing. Later recorded the dismissal, but the modal
// only honoured it while the update was "available", so a downloaded one stayed up.
describe('updateNoticeHidden', () => {
  const base = { ...fresh, required: false, version: '0.33.0-beta.52', dismissed: '0.33.0-beta.52' };

  it('hides a downloaded update after Later', () => {
    expect(updateNoticeHidden({ ...base, state: 'downloaded' })).toBe(true);
  });

  it('hides an available update after Later', () => {
    expect(updateNoticeHidden({ ...base, state: 'available' })).toBe(true);
  });

  it('shows it again for a newer version than the one put off', () => {
    expect(updateNoticeHidden({ ...base, state: 'downloaded', version: '0.33.0-beta.53' })).toBe(false);
  });

  it('never hides a required update or a download in progress', () => {
    expect(updateNoticeHidden({ ...base, state: 'downloaded', required: true })).toBe(false);
    expect(updateNoticeHidden({ ...base, state: 'downloading', version: undefined })).toBe(false);
  });
});

// "Tell me about": every update / at most one a week / only required ones.
describe('updateNoticeHidden by choice', () => {
  const base = { ...fresh, required: false, state: 'available', version: '1.0.18', dismissed: null };
  const weekly = { ...base, choice: 'weekly' } as const;
  const longAgo = NOW - UPDATE_NOTICE_WEEK_MS;

  it('reads the saved choice, and anything else as every update', () => {
    for (const c of UPDATE_NOTICE_CHOICES) expect(updateNoticeChoice(c)).toBe(c);
    for (const v of [undefined, null, '', 'monthly', 7]) expect(updateNoticeChoice(v)).toBe('all');
  });

  it('a required update shows whatever is chosen, put off or shown a moment ago', () => {
    for (const choice of [...UPDATE_NOTICE_CHOICES, null])
      for (const state of ['available', 'downloading', 'downloaded', 'error'])
        expect(updateNoticeHidden({ ...base, choice, state, required: true, dismissed: '1.0.18', lastShown: NOW })).toBe(false);
  });

  it('every update: shown even right after another one', () => {
    expect(updateNoticeHidden({ ...base, lastShown: NOW - HOUR })).toBe(false);
  });

  it('only required: an optional one waits for the chip or the download the user starts', () => {
    expect(updateNoticeHidden({ ...base, choice: 'required' })).toBe(true);
    expect(updateNoticeHidden({ ...base, choice: 'required', state: 'downloaded' })).toBe(true);
    expect(updateNoticeHidden({ ...base, choice: 'required', byHand: true })).toBe(false);
  });

  it('once a week: shown the first time, then after a full week', () => {
    expect(updateNoticeHidden(weekly)).toBe(false);
    expect(updateNoticeHidden({ ...weekly, lastShown: NOW - HOUR })).toBe(true);
    expect(updateNoticeHidden({ ...weekly, lastShown: longAgo + 1 })).toBe(true);
    expect(updateNoticeHidden({ ...weekly, lastShown: longAgo })).toBe(false);
  });

  it('once a week: the notice that is up stays, and the chip opens one at any time', () => {
    expect(updateNoticeHidden({ ...weekly, lastShown: NOW, onScreen: true })).toBe(false);
    expect(updateNoticeHidden({ ...weekly, lastShown: NOW, byHand: true })).toBe(false);
  });

  it('once a week: a clock set back does not keep notices away', () => {
    expect(updateNoticeHidden({ ...weekly, lastShown: NOW + 1 })).toBe(false);
    expect(updateNoticeHidden({ ...weekly, lastShown: NOW + 52 * UPDATE_NOTICE_WEEK_MS })).toBe(false);
  });

  it('Later hides its version in every choice, also when a week is over', () => {
    for (const choice of UPDATE_NOTICE_CHOICES)
      expect(updateNoticeHidden({ ...base, choice, dismissed: '1.0.18', lastShown: longAgo })).toBe(true);
  });

  it('waits until the settings are read', () => {
    expect(updateNoticeHidden({ ...base, choice: null })).toBe(true);
  });
});

// A required update whose install failed (the dialog span on "Installing update")
// must not restart into the same failure every minute.
describe('requiredCountdownRuns', () => {
  const base = { required: true, state: 'downloaded', version: '0.34.0-beta.6', installing: false, failedInstall: null };

  it('counts down for a required, downloaded update', () => {
    expect(requiredCountdownRuns(base)).toBe(true);
  });

  it('not while installing, not for an optional update, not before the download', () => {
    expect(requiredCountdownRuns({ ...base, installing: true })).toBe(false);
    expect(requiredCountdownRuns({ ...base, required: false })).toBe(false);
    expect(requiredCountdownRuns({ ...base, state: 'downloading' })).toBe(false);
    expect(requiredCountdownRuns({ ...base, state: 'error' })).toBe(false);
  });

  it('not again for the release whose install failed, but for a newer one', () => {
    expect(requiredCountdownRuns({ ...base, failedInstall: '0.34.0-beta.6' })).toBe(false);
    expect(requiredCountdownRuns({ ...base, failedInstall: '0.34.0-beta.5' })).toBe(true);
  });
});
