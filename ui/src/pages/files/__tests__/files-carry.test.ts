// A Files tab moving to another window carries what it showed (files-carry.ts, lib/tab-carry.ts):
// the window it lands in draws the same folder, listing, selection, sort and scroll at once (and
// refreshes in the background), where it was let go on the strip.
import { beforeEach, describe, expect, it } from 'vitest';
import type { FilesConnView } from '@shared/files';
import type { SshSession } from '@shared/ssh';
import { emptyPane, type CommanderState } from '@/lib/files';
import { acceptCarry, CARRY_MS, peekCarry, resetCarries, takeCarry } from '@/lib/tab-carry';
import { asFilesCarry, CARRY_MAX_ENTRIES, packFiles, unpackCommander } from '../files-carry';
import { commanderKey, filesLastSeen, filesPageMemo, paneScroll, recallCommander } from '../files-memo';
import { dropMarker, DROP_SLOT_MS, receiveTab, setDropSlot, takeDropSlot, withArrived } from '../files-tabs';

const listing = (n: number, path = '/srv') => ({ path, entries: Array.from({ length: n }, (_, i) => ({ name: `f${i}`, kind: 'file' as const, size: i, mtime: null, perm: null })), truncated: false, home: '/root' });

function commander(): CommanderState {
  const local = { ...emptyPane('local', '/Users/z'), listing: listing(3, '/Users/z') };
  const remote = { ...emptyPane('ssh:s1', '/srv'), listing: listing(4), seq: 5, sel: { items: new Set(['f1', 'f2']), anchor: 'f1', focus: 'f2' }, sort: { key: 'size' as const, dir: 'desc' as const } };
  return { panes: [local, remote] as unknown as CommanderState['panes'], active: 1 };
}

const session = { id: 's1', name: 'web-1', host: 'h', port: 22, user: 'root' } as unknown as SshSession;
const conn = { conn: 'ssh:s1', sessionId: 's1', name: 'web-1', host: 'h', port: 22, user: 'root', state: { phase: 'connected' }, via: [], home: '/root' } as unknown as FilesConnView;

beforeEach(() => {
  resetCarries();
  filesPageMemo.reset();
  filesLastSeen.sessions = null;
  filesLastSeen.conns = [];
  filesLastSeen.storage = [];
  setDropSlot(null);
});

describe('Files tab carry', () => {
  it('packs to plain data (a selection is a list) and unpacks to the same commander', () => {
    const st = commander();
    const packed = packFiles({ commander: st, scroll: [0, 240], columns: null, showLocal: true, session, conn });
    const wire = JSON.parse(JSON.stringify(packed));
    expect(wire.commander.panes[1].sel.items).toEqual(['f1', 'f2']);
    const back = unpackCommander(asFilesCarry(wire))!;
    expect(back.active).toBe(1);
    expect([...back.panes[1].sel.items]).toEqual(['f1', 'f2']);
    expect(back.panes[1].sel.focus).toBe('f2');
    expect(back.panes[1].listing?.entries).toHaveLength(4);
    expect(back.panes[1].sort).toEqual({ key: 'size', dir: 'desc' });
    expect(back.panes[1].seq).toBe(5);
    expect(back.panes[1].loading).toBe(false);
    expect(back.panes[0].path).toBe('/Users/z');
  });

  it('leaves a huge listing behind (that pane lists again)', () => {
    const st = commander();
    st.panes[1] = { ...st.panes[1], listing: listing(CARRY_MAX_ENTRIES + 1) };
    const back = unpackCommander(JSON.parse(JSON.stringify(packFiles({ commander: st, scroll: null, columns: null, showLocal: null }))))!;
    expect(back.panes[1].listing).toBeNull();
    expect(back.panes[1].sel.items.size).toBe(0);
    expect(back.panes[1].path).toBe('/srv');
    expect(back.panes[0].listing?.entries).toHaveLength(3);
  });

  it('ignores what isn\'t a carry', () => {
    expect(asFilesCarry(null)).toBeNull();
    expect(asFilesCarry({ v: 2 })).toBeNull();
    expect(unpackCommander({ v: 1, commander: null })).toBeUndefined();
  });

  it('a tab that arrives with a carry shows what it showed, scroll included, and its server draws at once', () => {
    acceptCarry('files:s1', JSON.parse(JSON.stringify(packFiles({ commander: commander(), scroll: [0, 240], columns: null, showLocal: null, session, conn }))));
    receiveTab({ sessionId: 's1', path: '/srv', localPath: null }, true);
    const m = filesPageMemo.get();
    expect(m.tabs.map((t) => t.sessionId)).toEqual(['s1']);
    expect(m.activeId).toBe('s1');
    const key = commanderKey('s1', m.tabs[0].n);
    const kept = recallCommander(key)!;
    expect(kept.panes[1].listing?.entries).toHaveLength(4);
    expect([...kept.panes[1].sel.items]).toEqual(['f1', 'f2']);
    expect(paneScroll.get(`${key}:1`)).toBe(240);
    expect(filesLastSeen.sessions?.sessions.map((s) => s.id)).toEqual(['s1']);
    expect(filesLastSeen.conns.map((c) => c.conn)).toEqual(['ssh:s1']);
    // Used up.
    expect(peekCarry('files:s1')).toBeUndefined();
  });

  it('a tab already open here starts again from the carry (a new commander key)', () => {
    filesPageMemo.set({ tabs: [{ sessionId: 's1', path: null, localPath: null, n: 2 }], activeId: null, localOpen: { path: null, n: 0 } });
    acceptCarry('files:s1', packFiles({ commander: commander(), scroll: null, columns: null, showLocal: null }));
    receiveTab({ sessionId: 's1', path: null, localPath: null });
    const t = filesPageMemo.get().tabs[0];
    expect(t.n).toBe(3);
    expect(recallCommander(commanderKey('s1', 3))?.panes[1].listing?.entries).toHaveLength(4);
  });

  it('a window that never saw the main list does not get a one-server list (only a new window does)', () => {
    acceptCarry('files:s1', packFiles({ commander: commander(), scroll: null, columns: null, showLocal: null, session, conn }));
    receiveTab({ sessionId: 's1', path: null, localPath: null }, false);
    expect(filesLastSeen.sessions).toBeNull();
    expect(filesLastSeen.conns).toHaveLength(1);
  });

  it('without a carry the tab opens as before', () => {
    receiveTab({ sessionId: 's9', path: '/x', localPath: null });
    const t = filesPageMemo.get().tabs[0];
    expect(t).toEqual({ sessionId: 's9', path: '/x', localPath: null, n: 0 });
    expect(recallCommander(commanderKey('s9', 0))).toBeUndefined();
  });

  it('a carry goes stale after a minute', () => {
    acceptCarry('files:a', 1, 1000);
    expect(peekCarry('files:a', 1000 + CARRY_MS)).toBe(1);
    expect(takeCarry('files:a', 1001 + CARRY_MS)).toBeUndefined();
  });
});

