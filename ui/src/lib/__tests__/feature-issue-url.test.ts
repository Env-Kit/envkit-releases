import { describe, expect, it, vi } from 'vitest';

vi.mock('../envkit', () => ({ envkit: {} }));
import { featureIssueUrl, featureRequestOff } from '../feature-issue-url';

// #231: with usage data off, "Request a feature" showed "Telemetry is disabled." and the text was
// stuck. It now offers a GitHub issue carrying what was typed.
describe('featureIssueUrl', () => {
  it('opens a new enhancement issue with the title and details filled in', () => {
    const u = new URL(featureIssueUrl('  FTP server & more ', 'Line 1\nLine 2 #x'));
    expect(`${u.origin}${u.pathname}`).toBe('https://github.com/Env-Kit/envkit-releases/issues/new');
    expect(u.searchParams.get('labels')).toBe('enhancement');
    expect(u.searchParams.get('title')).toBe('FTP server & more');
    expect(u.searchParams.get('body')).toBe('Line 1\nLine 2 #x');
  });
});

// 1.0.7 retest: with usage data off in Settings, the note and "Open on GitHub" showed only after
// a first Send. They now show when the dialog opens; the engine's answer stays the fallback.
describe('featureRequestOff', () => {
  it('is off as soon as Settings has usage data off', () => {
    expect(featureRequestOff({ telemetry: false }, false)).toBe(true);
  });
  it('is on while Settings has it on or unset and the engine has not refused', () => {
    expect(featureRequestOff({ telemetry: true }, false)).toBe(false);
    expect(featureRequestOff({}, false)).toBe(false);
    expect(featureRequestOff(undefined, false)).toBe(false);
    expect(featureRequestOff(null, false)).toBe(false);
  });
  it('follows the engine when it answers "Telemetry is disabled." (env or test build)', () => {
    expect(featureRequestOff({ telemetry: true }, true)).toBe(true);
    expect(featureRequestOff(undefined, true)).toBe(true);
  });
});
