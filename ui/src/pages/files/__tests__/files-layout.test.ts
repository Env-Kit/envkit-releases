// The Files page's layout: the connections rail, the server alone vs. next to this
// computer, the tabs, and the shared list's column headers (also in the Servers SFTP panel).
// Static markup with fixed data; no i18n bundle, so text reads as its keys.
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it, vi } from 'vitest';
import type { FilesConnView, StorageConn } from '@shared/files';
import type { SftpListing, SshSession } from '@shared/ssh';

vi.mock('@/lib/envkit', () => ({ envkit: { platform: 'darwin', files: {}, dialog: {} } }));
vi.mock('@/lib/toast', () => ({ useToast: () => ({ error: () => {}, success: () => {} }) }));
// Menus portal into document.body, which a static render has none of: only a custom trigger draws.
vi.mock('@/components/ui/OverflowMenu', () => ({
  OverflowMenu: (p: { renderTrigger?: (t: object) => unknown }) => (p.renderTrigger ? p.renderTrigger({ ref: null, 'aria-haspopup': 'menu', 'aria-expanded': false, onClick: () => {} }) : null),
}));

const { ConnSidebar, connStateKey } = await import('../ConnSidebar');
const { ConnectState } = await import('../ConnectCards');
const { isBucketList } = await import('@/lib/files');
const { Commander } = await import('../Commander');
const { openTab, afterClose, sshSource, storageSource } = await import('../FilesPage');
const { storageSub, NEW_KINDS } = await import('../ConnSidebar');
const { presetInfo, r2Account, cleanS3Host, isLoopback } = await import('../s3-presets');
const { FileList } = await import('@/components/files/FileList');
const { SftpView } = await import('@/pages/ssh/SftpPanel');
const { defaultColumns, moveColumn, toggleColumn, setColumnWidth } = await import('@/lib/file-columns');

const noop = () => {};
const sess = (p: Partial<SshSession>): SshSession => ({ id: p.name ?? 'x', name: 'x', host: 'h', port: 22, user: 'root', auth: 'envkit', favorite: false, followCwd: true, shellIntegration: true, hasPassword: false, hasPassphrase: false, aiAllowed: false, ...p });
const sessions = [
  sess({ id: 'a', name: 'acme-api', host: 'api.acme.io', group: 'Client work', env: 'production' }),
  sess({ id: 'b', name: 'acme-db', host: '10.0.4.12', group: 'Client work', jumpId: 'a' }),
  sess({ id: 'c', name: 'raspberry-pi', host: 'pi.local' }),
];
const envs = [{ id: 'production', name: 'Production', color: '#ef4444', warn: true, builtin: true }];
const view = (id: string, phase: FilesConnView['state']['phase']): FilesConnView => ({ conn: `ssh:${id}`, sessionId: id, name: id, host: 'h', port: 22, user: 'root', state: { phase } as FilesConnView['state'], via: [], home: '/root' });

const ftp = (p: Partial<StorageConn>): StorageConn => ({ id: 'f1', conn: 'ftp:f1', name: 'Shop FTP', kind: 'ftp', host: 'ftp.shop.com', port: 0, user: 'deploy', root: '', tls: 'explicit', passive: true, hasSecret: true, ...p });

