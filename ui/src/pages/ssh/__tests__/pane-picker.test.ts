import { describe, expect, it } from 'vitest';
import type { SshSession } from '@shared/ssh';
import { pickItems } from '../PanePicker';

const s = (id: string, name: string, lastConnected?: number, extra: Partial<SshSession> = {}): SshSession => ({ id, name, host: `${id}.example`, port: 22, user: 'root', auth: 'agent', lastConnected, ...extra }) as SshSession;

describe('split pane picker', () => {
  const sessions = [s('a', 'alpha', 10), s('b', 'beta', 30), s('c', 'gamma'), s('d', 'delta', 20, { port: 2222, group: 'Prod' })];

  it('puts the same server first, then the most recently used sessions', () => {
    const items = pickItems(sessions, '', { label: 'web-1', sub: 'root@web' });
    expect(items.map((x) => x.key)).toEqual(['same', 'b', 'd', 'a', 'c']);
    expect(items[2].sub).toBe('root@d.example:2222');
  });

  it('searches name, host, user and group; the same server only without a query', () => {
    expect(pickItems(sessions, 'prod', { label: 'x', sub: 'y' }).map((x) => x.key)).toEqual(['d']);
    expect(pickItems(sessions, 'C.EXAMPLE', null).map((x) => x.key)).toEqual(['c']);
    expect(pickItems(sessions, 'nothing', null)).toEqual([]);
  });

  it('lists at most 8', () => {
    const many = Array.from({ length: 20 }, (_, i) => s(`s${i}`, `n${i}`, i));
    expect(pickItems(many, '', { label: 'x', sub: 'y' })).toHaveLength(8);
    expect(pickItems(many, '', null)[0].key).toBe('s19');
  });
});
