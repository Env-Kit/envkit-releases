import { describe, expect, it, vi } from 'vitest';
import type { TFunction } from 'i18next';
import { idleCandidates, newestFirst, versionNames } from '@/lib/idle-versions';
import type { BundledService } from '@/lib/types';
import { notReadyText, serverLogoId, serverStatus, type DbServer } from '@/pages/databases/server-actions';

vi.mock('@/lib/envkit', () => ({ envkit: { platform: 'win32' } }));

const svc = (id: string, installed: boolean) => ({ id, name: id, installed }) as BundledService;
const t = ((k: string, o?: Record<string, unknown>) => (o ? `${k} ${Object.values(o).join(' ')}` : k)) as unknown as TFunction;

describe('installed versions while none is active', () => {
  it('asks only about services that keep versions side by side and have no active one', () => {
    expect(idleCandidates([svc('mysql', false), svc('postgres', true), svc('redis', false), svc('mongodb', false)])).toEqual(['mysql', 'mongodb']);
  });

  it('offers the newest by number, under its own engine name', () => {
    expect(newestFirst(['8.4.3', '11.8.10', '11.4.9'])).toEqual(['11.8.10', '11.4.9', '8.4.3']);
    expect(versionNames('mysql', 'MariaDB', ['11.8.10', '8.4.3'])).toBe('MariaDB 11.8.10, MySQL 8.4.3');
    expect(versionNames('postgres', 'PostgreSQL', ['18.4'])).toBe('PostgreSQL 18.4');
  });

  it('Databases names them instead of "Not installed"', () => {
    const server = { engine: 'mysql', label: 'MySQL / MariaDB', installed: false, running: false } as DbServer;
    expect(serverStatus(server, t).label).toBe('common.notInstalled');
    const idle = { ...server, idle: ['8.4.3'] };
    expect(serverStatus(idle, t).label).toBe('serviceDetail.noVersionActive');
    expect(notReadyText(idle, t)).toContain('MySQL 8.4.3');
    expect(serverLogoId(idle)).toBe('mysql-oracle');
  });
});
