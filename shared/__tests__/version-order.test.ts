// One version order for envkitd (installer.rs numeric_key: the same table is in its unit test), the
// renderer (shared/version-order.ts) and the Tauri bridge (envkit-bridge.js versionAbove, read
// from the file itself so it can't drift).
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';
import { compareVersions, isPrerelease, versionAbove } from '../version-order';

const ORDER = ['8.6.0-dev', '8.6.0alpha1', '8.6.0alpha2', '8.6.0beta1', '8.6.0RC1', '8.6.0RC2', '8.6.0', '8.6.0-1', '8.6.1', '8.10.0', '10.11.19', '11.8.9'];

function bridgeVersionAbove(): (a: unknown, b: unknown) => boolean {
  const src = readFileSync(resolve(__dirname, '../../desktop/bridge/envkit-bridge.js'), 'utf8');
  const start = src.indexOf('  function versionKey(v) {');
  const end = src.indexOf('  function uiStatus(', start);
  expect(start).toBeGreaterThan(0);
  // eslint-disable-next-line @typescript-eslint/no-implied-eval
  return new Function(`${src.slice(start, end)}; return versionAbove;`)() as (a: unknown, b: unknown) => boolean;
}

describe('version order', () => {
  it('ranks numbers, then alpha < beta < RC < final < a -N rebuild', () => {
    const shuffled = [...ORDER].reverse();
    expect(shuffled.sort(compareVersions)).toEqual(ORDER);
    for (let i = 0; i + 1 < ORDER.length; i += 1) {
      expect(compareVersions(ORDER[i], ORDER[i + 1])).toBeLessThan(0);
      expect(versionAbove(ORDER[i + 1], ORDER[i])).toBe(true);
      expect(versionAbove(ORDER[i], ORDER[i + 1])).toBe(false);
    }
    expect(compareVersions('8.6', '8.6.0')).toBe(0);
    expect(compareVersions('v26.4.0', '26.4.0')).toBe(0);
    expect(compareVersions('1.0.0-beta.2', '1.0.0-beta.10')).toBeLessThan(0);
    expect(compareVersions('3.6.0alpha2-dev', '3.6.0beta1')).toBeLessThan(0);
  });

  it('knows a prerelease from a final or a rebuild', () => {
    expect(['8.6.0RC1', '3.6.0alpha2-dev', '6.3.0RC2', '1.0.0-beta.2'].every(isPrerelease)).toBe(true);
    expect(['8.6.0', '8.4.27-1', 'v26.4.0'].some(isPrerelease)).toBe(false);
  });

  it('is never above for a version that is not a number', () => {
    expect(versionAbove('latest', '1.0.0')).toBe(false);
    expect(versionAbove('1.0.0', 'RELEASE.2025-09-07T16-13-09Z')).toBe(false);
  });

  it('the bridge answers the same as the renderer', () => {
    const above = bridgeVersionAbove();
    for (const a of ORDER) {
      for (const b of ORDER) {
        expect(above(a, b), `${a} > ${b}`).toBe(versionAbove(a, b));
      }
    }
    expect(above('latest', '1.0.0')).toBe(false);
    expect(above(undefined, '1.0.0')).toBe(false);
  });
});
