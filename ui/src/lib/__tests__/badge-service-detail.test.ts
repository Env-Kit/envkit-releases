import { describe, expect, it } from 'vitest';
import type { TFunction } from 'i18next';
import { badgeForServiceDetail } from '@/lib/badge';
import type { RuntimeService } from '@/lib/types';

const t = ((k: string) => k) as unknown as TFunction;
const rt = (state: RuntimeService['state']) => ({ name: 'ftp', state }) as RuntimeService;

describe('badgeForServiceDetail', () => {
  it('says the state of the service, whatever version is picked in the list', () => {
    expect(badgeForServiceDetail(rt('running'), t, { installed: true }).state).toBe('running');
    expect(badgeForServiceDetail(rt('stopped'), t, { installed: true }).state).toBe('stopped');
  });

  it('not installed, and installed without an active version, are two things', () => {
    expect(badgeForServiceDetail(rt('stopped'), t, { installed: false })).toEqual({ state: 'notSetUp', label: 'serviceDetail.notInstalled' });
    expect(badgeForServiceDetail(rt('stopped'), t, { installed: false, idle: true })).toEqual({ state: 'notSetUp', label: 'serviceDetail.noVersionActive' });
  });
});

describe('badgeForServiceDetail failed state (same as the Services card)', () => {
  it("reads the engine's error state, not only a caught start error", () => {
    expect(badgeForServiceDetail(rt('error'), t, { installed: true })).toEqual({ state: 'error', label: 'services.status.failed' });
    expect(badgeForServiceDetail(rt('stopped'), t, { installed: true, error: true }).state).toBe('error');
  });
  it('a service that runs now is running, whatever an earlier start said', () => {
    expect(badgeForServiceDetail(rt('running'), t, { installed: true, error: true }).state).toBe('running');
  });
});
