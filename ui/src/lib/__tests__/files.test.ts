import { readFileSync, readdirSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import type { FilesConnView, FilesEntry, FilesListing, XferConflict, XferJob } from '@shared/files';
import { NAV_GROUPS, SERVERS_ROUTE } from '@/components/shell/nav';
import {
  addBookmark,
  answerConflict,
  baseAny,
  binContext,
  commanderReducer,
  conflictPolicy,
  conflictsDone,
  crumbsAny,
  emptyPane,
  filesCommandFor,
  filesShortcut,
  isWithin,
  jobSessions,
  joinAny,
  needsSignIn,
  newerSide,
  nextSort,
  other,
  parentAny,
  pushRecent,
  queueSummary,
  queueSummaryParts,
  removeBookmark,
  retryAfterSignIn,
  selectedPaths,
  sortFiles,
  startConflicts,
  touchedFolders,
  visibleFiles,
  type CommanderState,
} from '../files';

const f = (name: string, extra: Partial<FilesEntry> = {}): FilesEntry => ({ name, kind: 'file', size: 0, mtime: 0, ...extra }) as FilesEntry;
const d = (name: string, extra: Partial<FilesEntry> = {}): FilesEntry => f(name, { kind: 'dir', ...extra });
const listing = (path: string, entries: FilesEntry[]): FilesListing => ({ path, entries }) as FilesListing;

describe('paths on both kinds of machine', () => {
  it('joins, finds the parent and the base name', () => {
    expect(joinAny('/srv/www', 'a.txt')).toBe('/srv/www/a.txt');
    expect(joinAny('/', 'etc')).toBe('/etc');
    expect(joinAny('C:\\Users', 'me')).toBe('C:\\Users\\me');
    expect(joinAny('C:\\', 'Users')).toBe('C:\\Users');
    expect(parentAny('/srv/www')).toBe('/srv');
    expect(parentAny('/srv')).toBe('/');
    expect(parentAny('/')).toBeNull();
    expect(parentAny('C:\\Users\\me')).toBe('C:\\Users');
    expect(parentAny('C:\\Users')).toBe('C:\\');
    expect(parentAny('C:\\')).toBeNull();
    expect(baseAny('/srv/www/')).toBe('www');
    expect(baseAny('C:\\Users\\me')).toBe('me');
  });

  it('splits a path into crumbs', () => {
    expect(crumbsAny('/srv/www')).toEqual([
      { name: '/', path: '/' },
      { name: 'srv', path: '/srv' },
      { name: 'www', path: '/srv/www' },
    ]);
    expect(crumbsAny('C:\\Users\\me')).toEqual([
      { name: 'C:', path: 'C:\\' },
      { name: 'Users', path: 'C:\\Users' },
      { name: 'me', path: 'C:\\Users\\me' },
    ]);
  });

  it('knows when one path is inside another', () => {
    expect(isWithin('/srv', '/srv/www')).toBe(true);
    expect(isWithin('/srv', '/srv')).toBe(true);
    expect(isWithin('/srv', '/srvx')).toBe(false);
    expect(isWithin('C:\\a', 'C:\\a\\b')).toBe(true);
  });
});

describe('sorting', () => {
  const rows = [f('b.txt', { size: 5, mtime: 3 }), d('zeta'), f('a.txt', { size: 9, mtime: 1 }), f('.env'), d('Alpha')];
  it('puts folders first, hides dotfiles unless asked', () => {
    expect(sortFiles(rows, { key: 'name', desc: false }, false).map((e) => e.name)).toEqual(['Alpha', 'zeta', 'a.txt', 'b.txt']);
    expect(sortFiles(rows, { key: 'name', desc: false }, true).map((e) => e.name)).toContain('.env');
  });
  it('sorts by size and date, folders still first', () => {
    expect(sortFiles(rows, { key: 'size', desc: true }, false).map((e) => e.name)).toEqual(['zeta', 'Alpha', 'a.txt', 'b.txt']);
    expect(sortFiles(rows, { key: 'mtime', desc: false }, false).map((e) => e.name).slice(2)).toEqual(['a.txt', 'b.txt']);
  });
  it('flips the same column, starts a new one ascending', () => {
    expect(nextSort({ key: 'name', desc: false }, 'name')).toEqual({ key: 'name', desc: true });
    expect(nextSort({ key: 'name', desc: true }, 'size').key).toBe('size');
  });
  it('filters by name', () => {
    expect(visibleFiles(listing('/', rows), { key: 'name', desc: false }, false, 'TXT').map((e) => e.name)).toEqual(['a.txt', 'b.txt']);
    expect(visibleFiles(null, { key: 'name', desc: false }, false, null)).toEqual([]);
  });
});

describe('the commander reducer', () => {
  const start = (): CommanderState => ({ panes: [emptyPane('local'), emptyPane('ssh:1')], active: 0 });

  it('drops a late listing of an older navigation', () => {
    let s = start();
    s = commanderReducer(s, { type: 'navigate', side: 1, path: '/a' });
    s = commanderReducer(s, { type: 'navigate', side: 1, path: '/b' });
    const stale = commanderReducer(s, { type: 'loaded', side: 1, seq: 1, listing: listing('/a', []) });
    expect(stale).toBe(s);
    s = commanderReducer(s, { type: 'loaded', side: 1, seq: 2, listing: listing('/b', [f('x')]) });
    expect(s.panes[1].path).toBe('/b');
    expect(s.panes[1].loading).toBe(false);
  });

  it('keeps the selection on a refresh, drops it on a new folder', () => {
    let s = start();
    s = commanderReducer(s, { type: 'navigate', side: 0, path: '/a' });
    s = commanderReducer(s, { type: 'loaded', side: 0, seq: 1, listing: listing('/a', [f('x'), f('y')]) });
    s = commanderReducer(s, { type: 'select', side: 0, sel: { items: new Set(['x', 'y']), anchor: 'x', focus: 'y' } });
    s = commanderReducer(s, { type: 'navigate', side: 0, path: '/a' });
    s = commanderReducer(s, { type: 'loaded', side: 0, seq: 2, listing: listing('/a', [f('x')]), keep: true });
    expect([...s.panes[0].sel.items]).toEqual(['x']);
    expect(s.panes[0].sel.focus).toBeNull();
    s = commanderReducer(s, { type: 'navigate', side: 0, path: '/b' });
    expect(s.panes[0].sel.items.size).toBe(0);
  });

  it('records a failure only for the current navigation', () => {
    let s = start();
    s = commanderReducer(s, { type: 'navigate', side: 0, path: '/a' });
    s = commanderReducer(s, { type: 'failed', side: 0, seq: 1, error: 'denied' });
    expect(s.panes[0].error).toBe('denied');
    expect(commanderReducer(s, { type: 'failed', side: 0, seq: 0, error: 'old' }).panes[0].error).toBe('denied');
  });

  it('switches the connection, keeping the sort and hidden-files choice', () => {
    let s = start();
    s = commanderReducer(s, { type: 'sort', side: 1, key: 'size' });
    s = commanderReducer(s, { type: 'hidden', side: 1, show: true });
    s = commanderReducer(s, { type: 'conn', side: 1, conn: 'ssh:2', path: '/x' });
    expect(s.panes[1]).toMatchObject({ conn: 'ssh:2', path: '/x', showHidden: true, loading: true });
    expect(s.panes[1].sort.key).toBe('size');
  });

  it('activates a side, sets the filter', () => {
    let s = start();
    s = commanderReducer(s, { type: 'activate', side: 1 });
    expect(s.active).toBe(1);
    expect(commanderReducer(s, { type: 'activate', side: 1 })).toBe(s);
    s = commanderReducer(s, { type: 'filter', side: 1, filter: 'log' });
    expect(s.panes[1].filter).toBe('log');
    expect(other(0)).toBe(1);
  });

  it('gives the selected (or focused) rows as full paths', () => {
    let s = start();
    s = commanderReducer(s, { type: 'navigate', side: 0, path: 'C:\\w' });
    s = commanderReducer(s, { type: 'loaded', side: 0, seq: 1, listing: listing('C:\\w', [f('a'), f('b')]) });
    s = commanderReducer(s, { type: 'select', side: 0, sel: { items: new Set(), anchor: null, focus: 'b' } });
    expect(selectedPaths(s.panes[0])).toEqual(['C:\\w\\b']);
    s = commanderReducer(s, { type: 'select', side: 0, sel: { items: new Set(['a', 'b']), anchor: 'a', focus: 'b' } });
    expect(selectedPaths(s.panes[0])).toEqual(['C:\\w\\a', 'C:\\w\\b']);
  });
});

describe('the keyboard map', () => {
  const k = (key: string, mods: { ctrlKey?: boolean; metaKey?: boolean; altKey?: boolean; shiftKey?: boolean; code?: string } = {}) => ({ key, ...mods });
  it('maps the commander keys on Windows and Linux', () => {
    expect(filesCommandFor(k('F5'), false)).toBe('copy');
    expect(filesCommandFor(k('F6'), false)).toBe('move');
    expect(filesCommandFor(k('F2'), false)).toBe('rename');
    expect(filesCommandFor(k('F4'), false)).toBe('edit');
    expect(filesCommandFor(k('F7'), false)).toBe('newFolder');
    expect(filesCommandFor(k('Delete'), false)).toBe('delete');
    expect(filesCommandFor(k('F8'), false)).toBe('delete');
    expect(filesCommandFor(k('Delete', { shiftKey: true }), false)).toBe('deletePermanent');
    expect(filesCommandFor(k('Tab'), false)).toBe('switchPane');
    expect(filesCommandFor(k('Tab', { shiftKey: true }), false)).toBeNull();
    expect(filesCommandFor(k('Enter'), false)).toBe('open');
    expect(filesCommandFor(k('Backspace'), false)).toBe('parent');
    expect(filesCommandFor(k('Escape'), false)).toBe('clear');
    expect(filesCommandFor(k('l', { ctrlKey: true }), false)).toBe('path');
    expect(filesCommandFor(k('r', { ctrlKey: true }), false)).toBe('refresh');
    expect(filesCommandFor(k('h', { ctrlKey: true }), false)).toBe('hidden');
    expect(filesCommandFor(k('d', { ctrlKey: true }), false)).toBe('bookmark');
    expect(filesCommandFor(k('a', { ctrlKey: true }), false)).toBe('selectAll');
    expect(filesCommandFor(k('C', { ctrlKey: true, shiftKey: true }), false)).toBe('copyPath');
    expect(filesCommandFor(k('Enter', { altKey: true }), false)).toBe('properties');
    expect(filesCommandFor(k('a'), false)).toBeNull();
  });
  it('maps the Mac keys and ignores Ctrl there', () => {
    expect(filesCommandFor(k('Backspace', { metaKey: true }), true)).toBe('delete');
    expect(filesCommandFor(k('Backspace', { metaKey: true, shiftKey: true }), true)).toBe('deletePermanent');
    expect(filesCommandFor(k('N', { metaKey: true, shiftKey: true }), true)).toBe('newFolder');
    expect(filesCommandFor(k('.', { metaKey: true, shiftKey: true }), true)).toBe('hidden');
    expect(filesCommandFor(k('i', { metaKey: true }), true)).toBe('properties');
    expect(filesCommandFor(k('l', { ctrlKey: true }), true)).toBeNull();
  });
  it('reads a non-Latin layout through the key code', () => {
    expect(filesCommandFor(k('ك', { ctrlKey: true, code: 'KeyL' }), false)).toBe('path');
  });
  it('labels the shortcuts per platform', () => {
    expect(filesShortcut('copy', false)).toBe('F5');
    expect(filesShortcut('delete', true)).toBe('⌘⌫');
    expect(filesShortcut('deletePermanent', false)).toBe('Shift+Del');
    expect(filesShortcut('open', false)).toBe('');
  });
});

describe('conflicts', () => {
  const c = (name: string, src: number | null, dst: number | null): XferConflict => ({ name, src: `/s/${name}`, dst: `/d/${name}`, srcSize: 1, srcMtime: src, dstSize: 1, dstMtime: dst });
  it('asks one file at a time and keeps each answer', () => {
    let s = startConflicts([c('a', 1, 2), c('b', 1, 1)]);
    s = answerConflict(s, 'overwrite', false);
    expect(conflictsDone(s)).toBe(false);
    s = answerConflict(s, 'rename', false);
    expect(conflictsDone(s)).toBe(true);
    expect(conflictPolicy(s)).toEqual({ policy: 'skip', perItem: { '/d/a': 'overwrite', '/d/b': 'rename' } });
  });
  it('applies one answer to all that are left', () => {
    let s = startConflicts([c('a', 1, 2), c('b', 1, 1), c('c', 3, 1)]);
    s = answerConflict(s, 'skip', false);
    s = answerConflict(s, 'ifNewer', true);
    expect(conflictsDone(s)).toBe(true);
    expect(conflictPolicy(s)).toEqual({ policy: 'ifNewer', perItem: { '/d/a': 'skip' } });
    expect(answerConflict(s, 'overwrite', false)).toBe(s);
  });
  it('tells which side is newer', () => {
    expect(newerSide(c('a', 5, 1))).toBe('src');
    expect(newerSide(c('a', 1, 5))).toBe('dst');
    expect(newerSide(c('a', 1, 1))).toBeNull();
    expect(newerSide(c('a', null, 1))).toBeNull();
  });
});

describe('the queue', () => {
  const job = (state: XferJob['state'], size: number, done: number, src = '/a/x', dst = 'C:\\w\\x'): XferJob => ({ id: `${state}${size}${done}${src}`, tag: 'files', name: 'x', src: { conn: 'ssh:1', path: src }, dst: { conn: 'local', path: dst }, size, done, state, error: null, errorCode: null, attempts: 0, speed: 0 });
  it('sums what runs, waits, failed and finished', () => {
    const s = queueSummary([job('running', 100, 50), job('queued', 100, 0), job('paused', 200, 50), job('failed', 1, 0), job('done', 1, 1)]);
    expect(s).toMatchObject({ active: 2, paused: 1, failed: 1, done: 1 });
    expect(s.progress).toBeCloseTo(100 / 400);
    expect(queueSummary([job('done', 1, 1)]).progress).toBeNull();
    expect(queueSummary([job('queued', 0, 0)]).progress).toBe(0);
  });
  it('counts running and waiting apart (1.0.12-test.4: "3 running" while 2 waited)', () => {
    const s = queueSummary([job('running', 1, 0), job('queued', 2, 0), job('queued', 3, 0)]);
    expect(s).toMatchObject({ active: 3, running: 1, waiting: 2 });
    expect(queueSummaryParts(s)).toEqual([
      { key: 'files.queue.running', count: 1 },
      { key: 'files.queue.waiting', count: 2 },
    ]);
    expect(queueSummaryParts(queueSummary([job('queued', 2, 0)]))).toEqual([{ key: 'files.queue.waiting', count: 1 }]);
    expect(queueSummaryParts(queueSummary([job('paused', 2, 0), job('failed', 1, 0)]))).toEqual([{ key: 'files.queue.paused', count: 1 }]);
    expect(queueSummaryParts(queueSummary([job('done', 1, 1)]))).toEqual([{ key: 'files.queue.done', count: 1 }]);
  });
  it('retries a job that waited for a sign-in once its server is connected', () => {
    const authJob = { ...job('failed', 5, 1), id: 'a', errorCode: 'AUTH' };
    const netJob = { ...job('failed', 5, 1), id: 'b', errorCode: 'NETWORK' };
    expect(needsSignIn(authJob)).toBe(true);
    expect(needsSignIn(netJob)).toBe(false);
    expect(jobSessions(authJob)).toEqual(['1']);
    expect(jobSessions({ src: { conn: 'ssh:a', path: '/x' }, dst: { conn: 'ssh:a', path: '/y' } })).toEqual(['a']);
    const conn = (phase: string): FilesConnView => ({ conn: 'ssh:1', sessionId: '1', name: 's', host: 'h', port: 22, user: 'u', state: { phase } as FilesConnView['state'], via: [], home: null });
    const pending = new Set(['a', 'b']);
    expect(retryAfterSignIn(pending, [authJob, netJob], [conn('failed')])).toEqual([]);
    expect(retryAfterSignIn(pending, [authJob, netJob], [conn('connected')])).toEqual(['a']);
    expect(retryAfterSignIn(new Set(), [authJob], [conn('connected')])).toEqual([]);
  });
  it('lists each changed folder once per connection', () => {
    const dirs = touchedFolders([job('done', 1, 1, '/a/x', 'C:\\w\\x'), job('done', 1, 1, '/a/y', 'C:\\w\\y')]);
    expect(dirs).toEqual([
      { conn: 'local', dir: 'C:\\w' },
      { conn: 'ssh:1', dir: '/a' },
    ]);
  });
});

describe('bookmarks and recents', () => {
  it('adds a bookmark once, newest first, and removes it', () => {
    let b = addBookmark([], { where: 'local', path: '/a' });
    b = addBookmark(b, { where: 's1', path: '/a' });
    b = addBookmark(b, { where: 'local', path: '/a' });
    expect(b).toEqual([
      { where: 'local', path: '/a' },
      { where: 's1', path: '/a' },
    ]);
    expect(removeBookmark(b, { where: 's1', path: '/a' })).toEqual([{ where: 'local', path: '/a' }]);
  });
  it('keeps the recent sessions short and unique', () => {
    let r: string[] = [];
    for (const id of ['a', 'b', 'c', 'a', 'd', 'e', 'f', 'g']) r = pushRecent(r, id);
    expect(r).toEqual(['g', 'f', 'e', 'd', 'a', 'c']);
  });
});

describe('wording and links (1.0.12-test.4)', () => {
  it('calls the Trash the Recycle Bin on Windows', () => {
    expect(binContext('win32')).toBe('win');
    expect(binContext('darwin')).toBeUndefined();
    expect(binContext('linux')).toBeUndefined();
  });

  it('links to Servers by its route: "Add a server" opened the Dashboard (#/ssh)', () => {
    const items = NAV_GROUPS.flatMap((g) => g.items);
    expect(items.find((i) => i.key === 'nav.servers')?.to).toBe(SERVERS_ROUTE);
    const root = join(__dirname, '..', '..');
    const files: string[] = [];
    const walk = (dir: string) => {
      for (const name of readdirSync(dir)) {
        const p = join(dir, name);
        if (statSync(p).isDirectory()) {
          if (name !== '__tests__' && name !== 'locales') walk(p);
        } else if (/\.tsx?$/.test(name)) files.push(p);
      }
    };
    walk(root);
    const stale = files.filter((p) => /["'`]#?\/ssh(?:["'`?/])/.test(readFileSync(p, 'utf8')));
    expect(stale).toEqual([]);
    // Files adds a server in place now (the Servers session editor in a dialog), no link away.
    expect(readFileSync(join(root, 'pages', 'files', 'FilesPage.tsx'), 'utf8')).toContain('<SessionEditor');
  });
});

describe('a job’s status in the queue', async () => {
  const { jobStatus } = await import('../files');
  const j = (p: Partial<XferJob>): XferJob => ({ id: 'j', tag: 'files', name: 'x', src: { conn: 'ssh:1', path: '/a' }, dst: { conn: 'local', path: 'C:\a' }, size: 10, done: 5, state: 'running', error: null, errorCode: null, attempts: 0, speed: 0, ...p });

  it('shows the speed only while bytes move', () => {
    expect(jobStatus(j({ speed: 2048 }))).toEqual({ kind: 'speed', speed: 2048 });
    expect(jobStatus(j({ speed: 0 }))).toEqual({ kind: 'state' });
  });

  it('a retry after a dropped connection says Reconnecting, never a fading rate', () => {
    expect(jobStatus(j({ speed: 900, attempts: 1, error: 'Connection lost. Trying again…', errorCode: 'NETWORK' }))).toEqual({ kind: 'reconnecting' });
  });

  it('a failed or paused job shows its state, whatever speed came with it', () => {
    expect(jobStatus(j({ state: 'failed', speed: 900, error: 'Connection lost.' }))).toEqual({ kind: 'state' });
    expect(jobStatus(j({ state: 'paused', speed: 900 }))).toEqual({ kind: 'state' });
  });
});
