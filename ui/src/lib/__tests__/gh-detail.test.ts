import { describe, expect, it } from 'vitest';
import type { TFunction } from 'i18next';
import type { GhInfo } from '@shared/ipc';
import { ghDetail } from '../gh-detail';

const t = ((key: string, o?: { version?: string }) =>
  `${key.split('.').pop()}${o?.version ? ` ${o.version}` : ''}`) as unknown as TFunction;
const gh = (o: Partial<GhInfo>): GhInfo => ({
  installed: true, dir: '', ghExe: '', source: 'bundled', version: '2.108.0', bundledVersion: '2.108.0', updateAvailable: false, ...o,
});

describe('GitHub CLI row detail', () => {
  it('shows the version', () => expect(ghDetail(t, gh({}))).toBe('gitVersion 2.108.0'));
  it('shows the version it has and the one it can update to', () =>
    expect(ghDetail(t, gh({ version: '2.95.0', updateAvailable: true }))).toBe('gitVersion 2.95.0 · gitUpdateAvailable 2.108.0'));
  it("names a gh the user installed, with its version", () =>
    expect(ghDetail(t, gh({ source: 'system', version: '2.90.1' }))).toBe('gitVersion 2.90.1 · gitSystemInstall'));
  it('says nothing when it is missing or not read', () => {
    expect(ghDetail(t, gh({ installed: false, version: null }))).toBeUndefined();
    expect(ghDetail(t, gh({ version: null }))).toBeUndefined();
    expect(ghDetail(t, undefined)).toBeUndefined();
  });
});
