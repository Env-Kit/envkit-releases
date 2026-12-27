// Servers → SSH as drawn: the session list (design S1) and the SFTP panel (S2), rendered to
// static markup with fixed data. No i18n bundle is loaded here, so text reads as its keys.
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it, vi } from 'vitest';
import type { SftpListing, SshSession } from '@shared/ssh';
import type { ServerSource } from '@/extensions/slots';
import type { ReadySession } from '@/lib/server-sources';

vi.mock('@/lib/envkit', () => ({ envkit: {} }));
vi.mock('@/lib/toast', () => ({ useToast: () => ({ error: () => {}, success: () => {} }) }));
// Its menu portals into document.body, which a static render has none of.
vi.mock('@/components/ui/OverflowMenu', () => ({ OverflowMenu: () => null }));

const { SessionList } = await import('../SessionList');
const { SftpView, moveTargetAt, rowTitle, visibleEntries } = await import('../SftpPanel');
const { resolveId } = await import('../PermissionsDialog');
const { activityOutcome } = await import('../AiActivity');
const { groupSessions } = await import('@/lib/ssh');

const sess = (p: Partial<SshSession>): SshSession => ({ id: p.name ?? 'x', name: 'x', host: 'h', port: 22, user: 'root', auth: 'envkit', favorite: false, followCwd: true, shellIntegration: true, hasPassword: false, hasPassphrase: false, aiAllowed: false, ...p });
const noop = () => {};
/** Ready servers as an extension's source gives them (extensions/slots.ts). */
const source: ServerSource = {
  id: 'cloud',
  name: 'Cloud',
  field: 'cloudId',
  titleKey: 'cloud.title',
  tagKey: 'cloud.tag',
  noteKey: 'cloud.note',
  Mark: () => null,
  Status: ({ status }) => createElement('i', null, status),
  load: async () => [],
  aiAllowed: () => [],
  setAi: async () => ({ enabled: true, mcpEnabled: true }),
  aiOffKey: 'cloud.aiOff',
};
const ready = (id: string, name: string, host: string, status: string | null = null): ReadySession => ({ id, name, host, status, source });

