/**
 * Files tabs: open, close, reorder, and moving between windows (Chrome-style tear-off, as the
 * Servers tabs do). Pure, so it is unit-tested (__tests__/files-tabs.test.ts); FilesPage wires it.
 */
import type { FilesTabRef } from '@shared/files';
import { saveColumns } from '@/lib/file-columns';
import { takeCarry } from '@/lib/tab-carry';
import { asFilesCarry, unpackCommander, withItem, type FilesCarry } from './files-carry';
import { commanderKey, FILES_LOCAL_KEY, filesLastSeen, filesPageMemo, paneScroll, rememberCommander } from './files-memo';

/** A server open as a tab: where it starts (both sides), bumped by every open so it starts fresh. */
export interface FilesTab {
  /** The tab's key: an SSH session id, or a storage connection's conn id (`ftp:<id>`). */
  sessionId: string;
  path: string | null;
  localPath: string | null;
  n: number;
}

/** Opening a server: a new tab at the end, or its tab again (restarted only when a folder was asked). */
export function openTab(tabs: FilesTab[], sessionId: string, path: string | null = null, localPath: string | null = null): FilesTab[] {
  const i = tabs.findIndex((t) => t.sessionId === sessionId);
  if (i < 0) return [...tabs, { sessionId, path, localPath, n: 0 }];
  if (path === null && localPath === null) return tabs;
  const next = [...tabs];
  next[i] = { sessionId, path: path ?? tabs[i].path, localPath: localPath ?? tabs[i].localPath, n: tabs[i].n + 1 };
  return next;
}

/** The tab shown after closing `id` (its neighbour toward the end, else the one before; null: none). */
export function afterClose(tabs: FilesTab[], id: string, active: string | null): string | null {
  if (active !== id) return active;
  const i = tabs.findIndex((t) => t.sessionId === id);
  const rest = tabs.filter((t) => t.sessionId !== id);
  return rest[Math.min(i, rest.length - 1)]?.sessionId ?? null;
}

/** `id` moved to position `to` (0…length-1) in the strip; the others keep their order. */
export function moveTabTo<T extends { sessionId: string }>(tabs: T[], id: string, to: number): T[] {
  const from = tabs.findIndex((t) => t.sessionId === id);
  if (from < 0) return tabs;
  const at = Math.max(0, Math.min(tabs.length - 1, to));
  if (at === from) return tabs;
  const next = tabs.filter((t) => t.sessionId !== id);
  next.splice(at, 0, tabs[from]);
  return next;
}

/**
 * Where tab `from` lands when let go at `x` over the strip: its new position (for moveTabTo).
 * `boxes` are the tabs' on-screen spans in strip order (the dragged one included); a tab whose
 * middle the pointer passed is jumped over. Right to left, the strip runs from the right.
 */
export function stripIndex(x: number, boxes: { left: number; right: number }[], rtl: boolean, from: number): number {
  let slot = 0;
  boxes.forEach((b, i) => {
    const mid = (b.left + b.right) / 2;
    if (rtl ? x < mid : x > mid) slot = i + 1;
  });
  return slot > from ? slot - 1 : slot;
}

/** Where a tab let go at page x lands in a strip of `boxes`, and where its marker goes (page x). */
export function dropMarker(x: number, boxes: { left: number; right: number }[], rtl: boolean): { index: number; at: number } | null {
  if (!boxes.length) return null;
  const index = stripIndex(x, boxes, rtl, boxes.length);
  const b = boxes[Math.min(index, boxes.length - 1)];
  const atEnd = index >= boxes.length;
  return { index, at: rtl ? (atEnd ? b.left : b.right) : atEnd ? b.right : b.left };
}

/** Pixels the pointer moves before a press on a tab becomes a drag. */
export const TAB_DRAG_THRESHOLD = 5;
/** Pixels past the window's edge before a dragged tab is out of it (a new window, or another one). */
export const TAB_OUT_MARGIN = 24;

/** (x, y) in window pixels is past a `width` x `height` window's edge by more than TAB_OUT_MARGIN. */
export function isOutsideWindow(x: number, y: number, width: number, height: number): boolean {
  return x < -TAB_OUT_MARGIN || y < -TAB_OUT_MARGIN || x > width + TAB_OUT_MARGIN || y > height + TAB_OUT_MARGIN;
}

/** What a tab carries to another window (its restart counter stays behind). */
export function tabRef(t: FilesTab): FilesTabRef {
  return { sessionId: t.sessionId, path: t.path, localPath: t.localPath };
}

