import { describe, expect, it } from 'vitest';
import { requiredCountdownRuns, updateNoticeHidden } from '../update-notice-visibility';

// #151: "Update ready — Later" did nothing. Later recorded the dismissal, but the modal
// only honoured it while the update was "available", so a downloaded one stayed up.
describe('updateNoticeHidden', () => {
  const base = { required: false, version: '0.33.0-beta.52', dismissed: '0.33.0-beta.52' };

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