describe('Files tab drop marker', () => {
  const boxes = [
    { left: 0, right: 100 },
    { left: 100, right: 200 },
  ];

  it('marks the gap the pointer is at, and the tab lands there', () => {
    expect(dropMarker(40, boxes, false)).toEqual({ index: 0, at: 0 });
    expect(dropMarker(120, boxes, false)).toEqual({ index: 1, at: 100 });
    expect(dropMarker(160, boxes, false)).toEqual({ index: 2, at: 200 });
    expect(dropMarker(400, boxes, false)).toEqual({ index: 2, at: 200 });
    expect(dropMarker(10, [], false)).toBeNull();
    // Right to left: the first tab is on the right; its start edge is its right edge.
    const rtl = [...boxes].reverse();
    expect(dropMarker(190, rtl, true)).toEqual({ index: 0, at: 200 });
    expect(dropMarker(5, rtl, true)).toEqual({ index: 2, at: 0 });
  });

  it('an arriving tab takes the last marked slot, once, while it is fresh', () => {
    const tabs = [
      { sessionId: 'a', path: null, localPath: null, n: 0 },
      { sessionId: 'b', path: null, localPath: null, n: 0 },
    ];
    setDropSlot(1, 5000);
    expect(takeDropSlot(5000 + DROP_SLOT_MS)).toBe(1);
    expect(takeDropSlot(5000)).toBeNull();
    setDropSlot(0, 0);
    expect(takeDropSlot(DROP_SLOT_MS + 1)).toBeNull();
    expect(withArrived(tabs, { sessionId: 'c', path: null, localPath: null }, 1).map((t) => t.sessionId)).toEqual(['a', 'c', 'b']);
    expect(withArrived(tabs, { sessionId: 'c', path: null, localPath: null }, null).map((t) => t.sessionId)).toEqual(['a', 'b', 'c']);
    expect(withArrived(tabs, { sessionId: 'c', path: null, localPath: null }, 99).map((t) => t.sessionId)).toEqual(['a', 'b', 'c']);
  });

  it('receiveTab puts the tab where the marker was', () => {
    filesPageMemo.set({ tabs: [{ sessionId: 'a', path: null, localPath: null, n: 0 }, { sessionId: 'b', path: null, localPath: null, n: 0 }], activeId: 'a', localOpen: { path: null, n: 0 } });
    setDropSlot(0);
    receiveTab({ sessionId: 'c', path: null, localPath: null });
    expect(filesPageMemo.get().tabs.map((t) => t.sessionId)).toEqual(['c', 'a', 'b']);
  });
});