/** A Files window's first tab, from the `tab` query its shell gave it (JSON); null when it is not one. */
export function tabFromQuery(search: string): FilesTabRef | null {
  try {
    const v = JSON.parse(new URLSearchParams(search).get('tab') ?? 'null') as Partial<FilesTabRef> | null;
    if (!v || typeof v.sessionId !== 'string' || !v.sessionId) return null;
    return { sessionId: v.sessionId, path: typeof v.path === 'string' ? v.path : null, localPath: typeof v.localPath === 'string' ? v.localPath : null };
  } catch {
    return null;
  }
}

/**
 * A tab that came from another window, in this one's tab list: at `at` (where it was let go over the
 * strip) or at the end. Already open here: it starts again (`fresh`: from what it carried).
 */
export function withArrived(tabs: FilesTab[], t: FilesTabRef, at: number | null = null, fresh = false): FilesTab[] {
  const i = tabs.findIndex((x) => x.sessionId === t.sessionId);
  if (i >= 0) {
    if (!fresh) return openTab(tabs, t.sessionId, t.path, t.localPath);
    const next = [...tabs];
    next[i] = { sessionId: t.sessionId, path: t.path ?? tabs[i].path, localPath: t.localPath ?? tabs[i].localPath, n: tabs[i].n + 1 };
    return next;
  }
  const tab: FilesTab = { sessionId: t.sessionId, path: t.path, localPath: t.localPath, n: 0 };
  if (at === null) return [...tabs, tab];
  const next = [...tabs];
  next.splice(Math.max(0, Math.min(tabs.length, at)), 0, tab);
  return next;
}

/** Where on the strip another window's tab would land (its drop marker); used by the next arrival. */
let dropSlot: { index: number; at: number } | null = null;
/** How long after the marker was last shown an arriving tab still lands there. */
export const DROP_SLOT_MS = 3000;

export function setDropSlot(index: number | null, now = Date.now()) {
  dropSlot = index === null ? null : { index, at: now };
}

export function takeDropSlot(now = Date.now()): number | null {
  const s = dropSlot;
  dropSlot = null;
  return s && now - s.at <= DROP_SLOT_MS ? s.index : null;
}

/**
 * What a tab carried, put where this window's page reads it: the commander (`key`), its scroll, and
 * its server and connection so the tab draws before this window's own lists have loaded; `first`
 * (the tab a new Files window opened for) also the list's columns and the local pane.
 */
export function applyFilesCarry(c: FilesCarry, key: string, first: boolean) {
  const st = unpackCommander(c);
  if (st) rememberCommander(key, st);
  if (c.scroll) c.scroll.forEach((top, side) => top > 0 && paneScroll.set(`${key}:${side}`, top));
  // Its connection's state: signed in, the pane shows the carried listing instead of "Connecting".
  if (c.conn) filesLastSeen.conns = withItem(filesLastSeen.conns, c.conn, (a, b) => a.conn === b.conn);
  // Its server, so the tab draws (a window that has no list yet starts one only for a new window:
  // the main window's Files page loads its own when shown).
  if (c.session && (first || filesLastSeen.sessions)) {
    const l = filesLastSeen.sessions ?? { sessions: [], groups: [] };
    filesLastSeen.sessions = { ...l, sessions: withItem(l.sessions, c.session, (a, b) => a.id === b.id) };
  }
  if (c.storage) filesLastSeen.storage = withItem(filesLastSeen.storage, c.storage, (a, b) => a.conn === b.conn);
  if (!first) return;
  if (c.columns) saveColumns('files', c.columns);
  if (typeof c.showLocal === 'boolean') {
    try {
      localStorage.setItem(FILES_LOCAL_KEY, c.showLocal ? '1' : '0');
    } catch {
      /* private mode: the default */
    }
  }
}

// Tabs that arrive while the Files page isn't mounted (main on another page) go into the memo;
// a mounted page hears about them and takes the memo's tabs.
const listeners = new Set<() => void>();

/**
 * A tab sent to this window: into the kept Files state, in front, where it was let go on the strip;
 * the page (if shown) follows. What it carried (lib/tab-carry.ts) makes it show at once.
 * `first`: the tab a new Files window was opened for.
 */
export function receiveTab(t: FilesTabRef, first = false) {
  const cur = filesPageMemo.get();
  const c = asFilesCarry(takeCarry(`files:${t.sessionId}`));
  const tabs = withArrived(cur.tabs, t, takeDropSlot(), !!c);
  const n = tabs.find((x) => x.sessionId === t.sessionId)?.n ?? 0;
  if (c) applyFilesCarry(c, commanderKey(t.sessionId, n), first);
  filesPageMemo.set({ ...cur, tabs, activeId: t.sessionId });
  for (const cb of listeners) cb();
}

export function onTabsReceived(cb: () => void): () => void {
  listeners.add(cb);
  return () => listeners.delete(cb);
}
