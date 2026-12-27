/**
 * A Files tab moving to another window carries what it showed (lib/tab-carry.ts): both panes
 * (folder, listing, selection, sort, filter), their scroll, the list's columns and whether this
 * computer's pane was shown, plus the connection it belongs to so the new window can draw the tab
 * before its own lists have loaded. The receiving window starts from it and refreshes in the
 * background (Commander's kept-state path). Pure, unit-tested in __tests__/files-carry.test.ts.
 */
import type { FilesConnView, StorageConn } from '@shared/files';
import type { SshSession } from '@shared/ssh';
import type { CommanderState, PaneState } from '@/lib/files';
import type { ColumnPrefs } from '@/lib/file-columns';

/** A listing longer than this is not carried (the pane lists it again, as before). */
export const CARRY_MAX_ENTRIES = 5000;

type PackedPane = Omit<PaneState, 'sel'> & { sel: { items: string[]; anchor: string | null; focus: string | null } };

export interface FilesCarry {
  v: 1;
  commander: { panes: [PackedPane, PackedPane]; active: 0 | 1 } | null;
  scroll: [number, number] | null;
  columns: ColumnPrefs | null;
  showLocal: boolean | null;
  session: SshSession | null;
  storage: StorageConn | null;
  conn: FilesConnView | null;
}

function packPane(p: PaneState): PackedPane {
  const big = (p.listing?.entries.length ?? 0) > CARRY_MAX_ENTRIES;
  return {
    ...p,
    listing: big ? null : p.listing,
    loading: false,
    sel: big ? { items: [], anchor: null, focus: null } : { items: [...p.sel.items], anchor: p.sel.anchor, focus: p.sel.focus },
  };
}

function unpackPane(p: PackedPane): PaneState {
  const items = Array.isArray(p.sel?.items) ? p.sel.items.filter((x): x is string => typeof x === 'string') : [];
  return { ...p, loading: false, sel: { items: new Set(items), anchor: p.sel?.anchor ?? null, focus: p.sel?.focus ?? null } };
}

export function packFiles(x: {
  commander: CommanderState | undefined;
  scroll: [number, number] | null;
  columns: ColumnPrefs | null;
  showLocal: boolean | null;
  session?: SshSession | null;
  storage?: StorageConn | null;
  conn?: FilesConnView | null;
}): FilesCarry {
  const c = x.commander;
  return {
    v: 1,
    commander: c ? { panes: [packPane(c.panes[0]), packPane(c.panes[1])], active: c.active } : null,
    scroll: x.scroll,
    columns: x.columns,
    showLocal: x.showLocal,
    session: x.session ?? null,
    storage: x.storage ?? null,
    conn: x.conn ?? null,
  };
}

/** The commander a carry holds (a carry that isn't one: undefined). */
export function unpackCommander(c: unknown): CommanderState | undefined {
  const x = c as FilesCarry | null;
  if (!x || x.v !== 1 || !x.commander || !Array.isArray(x.commander.panes) || x.commander.panes.length !== 2) return undefined;
  return { panes: [unpackPane(x.commander.panes[0]), unpackPane(x.commander.panes[1])], active: x.commander.active === 0 ? 0 : 1 };
}

/** A carry as sent, or null (another shape, from another build). */
export function asFilesCarry(c: unknown): FilesCarry | null {
  const x = c as FilesCarry | null;
  return x && typeof x === 'object' && x.v === 1 ? x : null;
}

/** `list` with `item` in it: added at the end when missing (one already there stays). */
export function withItem<T>(list: T[], item: T, same: (a: T, b: T) => boolean): T[] {
  const i = list.findIndex((x) => same(x, item));
  if (i < 0) return [...list, item];
  return list;
}