describe('connections rail', () => {
  const base = { sessions, storage: [] as StorageConn[], envs, conns: [view('a', 'connected'), view('c', 'failed')], recent: [], bookmarks: [], activeId: 'a', openIds: new Set(['a']), loaded: true, showLocal: false, onToggleLocal: noop, onOpen: noop, onOpenLocal: noop, onRemoveBookmark: noop, onNew: noop, onEditStorage: noop, onDuplicateStorage: noop, onDeleteStorage: noop };

  it('lists the servers grouped like Servers, with env chips, "via" jump hosts and a + menu', () => {
    const html = renderToStaticMarkup(createElement(ConnSidebar, base));
    expect(html).toContain('aria-label="files.store.addMenu"');
    expect(html).toContain('aria-haspopup="menu"');
    expect(html).toContain('Client work');
    expect(html).toContain('ssh.ungrouped');
    expect(html).toContain('Production');
    expect(html).toContain('ssh.jump.via');
    expect(html.indexOf('acme-api')).toBeLessThan(html.indexOf('raspberry-pi'));
    // The picked one is marked, its state is said in words (not by the dot alone).
    expect(html.match(/aria-current="true"/g)?.length).toBe(1);
    expect(html).toContain('files.side.state.connected');
    expect(html).toContain('files.side.state.failed');
    expect(html).toContain('files.side.showLocal');
  });

  it('offers to add a connection when there is none', () => {
    const html = renderToStaticMarkup(createElement(ConnSidebar, { ...base, sessions: [], activeId: null, openIds: new Set<string>() }));
    expect(html).toContain('files.side.none');
    expect(html.match(/files\.store\.addMenu/g)?.length).toBeGreaterThanOrEqual(2);
  });

  it('lists storage connections in their own group, plain FTP marked', () => {
    const storage = [ftp({}), ftp({ id: 'f2', conn: 'ftp:f2', name: 'Old host', tls: 'none', port: 2121, user: '' })];
    const conns = [...base.conns, { ...view('x', 'connected'), conn: 'ftp:f1', sessionId: 'ftp:f1', kind: 'ftp' as const }];
    const html = renderToStaticMarkup(createElement(ConnSidebar, { ...base, storage, conns, activeId: 'ftp:f1' }));
    expect(html).toContain('files.store.group');
    expect(html.indexOf('raspberry-pi')).toBeLessThan(html.indexOf('Shop FTP'));
    expect(html).toContain('deploy@ftp.shop.com');
    expect(html).toContain('ftp.shop.com:2121');
    expect(html.match(/files\.store\.plainChip/g)?.length).toBe(1);
    expect(html.match(/aria-current="true"/g)?.length).toBe(1);
    // Only storage: the rail is not empty.
    const only = renderToStaticMarkup(createElement(ConnSidebar, { ...base, sessions: [], storage, activeId: null }));
    expect(only).not.toContain('files.side.none');
  });

  it('writes a storage address with the port only when it is not the default', () => {
    expect(storageSub(ftp({}))).toBe('deploy@ftp.shop.com');
    expect(storageSub(ftp({ tls: 'implicit', port: 990 }))).toBe('deploy@ftp.shop.com');
    expect(storageSub(ftp({ port: 21, tls: 'implicit' }))).toBe('deploy@ftp.shop.com:21');
    expect(storageSource(ftp({ tls: 'none' }))).toMatchObject({ key: 'ftp:f1', conn: 'ftp:f1', ssh: false, insecure: true, icon: 'network' });
    expect(sshSource(sessions[0])).toMatchObject({ key: 'a', conn: 'ssh:a', ssh: true, sub: 'root@api.acme.io' });
    // S3: the access key stays out; the bucket shows; plain HTTP is flagged unless it is this computer.
    const s3 = (o: Partial<StorageConn>) => ftp({ id: 's1', conn: 's3:s1', kind: 's3', host: 's3.eu-west-1.amazonaws.com', user: 'AKIA', port: 0, ...o });
    expect(storageSub(s3({ root: '/media/img' }))).toBe('s3.eu-west-1.amazonaws.com/media/img');
    expect(storageSub(s3({ host: '127.0.0.1', port: 9000, insecureHttp: true }))).toBe('127.0.0.1:9000');
    expect(storageSource(s3({}))).toMatchObject({ icon: 'box', insecure: false });
    expect(storageSource(s3({ host: '127.0.0.1', insecureHttp: true })).insecure).toBe(false);
    expect(storageSource(s3({ host: 'nas.lan', insecureHttp: true })).insecure).toBe(true);
  });

  it('knows the S3 providers', () => {
    expect(NEW_KINDS).toEqual(['ssh', 'ftp', 's3']);
    expect(presetInfo('aws').endpoint!('eu-central-1', '')).toBe('s3.eu-central-1.amazonaws.com');
    expect(presetInfo('r2').endpoint!('auto', 'abc')).toBe('abc.r2.cloudflarestorage.com');
    expect(presetInfo('spaces').endpoint!('fra1', '')).toBe('fra1.digitaloceanspaces.com');
    expect(presetInfo('local-silo').id).toBe('minio');
    expect(presetInfo(undefined).id).toBe('custom');
    expect(r2Account('0123456789abcdef0123456789abcdef.r2.cloudflarestorage.com')).toBe('0123456789abcdef0123456789abcdef');
    expect(cleanS3Host('http://nas.lan:9000/')).toEqual({ host: 'nas.lan:9000', http: true });
    expect(isLoopback('localhost')).toBe(true);
    expect(isLoopback('10.0.0.2')).toBe(false);
  });

  it('reads a connection state as a word', () => {
    expect(connStateKey(view('a', 'authenticating'))).toBe('connecting');
    expect(connStateKey(view('a', 'closed'))).toBeNull();
    expect(connStateKey(undefined)).toBeNull();
  });
});

