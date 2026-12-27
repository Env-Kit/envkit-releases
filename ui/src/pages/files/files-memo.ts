/**
 * Files: what the page showed, kept while the user is on another page (the page unmounts on a
 * route change). The open tabs, the one in front, this computer's pane, and each commander's two
 * panes (folder, listing, selection, sort) come back as they were and refresh in the background.
 * Memory only: after a restart Files starts empty (the plan keeps only the transfer queue).
 */
import type { FilesConnView, StorageConn } from '@shared/files';
import type { SshSessionsList } from '@shared/ssh';
import type { CommanderState } from '@/lib/files';
import type { FilesTab } from './files-tabs';

export interface FilesPageState {
  tabs: FilesTab[];
  activeId: string | null;
  /** This computer alone: where it starts, bumped by every open so it starts fresh. */
  localOpen: { path: string | null; n: number };
}

/** The last sessions, storage and connections seen, so the tabs draw at once on the way back (refreshed). */
export const filesLastSeen: { sessions: SshSessionsList | null; storage: StorageConn[]; conns: FilesConnView[] } = { sessions: null, storage: [], conns: [] };

const fresh = (): FilesPageState => ({ tabs: [], activeId: null, localOpen: { path: null, n: 0 } });
let page = fresh();

export const filesPageMemo = {
  get: (): FilesPageState => page,
  set: (next: FilesPageState) => void (page = next),
  reset: () => void (page = fresh()),
};

/** A commander's key: a server tab's (restarted when `n` is bumped), or this computer alone's (null). */
export const commanderKey = (sessionId: string | null, n: number) => `${sessionId ?? 'local'}:${n}`;

const panes = new Map<string, CommanderState>();
/** Each pane's list scroll (`<commander key>:<side>`), so a pane comes back (or lands in another window) where it was. */
const scrolls = new Map<string, number>();

export const paneScroll = {
  get: (key: string): number | undefined => scrolls.get(key),
  set: (key: string, top: number) => void scrolls.set(key, top),
};

/** Whether this computer's pane shows next to a server (localStorage). */
export const FILES_LOCAL_KEY = 'envkit.files.showLocal';

export function rememberCommander(key: string, st: CommanderState) {
  panes.set(key, st);
}

/** A kept commander, never stuck loading (the listing it waited for went to the unmounted page). */
export function recallCommander(key: string): CommanderState | undefined {
  const st = panes.get(key);
  if (!st) return undefined;
  return { ...st, panes: [{ ...st.panes[0], loading: false }, { ...st.panes[1], loading: false }] };
}

/** Drops the commanders of tabs that closed or started fresh. */
export function pruneCommanders(keep: Iterable<string>) {
  const k = new Set(keep);
  for (const key of [...panes.keys()]) if (!k.has(key)) panes.delete(key);
  for (const key of [...scrolls.keys()]) if (!k.has(key.slice(0, key.lastIndexOf(':')))) scrolls.delete(key);
}
