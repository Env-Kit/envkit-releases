import { describe, expect, it } from 'vitest';
import type { SftpEntry, SshSession, SshTabView } from '@shared/ssh';
import { agoParts, breadcrumbs, jumpCandidates, jumpChain, etaSeconds, followReducer, formatSize, groupSessions, joinPath, parentPath, parseQuickConnect, pendingTab, permString, recentSessions, sortEntries, sshTabs, targetLabel, type FollowState } from '../ssh';

const sess = (p: Partial<SshSession>): SshSession => ({ id: p.name ?? 'x', name: 'x', host: 'h', port: 22, user: 'root', auth: 'envkit', favorite: false, followCwd: true, shellIntegration: true, hasPassword: false, hasPassphrase: false, aiAllowed: false, ...p });

describe('quick connect', () => {
  it('defaults to root and port 22', () => {
    expect(parseQuickConnect('203.0.113.41')).toEqual({ user: 'root', host: '203.0.113.41', port: 22 });
    expect(parseQuickConnect(' deploy@shop.example.com:2222 ')).toEqual({ user: 'deploy', host: 'shop.example.com', port: 2222 });
    expect(parseQuickConnect('ssh://root@pi.local')).toEqual({ user: 'root', host: 'pi.local', port: 22 });
    expect(parseQuickConnect('[2001:db8::1]:2200')).toEqual({ user: 'root', host: '2001:db8::1', port: 2200 });
  });

  it('refuses what ssh would read as an option or a second word', () => {
    for (const bad of ['', '-oProxyCommand=x', 'a b', 'root@', 'root@host:0', 'root@host:70000', '-x@host', 'host:abc']) {
      expect(parseQuickConnect(bad), bad).toBeNull();
    }
  });

  it('labels a target the way the status bar shows it', () => {
    expect(targetLabel({ user: 'root', host: '203.0.113.41', port: 22 })).toBe('root@203.0.113.41:22');
    expect(targetLabel({ user: 'root', host: '2001:db8::1', port: 22 })).toBe('root@[2001:db8::1]:22');
  });
});

describe('session list', () => {
  const all = [
    sess({ id: '1', name: 'acme-api', group: 'Client work', favorite: true, lastConnected: 100 }),
    sess({ id: '2', name: 'northwind', group: 'Client work' }),
    sess({ id: '3', name: 'homelab', group: 'Personal', lastConnected: 300 }),
    sess({ id: '4', name: 'Zeta', host: '10.0.0.9' }),
    sess({ id: '5', name: 'alpha' }),
  ];

  it('groups A–Z with the ungrouped last and favorites first', () => {
    const g = groupSessions(all, { kind: 'all' }, '');
    expect(g.map((x) => x.group)).toEqual(['Client work', 'Personal', null]);
    expect(g[0].sessions.map((s) => s.name)).toEqual(['acme-api', 'northwind']);
    expect(g[2].sessions.map((s) => s.name)).toEqual(['alpha', 'Zeta']);
  });

  it('filters by favorites, group and search', () => {
    expect(groupSessions(all, { kind: 'favorites' }, '').flatMap((x) => x.sessions.map((s) => s.id))).toEqual(['1']);
    expect(groupSessions(all, { kind: 'group', group: 'Personal' }, '').flatMap((x) => x.sessions.map((s) => s.id))).toEqual(['3']);
    expect(groupSessions(all, { kind: 'all' }, '10.0.0').flatMap((x) => x.sessions.map((s) => s.id))).toEqual(['4']);
    expect(groupSessions(all, { kind: 'source', id: 'cloud' }, '')).toEqual([]);
    expect(groupSessions(all, { kind: 'view', id: 'reports' }, '')).toEqual([]);
  });

  it('lists the recent ones newest first', () => {
    expect(recentSessions(all).map((s) => s.id)).toEqual(['3', '1']);
  });

  it('says how long ago', () => {
    expect(agoParts(undefined, 0)).toBeNull();
    expect(agoParts(1000, 1000_000 + 30_000)).toEqual(['ssh.ago.now', 0]);
    expect(agoParts(1000, (1000 + 12 * 60) * 1000)).toEqual(['ssh.ago.min', 12]);
    expect(agoParts(1000, (1000 + 3 * 3600) * 1000)).toEqual(['ssh.ago.hour', 3]);
    expect(agoParts(1000, (1000 + 2 * 86400) * 1000)).toEqual(['ssh.ago.day', 2]);
  });
});

describe('the SFTP panel follows the terminal folder', () => {
  const start: FollowState = { following: true, path: null };

  it('moves with the terminal while following', () => {
    let s = followReducer(start, { type: 'cwd', cwd: '/srv' });
    expect(s).toEqual({ following: true, path: '/srv' });
    s = followReducer(s, { type: 'cwd', cwd: '/srv/envkit/shop' });
    expect(s.path).toBe('/srv/envkit/shop');
    // The same folder again (another prompt): no new listing.
    expect(followReducer(s, { type: 'cwd', cwd: '/srv/envkit/shop' })).toBe(s);
  });

  it('pauses when the user browses, and stays put while the terminal moves', () => {
    let s = followReducer({ following: true, path: '/srv' }, { type: 'browse', path: '/etc/nginx' });
    expect(s).toEqual({ following: false, path: '/etc/nginx' });
    s = followReducer(s, { type: 'cwd', cwd: '/var/log' });
    expect(s.path).toBe('/etc/nginx');
  });

  it('follows again from the chip, jumping to the terminal folder', () => {
    const s = followReducer({ following: false, path: '/etc' }, { type: 'follow', cwd: '/var/log' });
    expect(s).toEqual({ following: true, path: '/var/log' });
    expect(followReducer(s, { type: 'pause' })).toEqual({ following: false, path: '/var/log' });
    // Unknown terminal folder: following turns on where the panel is.
    expect(followReducer({ following: false, path: '/etc' }, { type: 'follow', cwd: null })).toEqual({ following: true, path: '/etc' });
  });
});