describe('tabs', () => {
  it('opens a server once, as a new tab at the end; a folder asked restarts its tab', () => {
    let tabs = openTab([], 'a');
    tabs = openTab(tabs, 'b', '/srv');
    expect(tabs.map((t) => t.sessionId)).toEqual(['a', 'b']);
    expect(openTab(tabs, 'a')).toBe(tabs);
    const again = openTab(tabs, 'b', '/var/www');
    expect(again[1]).toEqual({ sessionId: 'b', path: '/var/www', localPath: null, n: 1 });
  });

  it('shows the next tab after closing the shown one, else keeps the shown one', () => {
    const tabs = ['a', 'b', 'c'].map((id) => ({ sessionId: id, path: null, localPath: null, n: 0 }));
    expect(afterClose(tabs, 'b', 'b')).toBe('c');
    expect(afterClose(tabs, 'c', 'c')).toBe('b');
    expect(afterClose(tabs, 'a', 'c')).toBe('c');
    expect(afterClose([tabs[0]], 'a', 'a')).toBeNull();
  });
});

describe('the server alone or next to this computer', () => {
  const props = {
    source: sshSource(sessions[0]),
    view: view('a', 'connected'),
    env: null,
    roots: { home: '/Users/me', roots: [{ name: '/', path: '/' }], sep: '/' },
    jobs: [],
    startPath: null,
    bookmarks: [],
    onBookmarks: noop,
    columns: defaultColumns(),
    onColumns: noop,
    onJobsChanged: noop,
    onQueueOpen: noop,
  };
  it('draws one pane, with Upload and Download, when this computer is hidden', () => {
    const html = renderToStaticMarkup(createElement(Commander, { ...props, showLocal: false }));
    expect(html.match(/class="fv-pane[ "]/g)?.length).toBe(1);
    expect(html).toContain('fv-panes single');
    expect(html).toContain('files.download');
    expect(html).not.toContain('files.thisComputer');
  });

  it('names Download for screen readers also when a narrow pane hides its text', () => {
    const html = renderToStaticMarkup(createElement(Commander, { ...props, showLocal: true }));
    expect(html).toMatch(/<button[^>]*aria-label="files\.download"/);
    // Every toolbar button has a name.
    const bars = html.split('role="toolbar"').slice(1).map((x) => x.slice(0, x.indexOf('</div>')));
    expect(bars.length).toBe(2);
    for (const b of bars.flatMap((x) => x.match(/<button[^>]*>/g) ?? [])) expect(b).toMatch(/aria-label="[^"]+"/);
  });

  it('puts this computer back on the left with the switch on', () => {
    const html = renderToStaticMarkup(createElement(Commander, { ...props, showLocal: true }));
    expect(html.match(/class="fv-pane[ "]/g)?.length).toBe(2);
    expect(html).toContain('files.thisComputer');
    expect(html.indexOf('files.thisComputer')).toBeLessThan(html.indexOf('acme-api'));
  });
});

