import { describe, expect, it } from 'vitest';
import { phpVersionStatus } from '../php-version-status';
import type { Status } from '../types';

// "multi php not working it says another php version
// started but not working" — Start PHP 8.5.12 reported completed, the row stayed Stopped
// ("stopped manually — sites still point at this version").
const status = (services: Status['services']): Status => ({ services, bundledServices: [], sites: [] }) as unknown as Status;

describe('phpVersionStatus', () => {
  it('finds the new app pool, which the bridge names php-<version>', () => {
    const st = status([
      { name: 'php-fpm', state: 'running', port: '9000' },
      { name: 'php-8.5.12', state: 'running', port: '9085', kind: 'php-isolated', version: '8.5.12' },
    ]);
    expect(phpVersionStatus(st, '8.5.12')).toMatchObject({ state: 'running', port: '9085' });
  });

  it('still finds the classic pool named php-fpm-<version>', () => {
    const st = status([{ name: 'php-fpm-8.1.34', state: 'running', kind: 'php-isolated', version: '8.1.34' }]);
    expect(phpVersionStatus(st, '8.1.34').state).toBe('running');
  });

  it('matches a php-isolated entry by its version', () => {
    const st = status([{ name: 'php-8.5', state: 'running', kind: 'php-isolated', version: '8.5.12' }]);
    expect(phpVersionStatus(st, '8.5.12').state).toBe('running');
  });

  it('is stopped when the version has no entry', () => {
    expect(phpVersionStatus(status([{ name: 'php-8.4.27', state: 'running' }]), '8.5.12').state).toBe('stopped');
    expect(phpVersionStatus(null, '8.5.12').state).toBe('stopped');
  });
});