describe('remote paths and file rows', () => {
  it('breadcrumbs, join, parent', () => {
    expect(breadcrumbs('/srv/envkit/shop')).toEqual([
      { name: '/', path: '/' },
      { name: 'srv', path: '/srv' },
      { name: 'envkit', path: '/srv/envkit' },
      { name: 'shop', path: '/srv/envkit/shop' },
    ]);
    expect(breadcrumbs('/')).toEqual([{ name: '/', path: '/' }]);
    expect(joinPath('/srv/', 'www')).toBe('/srv/www');
    expect(joinPath('/', 'etc')).toBe('/etc');
    expect(parentPath('/srv/www')).toBe('/srv');
    expect(parentPath('/srv')).toBe('/');
    expect(parentPath('/')).toBeNull();
  });

  it('sorts folders (and links to folders) first, hides dotfiles unless asked', () => {
    const e = (name: string, kind: SftpEntry['kind'], targetDir?: boolean): SftpEntry => ({ name, kind, size: 0, mtime: null, perm: null, targetDir });
    const list = [e('zeta.txt', 'file'), e('.env', 'file'), e('releases', 'dir'), e('current', 'link', true), e('a.log', 'file'), e('file10', 'file'), e('file9', 'file')];
    expect(sortEntries(list, false).map((x) => x.name)).toEqual(['current', 'releases', 'a.log', 'file9', 'file10', 'zeta.txt']);
    expect(sortEntries(list, true).map((x) => x.name)).toContain('.env');
  });

  it('permissions, sizes, time left', () => {
    expect(permString(0o755)).toBe('rwxr-xr-x');
    expect(permString(0o640)).toBe('rw-r-----');
    expect(permString(null)).toBe('');
    expect(formatSize(612)).toBe('612 B');
    expect(formatSize(17.8 * 1024)).toBe('18 KB');
    expect(formatSize(24.1 * 1024 * 1024)).toBe('24 MB');
    expect(formatSize(1.5 * 1024 * 1024)).toBe('1.5 MB');
    expect(etaSeconds(100, 40, 20)).toBe(3);
    expect(etaSeconds(100, 100, 20)).toBeNull();
    expect(etaSeconds(100, 0, 0)).toBeNull();
  });
});

describe('open tabs store', () => {
  const view = (tab: string): SshTabView => pendingTab(tab, { name: tab, host: 'h', port: 22, user: 'root', auth: 'envkit' });

  it('keeps the front tab, and picks a neighbour when it closes', () => {
    sshTabs.replace([]);
    sshTabs.upsert(view('t1'), true);
    sshTabs.upsert(view('t2'), true);
    sshTabs.upsert(view('t3'));
    expect(sshTabs.get().active).toBe('t2');
    sshTabs.patch('t2', { cwd: '/srv' });
    expect(sshTabs.get().tabs.find((t) => t.tab === 't2')?.cwd).toBe('/srv');
    sshTabs.remove('t2');
    expect(sshTabs.get().active).toBe('t3');
    // The daemon's list after a reload: the front tab stays when it still exists.
    sshTabs.replace([view('t1'), view('t3')]);
    expect(sshTabs.get().active).toBe('t3');
    sshTabs.replace([view('t1')]);
    expect(sshTabs.get().active).toBeNull();
  });
});

describe('jump hosts', () => {
  const all = [
    { id: 'a', name: 'bastion' },
    { id: 'b', name: 'inner', jumpId: 'a' },
    { id: 'c', name: 'db', jumpId: 'b' },
    { id: 'd', name: 'orphan', jumpId: 'gone' },
    { id: 'e', name: 'plain' },
  ];
  it('follows the chain outermost first', () => {
    expect(jumpChain(all, 'c')?.map((s) => s.name)).toEqual(['bastion', 'inner']);
    expect(jumpChain(all, 'a')).toEqual([]);
    expect(jumpChain(all, 'd')).toBeNull();
    expect(jumpChain([{ id: 'x', jumpId: 'y' }, { id: 'y', jumpId: 'x' }], 'x')).toBeNull();
  });
  it('offers no loop, no self, no broken or too long chain', () => {
    // b can't go through c (c connects through b), nor itself; the orphan's chain is broken.
    expect(jumpCandidates(all, 'b').map((s) => s.id)).toEqual(['a', 'e']);
    expect(jumpCandidates(all, '').map((s) => s.id)).toEqual(['a', 'b', 'c', 'e']);
    const long = [{ id: 'h1' }, { id: 'h2', jumpId: 'h1' }, { id: 'h3', jumpId: 'h2' }, { id: 'h4', jumpId: 'h3' }, { id: 'h5', jumpId: 'h4' }];
    // h5 already has 4 jump hosts in front: one more would be a fifth.
    expect(jumpCandidates(long, '').map((s) => s.id)).toEqual(['h1', 'h2', 'h3', 'h4']);
  });
});