describe('column headers', () => {
  const listing: SftpListing = {
    path: '/srv',
    home: '/root',
    truncated: false,
    entries: [
      { name: 'index.php', kind: 'file', size: 2048, mtime: 1764060000, perm: 0o644, owner: 'www-data', group: 'www-data' },
      { name: 'app', kind: 'dir', size: 4096, mtime: 1764060000, perm: 0o755 },
    ],
  };
  const list = (columns = defaultColumns(), keep = true) =>
    renderToStaticMarkup(
      createElement(FileList, { entries: listing.entries, here: '/srv', up: '/', loading: false, error: null, listed: true, lang: 'en', label: 'x', onUp: noop, onOpen: noop, columns, onColumns: keep ? noop : undefined }),
    );

  it('draws the headers in the saved order with the saved widths, and the rows to match', () => {
    const cols = setColumnWidth(moveColumn(toggleColumn(defaultColumns(), 'owner'), 'mtime', 'name'), 'size', 120);
    const html = list(cols);
    const heads = [...html.matchAll(/data-colhead="(\w+)"/g)].map((m) => m[1]);
    expect(heads).toEqual(['mtime', 'name', 'size', 'owner']);
    expect(html).toContain('--fl-cols:132px minmax(220px, 1fr) 120px 112px');
    expect(html).toContain('www-data:www-data');
    const cells = [...html.matchAll(/data-col="(\w+)"/g)].map((m) => m[1]).slice(0, 4);
    expect(cells).toEqual(['mtime', 'name', 'size', 'owner']);
  });

  it('marks the sorted column, and gives every header but the last a resize edge', () => {
    const html = list({ ...defaultColumns(), sort: { key: 'size', desc: true } });
    expect(html).toContain('aria-sort="descending"');
    expect(html.match(/aria-sort=/g)?.length).toBe(1);
    expect(html.match(/class="fl-grip"/g)?.length).toBe(2);
    expect(html).toContain('role="columnheader"');
    expect(html).toContain('files.cols.hint');
  });

  it('the whole header cell sorts and drags, not just its label (the resize edge stays on top)', async () => {
    const { readFileSync } = await import('node:fs');
    const css = readFileSync(new URL('../../../styles/ssh.css', import.meta.url), 'utf8');
    const rule = (sel: string) => css.match(new RegExp(`^${sel.replace(/[.]/g, '\\.')} \\{([^}]*)\\}`, 'm'))?.[1] ?? '';
    const sort = rule('.fl-sort');
    expect(sort).toMatch(/flex: 1 1 auto/);
    expect(sort).toMatch(/align-self: stretch/);
    expect(sort).not.toMatch(/max-width/);
    expect(rule('.fl-grip')).toMatch(/z-index: [1-9]/);
  });

  it('shows plain headers when nobody keeps the columns', () => {
    const html = list(defaultColumns(), false);
    expect(html).not.toContain('fl-sort');
    expect(html).not.toContain('fl-grip');
  });

  it('the Servers SFTP panel draws the same headers and sorts by them', () => {
    const base = { listing, loading: false, error: null, following: true, canFollow: true, showHidden: false, dropActive: false, dropTarget: null, lang: 'en', onNavigate: noop, onUp: noop, onRefresh: noop, onToggleFollow: noop, onOpen: noop, menuItems: [], onUploadClick: noop, dropHandlers: { onDragOver: noop, onDragLeave: noop, onDrop: noop }, onRowDragOver: noop };
    const cols = { ...toggleColumn(defaultColumns(), 'perm'), sort: { key: 'size' as const, desc: true } };
    const html = renderToStaticMarkup(createElement(SftpView, { ...base, columns: cols, onColumns: noop }));
    expect([...html.matchAll(/data-colhead="(\w+)"/g)].map((m) => m[1])).toEqual(['name', 'size', 'mtime', 'perm']);
    expect(html).toContain('rw-r--r--');
    expect(html).toContain('aria-sort="descending"');
  });
});