describe('session list', () => {
  const sessions = [
    sess({ id: 'a', name: 'acme-api', host: 'api.acme-corp.io', group: 'Client work', favorite: true, auth: 'keyFile' }),
    sess({ id: 'b', name: 'acme-db (bastion)', host: '10.0.4.12', port: 2222, group: 'Client work', auth: 'keyFile' }),
    sess({ id: 'c', name: 'raspberry-pi', host: 'pi.local', auth: 'password' }),
  ];
  const props = { now: Date.now(), busy: null, onConnect: noop, onConnectReady: noop, onEdit: noop, onDuplicate: noop, onDelete: noop, onFavorite: noop, onCopyCommand: noop };

  it('draws the ready servers, the groups and every session with its user@host:port', () => {
    const html = renderToStaticMarkup(
      createElement(SessionList, { ...props, groups: groupSessions(sessions, { kind: 'all' }, ''), ready: [ready('i-1', 'shop-prod', '203.0.113.41', 'running')] }),
    );
    expect(html).toContain('cloud.title');
    expect(html).toContain('cloud.note');
    expect(html).toContain('<i>running</i>');
    expect(html).toContain('root@203.0.113.41:22');
    expect(html).toContain('data-cloud="i-1"');
    expect(html).toContain('Client work');
    expect(html).toContain('ssh.ungrouped');
    expect(html).toContain('root@10.0.4.12:2222');
    expect(html).toContain('root@pi.local:22');
    expect(html).toContain('ssh.auth.keyFile');
    expect(html).toContain('ssh.auth.password');
    // The favorite's star is pressed, the others aren't.
    expect(html.match(/aria-pressed="true"/g)?.length).toBe(1);
    // Client work: the favorite first.
    expect(html.indexOf('acme-api')).toBeLessThan(html.indexOf('acme-db (bastion)'));
    expect(html).not.toContain('ssh.emptyTitle');
  });

  it('says how to start when there is nothing, with one button', () => {
    const html = renderToStaticMarkup(createElement(SessionList, { ...props, groups: [], onNew: () => {} }));
    expect(html).toContain('ssh.emptyTitle');
    expect(html).toContain('ssh.newSession');
  });
  it('offers importing an exported sessions file when there is nothing yet', () => {
    // With no sessions yet, the menu with Import was not shown, so one had to be
    // added by hand before a file could be imported.
    const html = renderToStaticMarkup(createElement(SessionList, { ...props, groups: [], onNew: noop, onImport: noop, onImportFile: noop }));
    expect(html).toContain('ssh.emptyTitle');
    expect(html).toContain('ssh.importConfig');
    expect(html).toContain('ssh.importFile');
  });

  it('marks the servers AI tools may use, and only those', () => {
    const html = renderToStaticMarkup(
      createElement(SessionList, {
        ...props,
        groups: groupSessions([sess({ id: 'a', name: 'allowed', aiAllowed: true }), sess({ id: 'b', name: 'private' })], { kind: 'all' }, ''),
        ready: [ready('i-1', 'cloud-on', '203.0.113.1'), ready('i-2', 'cloud-off', '203.0.113.2')],
        aiReady: (s) => s.id === 'i-1',
      }),
    );
    expect(html.match(/aria-label="ssh.ai.badge"/g)?.length).toBe(2);
    expect(html.indexOf('ssh.ai.badge')).toBeGreaterThan(html.indexOf('cloud-on'));
    expect(html.indexOf('ssh.ai.badge')).toBeLessThan(html.indexOf('cloud-off'));
  });

  it("says how an AI call ended (refusals apart from failures)", () => {
    const base = { at: '2026-11-26T10:00:00Z', server: 's1', name: 'prod', detail: 'uptime', durationMs: 12 };
    expect(activityOutcome({ ...base, tool: 'ssh_run', ok: true, exitCode: 0 })).toEqual({ key: 'ssh.ai.exit', tone: 'ok', exit: 0 });
    expect(activityOutcome({ ...base, tool: 'ssh_run', ok: true, exitCode: 2 }).tone).toBe('warn');
    expect(activityOutcome({ ...base, tool: 'ssh_run', ok: true, exitCode: null, timedOut: true }).key).toBe('ssh.ai.timedOut');
    expect(activityOutcome({ ...base, tool: 'ssh_run', ok: false, code: 'NOT_ALLOWED' }).key).toBe('ssh.ai.refused');
    expect(activityOutcome({ ...base, tool: 'ssh_write_file', ok: false, code: 'EXISTS' }).key).toBe('ssh.ai.failed');
    expect(activityOutcome({ ...base, tool: 'ssh_read_file', ok: true }).key).toBe('ssh.ai.done');
  });

  it('draws the drag grip, the drop line and the group drop targets only when the list can be reordered', () => {
    const groups = groupSessions(sessions, { kind: 'all' }, '');
    const on = renderToStaticMarkup(
      createElement(SessionList, { ...props, groups, reorder: { enabled: true, drag: { ids: ['c'], name: 'raspberry-pi', x: 0, y: 0, target: { kind: 'row', id: 'b', after: true } }, onPointerDown: noop, onKeyMove: noop } }),
    );
    expect(on.match(/class="ssh-grip"/g)?.length).toBe(3);
    expect(on).toContain('title="ssh.move.handle"');
    expect(on).toContain('data-drop-group="Client work"');
    expect(on).toContain('data-drop-group=""');
    expect(on).toContain('aria-keyshortcuts="Alt+ArrowUp Alt+ArrowDown"');
    expect(on).toMatch(/ssh-drop-after" data-session="b"/);
    expect(on).toMatch(/ssh-dragged" data-session="c"/);
    // A search or Favourites: no drop targets, the grip says why.
    const off = renderToStaticMarkup(createElement(SessionList, { ...props, groups, reorder: { enabled: false, drag: null, onPointerDown: noop, onKeyMove: noop } }));
    expect(off).not.toContain('data-drop-group');
    expect(off).not.toContain('aria-keyshortcuts');
    expect(off).toContain('title="ssh.move.handleOff"');
    // An envkitd without ssh.moveSessions: no grip at all.
    expect(renderToStaticMarkup(createElement(SessionList, { ...props, groups }))).not.toContain('ssh-grip');
  });

  // Manual test of 1.0.14: a narrow list hid the 4th cell, and the drag grip made that the host, so
  // the Host column read "Never".
  it('hides columns by class, the same one on the header and on every row', () => {
    const css = readFileSync(resolve(__dirname, '../../../styles/ssh.css'), 'utf8');
    expect(css).not.toMatch(/\.ssh-[sd]row[^{,]*>\s*:nth-child/);
    const hides = (col: string) => new RegExp(`\\.ssh-srow[^{}]*> \\.ssh-c-${col}[^{}]*\\{ display: none; \\}`).test(css);
    expect(['host', 'last', 'auth'].filter((c) => !hides(c))).toEqual([]);
    const html = renderToStaticMarkup(
      createElement(SessionList, {
        ...props,
        groups: groupSessions(sessions, { kind: 'all' }, ''),
        ready: [ready('i-1', 'shop-prod', '203.0.113.41')],
        reorder: { enabled: true, drag: null, onPointerDown: noop, onKeyMove: noop },
      }),
    );
    const cells = (col: string) => [...html.matchAll(new RegExp(`class="[^"]*ssh-c-${col}[^"]*">([^<]*)`, 'g'))].map((m) => m[1]);
    expect(cells('last')).toEqual(['ssh.col.last', '—', 'ssh.never', 'ssh.never', 'ssh.never']);
    expect(cells('host')).toEqual(['ssh.col.host', 'root@203.0.113.41:22', 'root@api.acme-corp.io:22', 'root@10.0.4.12:2222', 'root@pi.local:22']);
    expect(cells('auth')).toHaveLength(5);
  });

  it('says nothing matches when a search empties the list', () => {
    const html = renderToStaticMarkup(createElement(SessionList, { ...props, groups: [], filtered: true }));
    expect(html).toContain('ssh.noMatch');
    expect(html).not.toContain('ssh.emptyTitle');
  });
});

describe('SFTP panel', () => {
  const listing: SftpListing = {
    path: '/srv/envkit/shop',
    home: '/root',
    truncated: false,
    entries: [
      { name: 'storage-backup.tar.gz', kind: 'file', size: 25270118, mtime: 1764060000, perm: 0o644 },
      { name: 'releases', kind: 'dir', size: 4096, mtime: 1764060000, perm: 0o755 },
      { name: 'current', kind: 'link', size: 31, mtime: 1764060000, perm: 0o777, target: 'releases/20261125-100004', targetDir: true },
      { name: '.ssh-deploy', kind: 'dir', size: 4096, mtime: 1764060000, perm: 0o700 },
    ],
  };
  const base = {
    listing,
    loading: false,
    error: null,
    canFollow: true,
    showHidden: false,
    dropActive: false,
    dropTarget: null,
    lang: 'en',
    onNavigate: noop,
    onUp: noop,
    onRefresh: noop,
    onToggleFollow: noop,
    onOpen: noop,
    menuItems: [],
    onUploadClick: noop,
    dropHandlers: { onDragOver: noop, onDragLeave: noop, onDrop: noop },
    onRowDragOver: noop,
  };

  it('shows the followed folder as a breadcrumb with folders first and dotfiles hidden', () => {
    const html = renderToStaticMarkup(createElement(SftpView, { ...base, following: true }));
    expect(html).toContain('aria-pressed="true"');
    expect(html).toContain('ssh.following');
    expect(html).toContain('<span class="cur" aria-current="location">shop</span>');
    expect(html).toContain('>srv</button>');
    expect(html.indexOf('current')).toBeLessThan(html.indexOf('storage-backup.tar.gz'));
    expect(html.indexOf('releases')).toBeLessThan(html.indexOf('storage-backup.tar.gz'));
    expect(html).not.toContain('.ssh-deploy');
    expect(html).toContain('→ releases/20261125-100004');
    expect(html).toContain('24 MB');
  });

  it('draws the follow pill as icon + short label, full text and hint in the tooltip (no wrap)', () => {
    const html = renderToStaticMarkup(createElement(SftpView, { ...base, following: true }));
    const pill = html.match(/<button[^>]*class="ssh-follow on"[^>]*>(.*?)<\/button>/)?.[0] ?? '';
    expect(pill).toContain('aria-label="ssh.following"');
    expect(pill).toContain('title="ssh.following: ssh.followingHint"');
    expect(pill).toContain('<span class="ssh-follow-label">ssh.followingShort</span>');
    expect(html).toContain('class="ssh-sftp-meta"');
    const paused = renderToStaticMarkup(createElement(SftpView, { ...base, following: false }));
    expect(paused).toContain('ssh.followPausedShort');
  });

  it('says when following is paused, and that files need a connection', () => {
    const paused = renderToStaticMarkup(createElement(SftpView, { ...base, following: false, showHidden: true }));
    expect(paused).toContain('aria-pressed="false"');
    expect(paused).toContain('ssh.followPaused');
    expect(paused).toContain('.ssh-deploy');
    const offline = renderToStaticMarkup(createElement(SftpView, { ...base, listing: null, following: true, canFollow: false, error: 'ssh.sftpOffline' }));
    expect(offline).toContain('ssh.sftpOffline');
    expect(offline).not.toContain('ssh.following');
  });

  it('marks the selection, shows the count chip and the permissions column', () => {
    const html = renderToStaticMarkup(createElement(SftpView, { ...base, following: true, selection: new Set(['releases', 'storage-backup.tar.gz']), focusName: 'releases', showPerms: true, cutNames: new Set(['current']) }));
    expect(html).toContain('ssh.sel.count');
    expect(html).not.toContain('ssh.items');
    expect(html.match(/aria-selected="true"/g)?.length).toBe(2);
    expect(html).toContain('ssh.colPerms');
    expect(html).toContain('rw-r--r--');
    expect(html).toContain('rwxr-xr-x');
    expect(html).toMatch(/class="ssh-frow cut"/);
    // The focused row is the one tab stop; folders take a drop.
    expect(html.match(/tabindex="0"/g)?.length).toBe(1);
    expect(html).toContain('data-dropdir="/srv/envkit/shop/releases"');
    expect(html).toContain('data-dropdir="/srv/envkit"');
    const one = renderToStaticMarkup(createElement(SftpView, { ...base, following: true, selection: new Set(['releases']) }));
    expect(one).not.toContain('ssh.sel.count');
    expect(one).toContain('ssh.items');
    expect(one).not.toContain('ssh.colPerms');
  });

  it('filters the folder and says when nothing matches', () => {
    expect(visibleEntries(listing, true, 'REL').map((e) => e.name)).toEqual(['releases']);
    expect(visibleEntries(listing, false, null).map((e) => e.name)).toEqual(['current', 'releases', 'storage-backup.tar.gz']);
    const html = renderToStaticMarkup(createElement(SftpView, { ...base, following: true, filter: 'zzz' }));
    expect(html).toContain('ssh.noFilterMatch');
    expect(html).not.toContain('storage-backup');
  });

  it('tells a row its mode and owner, and where a drag may drop', () => {
    expect(rowTitle({ name: 'index.php', kind: 'file', size: 1, mtime: null, perm: 0o644, owner: 'www-data', group: 'www-data' })).toBe(['index.php', 'rw-r--r--  644', 'www-data:www-data'].join('\n'));
    expect(rowTitle({ name: 'x', kind: 'file', size: 1, mtime: null, perm: null, uid: 33, gid: 0 })).toBe(['x', '33:0'].join('\n'));
    expect(moveTargetAt('/srv/www/app', ['/srv/www/a.php'], '/srv/www')).toBe('/srv/www/app');
    expect(moveTargetAt('/srv/www', ['/srv/www/a.php'], '/srv/www')).toBeNull();
    expect(moveTargetAt('/srv/www/app', ['/srv/www/app'], '/srv/www')).toBeNull();
    expect(moveTargetAt('/srv/www/app/sub', ['/srv/www/app'], '/srv/www')).toBeNull();
    expect(moveTargetAt('/srv/www/app2', ['/srv/www/app'], '/srv/www')).toBe('/srv/www/app2');
    expect(moveTargetAt(null, [], '/')).toBeNull();
  });

  it('resolves an owner typed in the Permissions dialog', () => {
    const users = [{ name: 'root', id: 0 }, { name: 'www-data', id: 33 }];
    expect(resolveId('www-data', users)).toBe(33);
    expect(resolveId(' 1000 ', users)).toBe(1000);
    expect(resolveId('nobody', users)).toBeNull();
    expect(resolveId('', users)).toBeNull();
  });
});
