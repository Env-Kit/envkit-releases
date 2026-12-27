// Files keeps its open tabs, the one in front, this computer's pane and each pane's folder while
// the user is on another page (Files → Servers → Files must not lose a tab). Not across
// a restart: only the queue is kept then.
import { describe, expect, it } from 'vitest';
import type { FilesListing } from '@shared/files';
import { commanderReducer, emptyPane, paneSeqs, type CommanderState } from '@/lib/files';
import { commanderKey, filesPageMemo, pruneCommanders, recallCommander, rememberCommander } from '../files-memo';

const listing = (path: string): FilesListing => ({ path, parent: null, entries: [] }) as unknown as FilesListing;

describe('Files page memo', () => {
  it('keeps the tabs, the one in front and this computer between visits', () => {
    filesPageMemo.reset();
    expect(filesPageMemo.get()).toEqual({ tabs: [], activeId: null, localOpen: { path: null, n: 0 } });
    const next = { tabs: [{ sessionId: 'a', path: null, localPath: null, n: 0 }], activeId: 'a', localOpen: { path: null, n: 2 } };
    filesPageMemo.set(next);
    expect(filesPageMemo.get()).toEqual(next);
  });

  it('gives a pane its folder back, never stuck loading', () => {
    const key = commanderKey('a', 0);
    let st: CommanderState = { panes: [emptyPane('local'), emptyPane('ssh:a')], active: 1 };
    st = commanderReducer(st, { type: 'navigate', side: 1, path: '/srv' });
    st = commanderReducer(st, { type: 'loaded', side: 1, seq: st.panes[1].seq, listing: listing('/srv') });
    // Left while the next folder was still loading.
    st = commanderReducer(st, { type: 'navigate', side: 1, path: '/srv/www' });
    rememberCommander(key, st);
    const back = recallCommander(key)!;
    expect(back.panes[1].listing?.path).toBe('/srv');
    expect(back.panes[1].path).toBe('/srv/www');
    expect(back.panes[1].loading).toBe(false);
    expect(back.active).toBe(1);
  });

  it('forgets panes of closed or restarted tabs', () => {
    const st: CommanderState = { panes: [emptyPane('local'), emptyPane('ssh:b')], active: 0 };
    rememberCommander(commanderKey('b', 0), st);
    rememberCommander(commanderKey(null, 0), st);
    pruneCommanders([commanderKey(null, 0)]);
    expect(recallCommander(commanderKey('b', 0))).toBeUndefined();
    expect(recallCommander(commanderKey(null, 0))).toBeDefined();
  });
  // 1.0.12-test.6: after Files -> another page -> Files every listing was dropped as stale (Refresh
  // spun forever, folders would not open): the load counter restarted at 0 while the pane kept its seq.
  it('lists folders again after coming back', () => {
    const key = commanderKey('c', 0);
    let st: CommanderState = { panes: [emptyPane('local'), emptyPane('ssh:c')], active: 1 };
    for (const path of ['/a', '/b', '/c']) {
      st = commanderReducer(st, { type: 'navigate', side: 1, path });
      st = commanderReducer(st, { type: 'loaded', side: 1, seq: st.panes[1].seq, listing: listing(path) });
    }
    rememberCommander(key, st);
    // The remounted commander: its load counter starts from the kept panes, as Commander.tsx does.
    let back = recallCommander(key)!;
    const seqs = paneSeqs(back);
    back = commanderReducer(back, { type: 'navigate', side: 1, path: '/d' });
    back = commanderReducer(back, { type: 'loaded', side: 1, seq: ++seqs[1], listing: listing('/d') });
    expect(back.panes[1].loading).toBe(false);
    expect(back.panes[1].listing?.path).toBe('/d');
  });
});