// 1.0.12-test.6 manual test.
describe('found in the 1.0.12-test.6 run', () => {
  const css = async () => {
    const { readFileSync } = await import('node:fs');
    const text = readFileSync(new URL('../../../styles/files.css', import.meta.url), 'utf8');
    return (sel: string) => text.match(new RegExp(`^${sel.replace(/[.]/g, '\.')} \{([^}]*)\}`, 'm'))?.[1] ?? '';
  };

  it('a plain FTP row (Not encrypted pill) shrinks to the rail: no horizontal scrollbar (22)', async () => {
    const rule = await css();
    expect(rule('.fv-side-scroll')).toMatch(/overflow-x: hidden/);
    expect(rule('.fv-markrow .fv-conn')).toMatch(/min-width: 0/);
    expect(rule('.fv-conn-sub')).toMatch(/min-width: 0/);
  });

  it("a stopped MinIO offers Start instead of the raw socket error (24)", () => {
    const s3 = ftp({ id: 'm', conn: 's3:m', kind: 's3', host: '127.0.0.1', port: 9500, insecureHttp: true, preset: 'local-minio' });
    expect(storageSource(s3).localService).toBe('minio');
    expect(storageSource({ ...s3, preset: 'local-silo' }).localService).toBe('silo');
    expect(storageSource({ ...s3, preset: 'minio' }).localService).toBeUndefined();
    const reason = "Couldn't reach 127.0.0.1:9500: http://127.0.0.1:9500/: Connection Failed: Connect error: No connection could be made because the target machine actively refused it. (os error 10061)";
    const down: FilesConnView = { conn: 's3:m', sessionId: 's3:m', kind: 's3', name: 'MinIO (local)', host: '127.0.0.1', port: 9500, user: 'envkit', state: { phase: 'failed', reason } as FilesConnView['state'], via: [], home: null };
    const html = renderToStaticMarkup(createElement(ConnectState, { view: down, localService: 'minio' }));
    expect(html).toContain('files.store.localDown');
    expect(html).toContain('dashboard.services.startName');
    expect(html).not.toContain('os error');
    // Any other storage keeps the reason as it is.
    expect(renderToStaticMarkup(createElement(ConnectState, { view: down }))).toContain('os error 10061');
  });

  it("an FTPS certificate is called a certificate, not the server's key (19)", () => {
    const v: FilesConnView = { conn: 'ftp:f1', sessionId: 'ftp:f1', kind: 'ftp', name: 't6-ftps', host: '127.0.0.1', port: 2990, user: 'u', state: { phase: 'hostKey', hostKey: { kind: 'TLS SHA-256', fingerprint: 'AA:BB', changed: false } } as unknown as FilesConnView['state'], via: [], home: null };
    const html = renderToStaticMarkup(createElement(ConnectState, { view: v }));
    expect(html).toContain('files.cert.newBody');
    expect(html).not.toContain('ssh.hostKey.newBody');
    const changed = renderToStaticMarkup(createElement(ConnectState, { view: { ...v, state: { ...v.state, hostKey: { kind: 'TLS SHA-256', fingerprint: 'AA:BB', changed: true } } } as FilesConnView }));
    expect(changed).toContain('files.cert.changedTitle');
    expect(changed).toContain('files.cert.replace');
  });

  it('New folder at the S3 root makes a bucket, so it says so', () => {
    expect(isBucketList('s3:x', '/')).toBe(true);
    expect(isBucketList('s3:x', '')).toBe(true);
    expect(isBucketList('s3:x', '/photos')).toBe(false);
    expect(isBucketList('ftp:x', '/')).toBe(false);
    expect(isBucketList('local', '/')).toBe(false);
  });
});
