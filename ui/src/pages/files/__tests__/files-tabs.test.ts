import { beforeEach, describe, expect, it } from 'vitest';
import { filesPageMemo } from '../files-memo';
import { afterClose, isOutsideWindow, moveTabTo, onTabsReceived, openTab, receiveTab, stripIndex, tabFromQuery, tabRef, type FilesTab } from '../files-tabs';

const tab = (sessionId: string, n = 0): FilesTab => ({ sessionId, path: null, localPath: null, n });
const ids = (ts: { sessionId: string }[]) => ts.map((t) => t.sessionId);
// Three 100 px tabs from x = 0.
const boxes = [
  { left: 0, right: 100 },
  { left: 100, right: 200 },
  { left: 200, right: 300 },
];

describe('Files tabs: reorder in the strip', () => {
  it('moves a tab to a new position, the others keep their order', () => {
    const ts = [tab('a'), tab('b'), tab('c')];
    expect(ids(moveTabTo(ts, 'a', 2))).toEqual(['b', 'c', 'a']);
    expect(ids(moveTabTo(ts, 'c', 0))).toEqual(['c', 'a', 'b']);
    expect(moveTabTo(ts, 'b', 1)).toBe(ts);
    expect(moveTabTo(ts, 'zz', 0)).toBe(ts);
    expect(ids(moveTabTo(ts, 'a', 99))).toEqual(['b', 'c', 'a']);
  });

  it('lands where the pointer passed a tab middle (left to right)', () => {
    // Dragging "a" (0): past b's middle → after b; past c's → the end.
    expect(stripIndex(160, boxes, false, 0)).toBe(1);
    expect(stripIndex(260, boxes, false, 0)).toBe(2);
    expect(stripIndex(40, boxes, false, 0)).toBe(0);
    // Dragging "c" (2) to the start, and between a and b.
    expect(stripIndex(10, boxes, false, 2)).toBe(0);
    expect(stripIndex(90, boxes, false, 2)).toBe(1);
  });

  it('runs from the right in a right-to-left window', () => {
    // RTL: the first tab is the rightmost box.
    const rtlBoxes = [...boxes].reverse();
    expect(stripIndex(40, rtlBoxes, true, 0)).toBe(2);
    expect(stripIndex(260, rtlBoxes, true, 0)).toBe(0);
  });
});

describe('Files tabs: out of the window', () => {
  it('is out only past the edge by the margin', () => {
    expect(isOutsideWindow(500, 300, 1000, 700)).toBe(false);
    expect(isOutsideWindow(-10, 300, 1000, 700)).toBe(false);
    expect(isOutsideWindow(-30, 300, 1000, 700)).toBe(true);
    expect(isOutsideWindow(500, 730, 1000, 700)).toBe(true);
    expect(isOutsideWindow(1030, 10, 1000, 700)).toBe(true);
  });

  it('carries the server and its folders, not the restart counter', () => {
    expect(tabRef({ sessionId: 'ftp:1', path: '/srv', localPath: 'C:/x', n: 3 })).toEqual({ sessionId: 'ftp:1', path: '/srv', localPath: 'C:/x' });
  });

  it("reads a Files window's first tab from its query", () => {
    const q = `?label=files-2&theme=dark&tab=${encodeURIComponent(JSON.stringify({ sessionId: 's1', path: '/var/www', localPath: null }))}`;
    expect(tabFromQuery(q)).toEqual({ sessionId: 's1', path: '/var/www', localPath: null });
    expect(tabFromQuery('?tab=nope')).toBeNull();
    expect(tabFromQuery('?tab=' + encodeURIComponent('{"path":"/x"}'))).toBeNull();
    expect(tabFromQuery('')).toBeNull();
  });
});

describe('Files tabs: arriving from another window', () => {
  beforeEach(() => filesPageMemo.reset());

  it('opens in front, kept for the page even when it is not shown', () => {
    filesPageMemo.set({ tabs: [tab('a')], activeId: 'a', localOpen: { path: null, n: 0 } });
    let heard = 0;
    const off = onTabsReceived(() => heard++);
    receiveTab({ sessionId: 'b', path: '/srv', localPath: null });
    off();
    expect(ids(filesPageMemo.get().tabs)).toEqual(['a', 'b']);
    expect(filesPageMemo.get().activeId).toBe('b');
    expect(heard).toBe(1);
  });

  it('a server already open in a tab comes to the front at the folder it brought', () => {
    filesPageMemo.set({ tabs: [tab('a'), tab('b')], activeId: 'a', localOpen: { path: null, n: 0 } });
    receiveTab({ sessionId: 'b', path: '/srv', localPath: null });
    const b = filesPageMemo.get().tabs.find((t) => t.sessionId === 'b')!;
    expect(b.path).toBe('/srv');
    expect(b.n).toBe(1);
    expect(filesPageMemo.get().tabs).toHaveLength(2);
  });

  it('openTab / afterClose keep their behaviour', () => {
    expect(ids(openTab([tab('a')], 'b'))).toEqual(['a', 'b']);
    expect(afterClose([tab('a'), tab('b'), tab('c')], 'b', 'b')).toBe('c');
    expect(afterClose([tab('a'), tab('b')], 'b', 'b')).toBe('a');
  });
});
