/**
 * Servers → SSH: the SFTP panel on the left of a terminal tab (design S2). It follows the
 * terminal's folder (OSC 7 from EnvKit's prompt hook, or the daemon's probe) while "Following
 * terminal" is on; browsing by hand pauses that until the chip is pressed again. Files dropped
 * on it upload into the folder (or the folder row under the pointer).
 *
 * A file manager as in Finder / Explorer: click selects, Ctrl (Cmd on macOS) toggles, Shift
 * selects a range, a rubber band drawn on empty space selects what it touches; the right-click
 * menu and the keyboard shortcuts (lib/sftp.ts, shown in the menu) act on the selection:
 * download, cut / copy / paste on the server, duplicate, rename, permissions, delete. Dragging
 * the selection onto a folder row, `..` or a breadcrumb moves it there. Double-click (or
 * Enter) opens a folder or a file in the editor over the terminal (FileEditor); Space previews.
 * Shortcuts act only while the file list has the focus, never in the terminal.
 */
import { useCallback, useEffect, useMemo, useReducer, useRef, useState, type DragEvent, type KeyboardEvent as RKeyboardEvent, type MouseEvent as RMouseEvent, type PointerEvent as RPointerEvent, type ReactNode, type Ref } from 'react';
import { createPortal } from 'react-dom';
import { useTranslation } from 'react-i18next';
import type { FilesSearchHit } from '@shared/files';
import type { SftpCaps, SftpEntry, SftpListing } from '@shared/ssh';
import { Icon, type IconName } from '@/components/Icon';
import { Modal } from '@/components/ui/Modal';
import { OverflowMenu } from '@/components/ui/OverflowMenu';
import { Button, IconButton, Input } from '@/components/ui/primitives';
import { copyText } from '@/lib/clipboard';
import { envkit } from '@/lib/envkit';
import type { ContextAction } from '@/lib/context-actions';
import { useSeenFeature } from '@/lib/seen-feature';
import {
  bandBox,
  bandSelect,
  clickSelect,
  commandFor,
  EMPTY_SELECTION,
  focusMoveFor,
  internalDragEnd,
  isTypeAhead,
  landedNames,
  moveFocus,
  nativeDragEnds,
  pruneSelection,
  selectAll,
  selectOnly,
  shortcutLabel,
  typeAhead,
  type Box,
  type Selection,
  type SftpCommand,
} from '@/lib/sftp';
import { tabMemo } from '@/lib/ssh-tab-memo';
import { breadcrumbs, entryIsDir, followReducer, joinPath, parentPath, sortEntries, type FollowState } from '@/lib/ssh';
import { useToast } from '@/lib/toast';
import { cn } from '@/lib/utils';
import { FileSearch, SearchButton } from '@/components/files/FileSearch';
import { FileList, rowTitle } from '@/components/files/FileList';
import { defaultColumns, toggleColumn, useColumnPrefs, type ColumnPrefs } from '@/lib/file-columns';
import { useFileSearch } from '@/lib/file-search';
import { sortFiles, type Sort } from '@/lib/files';
import { PathCrumbs } from '@/components/files/PathCrumbs';
import { PermissionsDialog, type PermItem } from './PermissionsDialog';

const errText = (e: unknown) => (e instanceof Error ? e.message : e && typeof e === 'object' && 'message' in e ? String((e as { message?: unknown }).message ?? '') : String(e));
const errCode = (e: unknown) => (e && typeof e === 'object' && 'code' in e ? String((e as { code?: unknown }).code ?? '') : '');
const baseName = (p: string) => p.slice(p.lastIndexOf('/') + 1);
const NO_CAPS: SftpCaps = { chmod: false, owners: false, copy: false, downloadTo: false };
const FEATURE = 'feat-ssh-sftp-files';

// Kept for the tests and callers that read it from here (it lives with the shared list now).
export { rowTitle };

export interface SftpViewProps {
  listing: SftpListing | null;
  loading: boolean;
  error: string | null;
  following: boolean;
  canFollow: boolean;
  showHidden: boolean;
  /** The selected names (and the row with the keyboard focus). */
  selection?: ReadonlySet<string>;
  focusName?: string | null;
  /** Names cut to the panel's clipboard (drawn faded). */
  cutNames?: ReadonlySet<string>;
  /** The Permissions column (when no `columns` are given). */
  showPerms?: boolean;
  /** The list's columns (Servers keeps one copy for every panel) and their changes. */
  columns?: ColumnPrefs;
  onColumns?: (next: ColumnPrefs) => void;
  /** The folder filter (null: closed). */
  filter?: string | null;
  onFilter?: (q: string | null) => void;
  /** The file open in the editor (its row is marked). */
  openName?: string | null;
  /** Rows that just arrived or changed (an upload landed, a copy, a new file): a brief flash. */
  flashNames?: ReadonlySet<string>;
  dropActive: boolean;
  dropTarget: string | null;
  /** The folder (full path) a dragged selection would move into. */
  moveTarget?: string | null;
  /** The rubber band, in the list's content coordinates. */
  band?: Box | null;
  lang: string;
  onNavigate: (path: string) => void;
  onUp: () => void;
  onRefresh: () => void;
  onToggleFollow: () => void;
  onRowClick?: (e: SftpEntry, ev: RMouseEvent) => void;
  onRowPointerDown?: (e: SftpEntry, ev: RPointerEvent) => void;
  onRowContextMenu?: (e: SftpEntry) => void;
  onListPointerDown?: (ev: RPointerEvent<HTMLDivElement>) => void;
  onKeyDown?: (ev: RKeyboardEvent) => void;
  onClearSelection?: () => void;
  onOpen: (e: SftpEntry) => void;
  /** The right-click / Menu-key actions of a row, and of the list's empty space. */
  rowActions?: (e: SftpEntry) => ContextAction[];
  listActions?: () => ContextAction[];
  menuItems: { id: string; label: string; icon: IconName; newDot?: string; onSelect: () => void }[];
  onUploadClick: () => void;
  dropHandlers: {
    onDragOver: (e: DragEvent) => void;
    onDragLeave: (e: DragEvent) => void;
    onDrop: (e: DragEvent) => void;
  };
  onRowDragOver: (name: string | null) => void;
  listRef?: Ref<HTMLDivElement>;
  filterRef?: Ref<HTMLInputElement>;
  /** The button that opens the search below this folder, and the search, shown instead of the list. */
  searchButton?: ReactNode;
  search?: ReactNode;
}

const DEFAULT_SERVER_COLUMNS = defaultColumns('servers');

/** The rows in view: sorted, dotfiles hidden unless asked, the filter applied. */
export function visibleEntries(listing: SftpListing | null, showHidden: boolean, filter: string | null | undefined, sort?: Sort): SftpEntry[] {
  const all = listing ? (sort ? sortFiles(listing.entries, sort, showHidden) : sortEntries(listing.entries, showHidden)) : [];
  const q = (filter ?? '').trim().toLocaleLowerCase();
  return q ? all.filter((e) => e.name.toLocaleLowerCase().includes(q)) : all;
}

/** The panel as drawn (no data loading here; testable). */
export function SftpView(p: SftpViewProps) {
  const { t } = useTranslation();
  const listRef = useRef<HTMLDivElement | null>(null);
  const setListRef = (el: HTMLDivElement | null) => {
    listRef.current = el;
    if (typeof p.listRef === 'function') p.listRef(el);
    else if (p.listRef) (p.listRef as { current: HTMLDivElement | null }).current = el;
  };
  const columns = p.columns ?? (p.showPerms ? toggleColumn(defaultColumns('servers'), 'perm') : undefined);
  const entries = visibleEntries(p.listing, p.showHidden, p.filter, columns?.sort);
  const path = p.listing?.path ?? null;
  const crumbs = path ? breadcrumbs(path) : [];
  const count = p.selection?.size ?? 0;
  const up = path ? parentPath(path) : null;
  return (
    <aside className={cn('ssh-sftp', p.dropActive && 'drop')} aria-label={t('ssh.sftpTitle')} {...p.dropHandlers}>
      <div className="ssh-sftp-head">
        <div className="flex min-w-0 items-center gap-1.5">
          <PathCrumbs crumbs={crumbs} label={t('ssh.path')} title={path ?? ''} moveTarget={p.moveTarget} onNavigate={p.onNavigate} />
          <IconButton size="xs" label={t('ssh.up')} disabled={!path || path === '/'} onClick={p.onUp}>
            <Icon name="arrowUp" size={16} />
          </IconButton>
          <IconButton size="xs" label={t('ssh.refresh')} busy={p.loading} onClick={p.onRefresh}>
            <Icon name="refresh" size={16} />
          </IconButton>
          <OverflowMenu label={t('ssh.filesMenu')} items={p.menuItems} />
        </div>
        <div className="ssh-sftp-meta">
          {p.canFollow && (
            // A short label that never wraps; the full one and the hint are the tooltip and the name.
            <button
              type="button"
              className={cn('ssh-follow', p.following && 'on')}
              aria-pressed={p.following}
              aria-label={p.following ? t('ssh.following') : t('ssh.followPaused')}
              onClick={p.onToggleFollow}
              title={`${p.following ? t('ssh.following') : t('ssh.followPaused')}: ${p.following ? t('ssh.followingHint') : t('ssh.followPausedHint')}`}
            >
              <Icon name="link" size={14} className="shrink-0" />
              <span className="ssh-follow-label">{p.following ? t('ssh.followingShort') : t('ssh.followPausedShort')}</span>
            </button>
          )}
          <span className="grow" />
          {count > 1 ? (
            <span className="ssh-selchip" role="status">
              {t('ssh.sel.count', { count })}
              <button type="button" aria-label={t('ssh.sel.clear')} title={t('ssh.sel.clear')} onClick={p.onClearSelection}>
                <Icon name="dismiss" size={12} />
              </button>
            </span>
          ) : (
            <span className="shrink-0 whitespace-nowrap text-xs text-text-muted">{p.listing ? t('ssh.items', { count: entries.length }) : ''}</span>
          )}
          {p.searchButton}
          <IconButton size="xs" label={t('ssh.upload')} onClick={p.onUploadClick} disabled={!path}>
            <Icon name="upload" size={15} />
          </IconButton>
        </div>
        {p.filter !== null && p.filter !== undefined && (
          <div className="ssh-filter">
            <Icon name="filter" size={13} aria-hidden />
            <input
              ref={p.filterRef}
              type="search"
              dir="auto"
              value={p.filter}
              placeholder={t('ssh.filter')}
              aria-label={t('ssh.filter')}
              spellCheck={false}
              onChange={(e) => p.onFilter?.(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === 'Escape') {
                  e.preventDefault();
                  e.stopPropagation();
                  p.onFilter?.(null);
                } else if (e.key === 'ArrowDown' || e.key === 'Enter') {
                  e.preventDefault();
                  (listRef.current?.querySelector('[data-name]') as HTMLElement | null)?.focus();
                }
              }}
            />
            <button type="button" aria-label={t('ssh.sel.clear')} onClick={() => p.onFilter?.(null)}>
              <Icon name="dismiss" size={12} />
            </button>
          </div>
        )}
      </div>
      {p.search ?? (
        <FileList
          entries={entries}
          here={path}
          up={path && path !== '/' ? up : null}
          loading={p.loading}
          error={p.error}
          listed={!!p.listing}
          filtered={!!p.filter}
          truncated={p.listing?.truncated}
          selection={p.selection}
          focusName={p.focusName}
          cutNames={p.cutNames}
          columns={columns ?? DEFAULT_SERVER_COLUMNS}
          onColumns={p.onColumns}
          openName={p.openName}
          flashNames={p.flashNames}
          dropTarget={p.dropTarget}
          moveTarget={p.moveTarget}
          band={p.band}
          lang={p.lang}
          label={t('ssh.sftpTitle')}
          onUp={p.onUp}
          onOpen={p.onOpen}
          onRowClick={p.onRowClick}
          onRowPointerDown={p.onRowPointerDown}
          onRowContextMenu={p.onRowContextMenu}
          onListPointerDown={p.onListPointerDown}
          onKeyDown={p.onKeyDown}
          rowActions={p.rowActions}
          listActions={p.listActions}
          onRowDragOver={p.onRowDragOver}
          listRef={setListRef}
        />
      )}
    </aside>
  );
}

type Ask =
  | { kind: 'mkdir' }
  | { kind: 'newfile' }
  | { kind: 'rename'; entry: SftpEntry }
  | { kind: 'delete'; entry: SftpEntry }
  | { kind: 'protected'; entry: SftpEntry }
  | { kind: 'deleteMany'; entries: SftpEntry[] }
  | { kind: 'perms'; items: PermItem[] }
  | { kind: 'overwrite'; paths: string[]; dir: string; conflicts: string[] };

interface Clip {
  mode: 'copy' | 'cut';
  paths: string[];
  from: string;
}

interface Drag {
  names: string[];
  x: number;
  y: number;
  over: string | null;
}

/** Where a dragged selection would land: the folder under the pointer, never itself, one of the dragged folders or inside one, nor the folder they are in. */
export function moveTargetAt(dropdir: string | null, dragged: readonly string[], from: string): string | null {
  if (!dropdir || dropdir === from) return null;
  if (dragged.some((p) => dropdir === p || dropdir.startsWith(`${p.replace(/\/+$/, '')}/`))) return null;
  return dropdir;
}

/** The last folder and listing per tab: brought back to front, the panel shows them at once and reloads in the background. */
const lastFiles = tabMemo<{ follow: FollowState; listing: SftpListing | null }>(undefined, undefined, 'files');

export function SftpPanel({
  tab,
  cwd,
  connected,
  defaultFollow,
  refreshTick = 0,
  landed = null,
  openPath = null,
  onTransfer,
  onOpenTerminalHere,
  onOpenFile,
  onOpenInFiles,
}: {
  tab: string;
  cwd: string | null;
  connected: boolean;
  defaultFollow: boolean;
  /** Bumped after the editor saved: the listing loads again. */
  refreshTick?: number;
  /** Uploads that finished (remote file paths; `seq` bumps each time): the folder shown reloads when they landed in it. */
  landed?: { seq: number; paths: string[] } | null;
  /** Files: this server at `path` (the main window only; none in a torn-off one). */
  onOpenInFiles?: (path: string) => void;
  /** The path open in the editor. */
  openPath?: string | null;
  onTransfer: () => void;
  onOpenTerminalHere: (path: string) => void;
  /** Open a file in the editor (`edit`: writable at once). */
  onOpenFile?: (path: string, edit: boolean) => void;
}) {
  const { t, i18n } = useTranslation();
  const toast = useToast();
  const api = envkit.ssh;
  const mac = envkit.platform === 'darwin';
  const caps: SftpCaps = api?.sftp.caps?.() ?? NO_CAPS;
  const feature = useSeenFeature(FEATURE);
  const [follow, dispatch] = useReducer(followReducer, null, (): FollowState => lastFiles.get(tab)?.follow ?? { following: defaultFollow, path: defaultFollow ? cwd : null });
  const [listing, setListing] = useState<SftpListing | null>(() => lastFiles.get(tab)?.listing ?? null);
  useEffect(() => lastFiles.set(tab, { follow, listing }), [tab, follow, listing]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [showHidden, setShowHidden] = useState(() => {
    try {
      return localStorage.getItem('envkit.ssh.hidden') === '1';
    } catch {
      return false;
    }
  });
  const [columns, setColumns] = useColumnPrefs('servers');
  const showPerms = !columns.hidden.includes('perm');
  const [sel, setSelState] = useState<Selection>(EMPTY_SELECTION);
  const selRef = useRef<Selection>(EMPTY_SELECTION);
  const setSel = useCallback((s: Selection) => {
    selRef.current = s;
    setSelState(s);
  }, []);
  const [clip, setClip] = useState<Clip | null>(null);
  const [filter, setFilter] = useState<string | null>(null);
  const [band, setBand] = useState<Box | null>(null);
  const [drag, setDrag] = useState<Drag | null>(null);
  const [dropActive, setDropActive] = useState(false);
  const [dropTarget, setDropTarget] = useState<string | null>(null);
  const [flash, setFlash] = useState<ReadonlySet<string>>(() => new Set());
  const flashTimer = useRef<number | undefined>(undefined);
  const [ask, setAsk] = useState<Ask | null>(null);
  const [text, setText] = useState('');
  const [busy, setBusy] = useState(false);
  const seq = useRef(0);
  const listRef = useRef<HTMLDivElement>(null);
  const filterRef = useRef<HTMLInputElement>(null);
  const typed = useRef({ text: '', at: 0 });
  const dragged = useRef(false);
  /** A search result to select once its folder is listed (`dir` as asked for: the listing may call it by another path). */
  const goingTo = useRef<{ dir: string; name: string; listed: boolean } | null>(null);

  const load = useCallback(
    async (path?: string | null) => {
      if (!api || !connected) return;
      const mine = ++seq.current;
      // On the way to a search result: any other folder gives it up.
      if (goingTo.current && goingTo.current.dir !== path) goingTo.current = null;
      setLoading(true);
      try {
        const l = await api.sftp.list(tab, path ?? undefined);
        if (mine !== seq.current) return;
        if (goingTo.current) goingTo.current.listed = true;
        setListing(l);
        setError(null);
      } catch (e) {
        if (mine === seq.current) {
          goingTo.current = null;
          setError(errText(e));
        }
      } finally {
        if (mine === seq.current) setLoading(false);
      }
    },
    [api, tab, connected],
  );

  // The terminal's folder, while following.
  useEffect(() => dispatch({ type: 'cwd', cwd }), [cwd]);
  useEffect(() => {
    if (!connected) return;
    void load(follow.path);
  }, [follow.path, connected, load]);

  const navigate = (path: string) => {
    if (path === follow.path) void load(path);
    dispatch({ type: 'browse', path });
  };
  const here = listing?.path ?? follow.path ?? null;
  // The editor saved: sizes and dates change.
  const firstTick = useRef(refreshTick);
  useEffect(() => {
    if (refreshTick !== firstTick.current) void load(listing?.path ?? follow.path);
    // eslint-disable-next-line react-hooks/exhaustive-deps -- only on a save
  }, [refreshTick]);

  /** Loads the folder again, then flashes `names` (new or changed rows) and scrolls the first into view. */
  const reloadAndFlash = useCallback(
    async (dir: string | null, names: readonly string[]) => {
      await load(dir);
      if (!names.length) return;
      window.clearTimeout(flashTimer.current);
      setFlash(new Set(names));
      requestAnimationFrame(() =>
        requestAnimationFrame(() => {
          const el = listRef.current?.querySelector<HTMLElement>(`[data-name="${CSS.escape(names[0])}"]`);
          el?.scrollIntoView({ block: 'nearest' });
        }),
      );
      flashTimer.current = window.setTimeout(() => setFlash(new Set()), 1800);
    },
    [load],
  );
  useEffect(() => () => window.clearTimeout(flashTimer.current), []);
  // An upload finished: the folder shown reloads when it landed there (or in a folder of it).
  const hereRef = useRef<string | null>(null);
  hereRef.current = here;
  const firstLanded = useRef(landed?.seq ?? 0);
  useEffect(() => {
    if (!landed || landed.seq === firstLanded.current) return;
    firstLanded.current = landed.seq;
    const names = landedNames(hereRef.current, landed.paths);
    if (names.length) void reloadAndFlash(hereRef.current, names);
  }, [landed, reloadAndFlash]);

  const entries = useMemo(() => visibleEntries(listing, showHidden, filter, columns.sort), [listing, showHidden, filter, columns.sort]);
  const names = useMemo(() => entries.map((e) => e.name), [entries]);
  const byName = useMemo(() => new Map((listing?.entries ?? []).map((e) => [e.name, e])), [listing]);
  // Another folder: a fresh selection and no filter; a reload keeps what is still there.
  const shownPath = listing?.path ?? null;
  useEffect(() => {
    setSel(EMPTY_SELECTION);
    setFilter(null);
  }, [shownPath, setSel]);
  useEffect(() => {
    const next = pruneSelection(selRef.current, names);
    if (next !== selRef.current) setSel(next);
  }, [names, setSel]);

  const focusRow = (name: string | null) => {
    if (name === null) return;
    requestAnimationFrame(() => {
      const el = listRef.current?.querySelector<HTMLElement>(`[data-name="${CSS.escape(name)}"]`);
      el?.focus({ preventScroll: true });
      el?.scrollIntoView({ block: 'nearest' });
    });
  };

  /** What an action applies to: the selection when the row is in it, else that row alone. */
  const targetsFor = (e?: SftpEntry): SftpEntry[] => {
    const s = selRef.current;
    if (e && !s.items.has(e.name)) return [e];
    return [...s.items].map((n) => byName.get(n)).filter((x): x is SftpEntry => !!x);
  };
  const pathOf = (e: SftpEntry) => (here ? joinPath(here, e.name) : e.name);

  const upload = async (paths: string[], dir: string, overwrite = false) => {
    if (!api || paths.length === 0) return;
    try {
      const r = await api.sftp.upload(tab, paths, dir, overwrite);
      if (r.conflicts.length > 0) return setAsk({ kind: 'overwrite', paths, dir, conflicts: r.conflicts });
      onTransfer();
    } catch (e) {
      toast.error(errText(e), { reported: false });
    }
  };

  const failNote = (key: string, failed: { error: string }[]) => {
    if (failed.length) toast.error(t(key, { count: failed.length, error: failed[0].error }), { reported: false });
  };

  const download = async (list: SftpEntry[]) => {
    if (!api || !here || list.length === 0) return;
    try {
      if (list.length === 1 && !entryIsDir(list[0])) {
        const r = await api.sftp.download(tab, pathOf(list[0]), list[0].name);
        if (r) onTransfer();
        return;
      }
      if (!api.sftp.downloadTo) return;
      const r = await api.sftp.downloadTo(tab, list.map(pathOf));
      if (!r) return;
      if (r.ids.length) onTransfer();
      failNote('ssh.downloadFailed', r.failed);
    } catch (err) {
      toast.error(errText(err), { reported: false });
    }
  };

  const open = (e: SftpEntry, edit = false) => {
    if (!here) return;
    if (entryIsDir(e)) navigate(joinPath(here, e.name));
    else if (onOpenFile) onOpenFile(joinPath(here, e.name), edit);
    else void download([e]);
  };

  /** Moves into `dir` (rename one by one; a name that exists there is refused). */
  const move = async (paths: string[], dir: string) => {
    if (!api) return;
    const failed: { error: string }[] = [];
    let moved = 0;
    const movedNames: string[] = [];
    for (const p of paths) {
      if (parentPath(p) === dir) continue;
      if (dir === p || dir.startsWith(`${p}/`)) {
        failed.push({ error: t('ssh.intoItself') });
        continue;
      }
      try {
        await api.sftp.rename(tab, p, joinPath(dir, baseName(p)));
        moved++;
        movedNames.push(baseName(p));
      } catch (e) {
        failed.push({ error: errText(e) });
      }
    }
    failNote('ssh.moveFailed', failed);
    // Pasted here: the moved rows flash; moved into a folder of this one: that folder does.
    if (moved > 0) void reloadAndFlash(here, dir === here ? movedNames : landedNames(here, [joinPath(dir, '_')]));
    return moved;
  };

  const copyInto = async (paths: string[], dir: string) => {
    if (!api?.sftp.copy) return;
    setBusy(true);
    try {
      const r = await api.sftp.copy(tab, paths, dir);
      failNote('ssh.copyFailed', r.failed);
      if (dir === here) {
        const made = r.paths.filter((x) => parentPath(x) === dir).map(baseName);
        await reloadAndFlash(here, made);
        if (made.length) setSel(selectOnly(...made));
      }
    } catch (e) {
      toast.error(errText(e), { reported: false });
    } finally {
      setBusy(false);
    }
  };

  const paste = async () => {
    if (!clip || !here) return;
    if (clip.mode === 'cut') {
      const moved = await move(clip.paths, here);
      if (moved !== undefined) setClip(null);
      return;
    }
    await copyInto(clip.paths, here);
  };

  const duplicate = async (list: SftpEntry[]) => {
    if (!api || !here || list.length === 0) return;
    if (caps.copy) return copyInto(list.map(pathOf), here);
    const e = list[0];
    if (list.length !== 1 || entryIsDir(e)) return;
    try {
      const r = await api.sftp.duplicate(tab, pathOf(e));
      await reloadAndFlash(here, [baseName(r.path)]);
      setSel(selectOnly(baseName(r.path)));
    } catch (err) {
      toast.error(errText(err), { reported: false });
    }
  };

  const askDelete = (list: SftpEntry[]) => {
    if (list.length === 1) setAsk({ kind: 'delete', entry: list[0] });
    else if (list.length > 1) setAsk({ kind: 'deleteMany', entries: list });
  };

  const deleteMany = async (list: SftpEntry[]) => {
    if (!api) return;
    setBusy(true);
    const failed: { error: string }[] = [];
    for (const e of list) {
      try {
        await api.sftp.remove(tab, pathOf(e));
      } catch (err) {
        failed.push({ error: errCode(err) === 'PROTECTED' ? t('ssh.protectedSkip', { name: e.name }) : errText(err) });
      }
    }
    setBusy(false);
    setAsk(null);
    failNote('ssh.deleteFailed', failed);
    void load(here);
  };

  const openPerms = (list: SftpEntry[]) => {
    if (!caps.chmod || list.length === 0) return;
    feature.markSeen();
    setAsk({ kind: 'perms', items: list.map((e) => ({ name: e.name, path: pathOf(e), isDir: entryIsDir(e) && e.kind !== 'link', perm: e.perm, owner: e.owner, group: e.group, uid: e.uid, gid: e.gid })) });
  };

  const copyPaths = (list: SftpEntry[]) => {
    const text = list.length ? list.map(pathOf).join('\n') : (here ?? '');
    if (text) void copyText(text).then((ok) => ok && toast.success(t('ssh.copied')));
  };

  const run = async (fn: () => Promise<unknown>, flashName?: string) => {
    try {
      await fn();
      setAsk(null);
      void reloadAndFlash(here, flashName ? [flashName] : []);
    } catch (e) {
      if (errCode(e) === 'PROTECTED' && ask && (ask.kind === 'delete' || ask.kind === 'protected')) {
        setText('');
        return setAsk({ kind: 'protected', entry: ask.entry });
      }
      toast.error(errText(e), { reported: false });
    }
  };

  const remember = (key: string, on: boolean) => {
    try {
      localStorage.setItem(key, on ? '1' : '0');
    } catch {
      /* per-viewer convenience only */
    }
  };
  const toggleHidden = () => {
    remember('envkit.ssh.hidden', !showHidden);
    setShowHidden(!showHidden);
  };
  const togglePerms = () => {
    feature.markSeen();
    setColumns((c) => toggleColumn(c, 'perm'));
  };

  const dropPaths = (e: DragEvent): string[] => {
    const files = Array.from(e.dataTransfer?.files ?? []);
    return files.map((f) => envkit.dialog.pathForFile(f)).filter((p): p is string => typeof p === 'string' && p.length > 0);
  };

  const pickUpload = async () => {
    if (!api || !here) return;
    const paths = await api.sftp.pickUpload().catch(() => []);
    await upload(paths, here);
  };

  const openFilter = () => {
    setFilter((f) => f ?? '');
    requestAnimationFrame(() => filterRef.current?.focus());
  };

  // Search by name below this folder (over this tab's connection).
  const [searching, setSearching] = useState(false);
  const search = useFileSearch(envkit.files, { tab });
  const closeSearch = () => {
    setSearching(false);
    requestAnimationFrame(() => listRef.current?.focus());
  };
  const goTo = (h: FilesSearchHit) => {
    setSearching(false);
    const dir = h.targetDir ? h.path : parentPath(h.path);
    if (!dir) return;
    goingTo.current = h.targetDir ? null : { dir, name: h.name, listed: false };
    if (!h.targetDir) {
      // Nothing may hide the row it goes to.
      setFilter(null);
      if (h.name.startsWith('.')) setShowHidden(true);
    }
    navigate(dir);
    if (h.targetDir) requestAnimationFrame(() => listRef.current?.focus());
  };
  useEffect(() => {
    const to = goingTo.current;
    if (!to?.listed || !listing) return;
    goingTo.current = null;
    if (!listing.entries.some((e) => e.name === to.name)) {
      toast.info(t('files.search.notListed', { name: to.name }));
      return;
    }
    setSel(selectOnly(to.name));
    requestAnimationFrame(() => focusRow(to.name));
    // eslint-disable-next-line react-hooks/exhaustive-deps -- only when a listing arrives
  }, [listing]);

  const newFile = () => (setText(''), setAsk({ kind: 'newfile' }));
  const newFolder = () => (setText(''), setAsk({ kind: 'mkdir' }));

  // Files (the two-pane manager) for this server; new with the Files page.
  const openInFilesSeen = useSeenFeature('feat-ssh-open-in-files');
  const menuItems: SftpViewProps['menuItems'] = [
    { id: 'newfile', label: t('ssh.newFile'), icon: 'filePlus', onSelect: newFile },
    { id: 'mkdir', label: t('ssh.newFolder'), icon: 'folderPlus', onSelect: newFolder },
    { id: 'upload', label: t('ssh.uploadFiles'), icon: 'upload', onSelect: () => void pickUpload() },
    { id: 'hidden', label: showHidden ? t('ssh.hideHidden') : t('ssh.showHidden'), icon: showHidden ? 'eyeOff' : 'eye', onSelect: toggleHidden },
    { id: 'perms', label: showPerms ? t('ssh.hidePerms') : t('ssh.showPerms'), icon: 'lock', newDot: feature.seen ? undefined : t('nav.newFeature'), onSelect: togglePerms },
    { id: 'filter', label: t('ssh.filter'), icon: 'filter', onSelect: openFilter },
    ...(here ? [{ id: 'copy', label: t('ssh.copyPath'), icon: 'copy' as const, onSelect: () => void copyText(here) }] : []),
    ...(here ? [{ id: 'cdhere', label: t('ssh.openTerminalHere'), icon: 'terminal' as const, onSelect: () => onOpenTerminalHere(here) }] : []),
    ...(here && onOpenInFiles
      ? [
          {
            id: 'files',
            label: t('files.openInFiles'),
            icon: 'folder' as const,
            newDot: openInFilesSeen.seen ? undefined : t('nav.newFeature'),
            onSelect: () => {
              openInFilesSeen.markSeen();
              onOpenInFiles(here);
            },
          },
        ]
      : []),
  ];

  const sc = (cmd: SftpCommand) => shortcutLabel(cmd, mac);

  /** The clipboard / edit group of the menu, for `list` (may be empty: paste only). */
  const editActions = (list: SftpEntry[]): ContextAction[] => {
    const paths = list.map(pathOf);
    const out: ContextAction[] = [];
    if (list.length) out.push({ id: 'cut', label: t('ssh.cut'), icon: 'scissors', shortcut: sc('cut'), separatorBefore: true, onSelect: () => here && setClip({ mode: 'cut', paths, from: here }) });
    if (list.length && caps.copy) out.push({ id: 'copy-items', label: t('ssh.copyItems'), icon: 'copy', shortcut: sc('copy'), onSelect: () => here && setClip({ mode: 'copy', paths, from: here }) });
    if (clip && (clip.mode === 'cut' || caps.copy)) out.push({ id: 'paste', label: t('ssh.paste'), icon: 'clipboard', shortcut: sc('paste'), separatorBefore: out.length === 0, onSelect: () => void paste() });
    return out;
  };

  // Right-click (or the Menu key / Shift+F10) on a row: what you do with it, or with the whole
  // selection when it is part of one; on the list's empty space: what you do in this folder.
  const rowActions = (e: SftpEntry): ContextAction[] => {
    const list = targetsFor(e);
    if (list.length > 1) {
      return [
        ...(caps.downloadTo ? [{ id: 'dl', label: t('ssh.download'), icon: 'download' as const, onSelect: () => void download(list) }] : []),
        ...editActions(list),
        ...(caps.copy ? [{ id: 'dup', label: t('ssh.duplicate'), icon: 'duplicate' as const, shortcut: sc('duplicate'), onSelect: () => void duplicate(list) }] : []),
        { id: 'copy-paths', label: t('ssh.copyPaths'), icon: 'link', shortcut: sc('copyPath'), onSelect: () => copyPaths(list) },
        ...(caps.chmod ? [{ id: 'perms', label: t('ssh.permissions'), icon: 'lock' as const, shortcut: sc('permissions'), onSelect: () => openPerms(list) }] : []),
        { id: 'del', label: t('ssh.deleteN', { count: list.length }), icon: 'trash', danger: true, shortcut: sc('delete'), separatorBefore: true, onSelect: () => askDelete(list) },
      ];
    }
    const dir = entryIsDir(e);
    const full = pathOf(e);
    const files: ContextAction[] = dir
      ? [
          { id: 'open', label: t('ssh.open'), icon: 'folder', shortcut: sc('open'), onSelect: () => open(e) },
          { id: 'cd', label: t('ssh.openTerminalHere'), icon: 'terminal', onSelect: () => onOpenTerminalHere(full) },
          ...(caps.downloadTo ? [{ id: 'dl', label: t('ssh.download'), icon: 'download' as const, onSelect: () => void download([e]) }] : []),
        ]
      : [
          ...(onOpenFile
            ? [
                { id: 'open', label: t('ssh.open'), icon: 'eye' as const, shortcut: sc('quickLook'), onSelect: () => open(e) },
                { id: 'edit', label: t('ssh.edit'), icon: 'fileCode' as const, shortcut: sc('open'), onSelect: () => open(e, true) },
              ]
            : []),
          { id: 'dl', label: t('ssh.download'), icon: 'download', onSelect: () => void download([e]) },
        ];
    return [
      ...files,
      ...editActions([e]),
      { id: 'rename', label: t('ssh.rename'), icon: 'edit', shortcut: sc('rename'), separatorBefore: true, onSelect: () => (setText(e.name), setAsk({ kind: 'rename', entry: e })) },
      ...(dir && !caps.copy ? [] : [{ id: 'dup', label: t('ssh.duplicate'), icon: 'duplicate' as const, shortcut: sc('duplicate'), onSelect: () => void duplicate([e]) }]),
      { id: 'copy', label: t('ssh.copyPath'), icon: 'link', shortcut: sc('copyPath'), onSelect: () => copyPaths([e]) },
      ...(caps.chmod ? [{ id: 'perms', label: t('ssh.permissions'), icon: 'lock' as const, shortcut: sc('permissions'), onSelect: () => openPerms([e]) }] : []),
      { id: 'del', label: t('ssh.delete'), icon: 'trash', danger: true, shortcut: sc('delete'), onSelect: () => askDelete([e]) },
      ...folderActions(true),
    ];
  };
  const folderActions = (sep: boolean): ContextAction[] =>
    here
      ? [
          { id: 'newfile', label: t('ssh.newFile'), icon: 'filePlus', shortcut: sc('newFile'), separatorBefore: sep, onSelect: newFile },
          { id: 'mkdir', label: t('ssh.newFolder'), icon: 'folderPlus', shortcut: sc('newFolder'), onSelect: newFolder },
          { id: 'upload', label: t('ssh.uploadHere'), icon: 'upload', onSelect: () => void pickUpload() },
          ...(sep ? [{ id: 'refresh', label: t('ssh.refresh'), icon: 'refresh' as const, shortcut: sc('refresh'), onSelect: () => void load(here) }] : []),
        ]
      : [];
  const listActions = (): ContextAction[] =>
    here
      ? [
          ...folderActions(false),
          { id: 'refresh', label: t('ssh.refresh'), icon: 'refresh', shortcut: sc('refresh'), onSelect: () => void load(here) },
          ...editActions([]),
          { id: 'select-all', label: t('ssh.selectAll'), icon: 'selectAll', shortcut: sc('selectAll'), separatorBefore: true, onSelect: () => setSel(selectAll(names, selRef.current)) },
          { id: 'filter', label: t('ssh.filter'), icon: 'filter', shortcut: sc('find'), onSelect: openFilter },
          ...(envkit.files ? [{ id: 'search', label: t('files.search.title'), icon: 'search' as const, shortcut: sc('search'), onSelect: () => setSearching(true) }] : []),
          { id: 'copy-here', label: t('ssh.copyPath'), icon: 'copy', separatorBefore: true, onSelect: () => void copyText(here) },
          { id: 'cd-here', label: t('ssh.openTerminalHere'), icon: 'terminal', onSelect: () => onOpenTerminalHere(here) },
          { id: 'hidden', label: showHidden ? t('ssh.hideHidden') : t('ssh.showHidden'), icon: showHidden ? 'eyeOff' : 'eye', onSelect: toggleHidden },
        ]
      : [];

  // ── keyboard (only while the list has the focus) ─────────────────────────────────────────
  const onKeyDown = (ev: RKeyboardEvent) => {
    if (!here || ask) return;
    const s = selRef.current;
    const mv = focusMoveFor(ev);
    if (mv) {
      ev.preventDefault();
      const next = moveFocus(s, names, mv, ev.shiftKey);
      setSel(next);
      focusRow(next.focus);
      return;
    }
    const cmd = commandFor(ev, mac);
    // Type-to-find (a space continues a name being typed).
    const now = Date.now();
    const typing = now - typed.current.at < 800 && typed.current.text.length > 0;
    if ((cmd === null && isTypeAhead(ev)) || (cmd === 'quickLook' && typing)) {
      typed.current = { text: (typing ? typed.current.text : '') + ev.key, at: now };
      const hit = typeAhead(names, typed.current.text, s.focus);
      if (hit) {
        setSel(selectOnly(hit));
        focusRow(hit);
      }
      ev.preventDefault();
      return;
    }
    if (!cmd) return;
    const list = targetsFor();
    const one = list.length === 1 ? list[0] : null;
    const focused = s.focus ? byName.get(s.focus) : undefined;
    let handled = true;
    switch (cmd) {
      case 'open': {
        const e = one ?? focused;
        if (e) open(e, !entryIsDir(e));
        break;
      }
      case 'parent': {
        const up = parentPath(here);
        if (up) navigate(up);
        break;
      }
      case 'rename':
        if (one) (setText(one.name), setAsk({ kind: 'rename', entry: one }));
        break;
      case 'delete':
        askDelete(list);
        break;
      case 'copy':
        if (list.length && caps.copy) setClip({ mode: 'copy', paths: list.map(pathOf), from: here });
        break;
      case 'cut':
        if (list.length) setClip({ mode: 'cut', paths: list.map(pathOf), from: here });
        break;
      case 'paste':
        void paste();
        break;
      case 'copyPath':
        copyPaths(list);
        break;
      case 'newFolder':
        newFolder();
        break;
      case 'newFile':
        newFile();
        break;
      case 'refresh':
        void load(here);
        break;
      case 'find':
        openFilter();
        break;
      case 'search':
        if (envkit.files) setSearching(true);
        break;
      case 'duplicate':
        void duplicate(list);
        break;
      case 'selectAll':
        setSel(selectAll(names, s));
        break;
      case 'clear':
        if (filter !== null) setFilter(null);
        else if (clip) setClip(null);
        else setSel({ ...EMPTY_SELECTION, focus: s.focus });
        break;
      case 'quickLook': {
        const e = one ?? focused;
        if (e && !entryIsDir(e) && onOpenFile) onOpenFile(pathOf(e), false);
        break;
      }
      case 'permissions':
        openPerms(list);
        break;
      default:
        handled = false;
    }
    if (handled) {
      ev.preventDefault();
      ev.stopPropagation();
    }
  };

  // ── pointer: click selection, drag to move, rubber band ─────────────────────────────────
  const onRowClick = (e: SftpEntry, ev: RMouseEvent) => {
    if (dragged.current) return;
    setSel(clickSelect(selRef.current, names, e.name, { toggle: mac ? ev.metaKey : ev.ctrlKey, extend: ev.shiftKey }));
  };

  const onRowPointerDown = (e: SftpEntry, ev: RPointerEvent) => {
    if (ev.button !== 0 || !here) return;
    // WebKit doesn't focus a button on click: the list needs the focus for its shortcuts.
    (ev.currentTarget as HTMLElement).focus({ preventScroll: true });
    if (ev.shiftKey || ev.metaKey || ev.ctrlKey) return;
    const start = { x: ev.clientX, y: ev.clientY };
    const from = here;
    let names0: string[] | null = null;
    dragged.current = false;
    const onMove = (m: PointerEvent) => {
      if (!names0) {
        if (Math.hypot(m.clientX - start.x, m.clientY - start.y) < 5) return;
        const s = selRef.current;
        if (!s.items.has(e.name)) setSel(selectOnly(e.name));
        names0 = s.items.has(e.name) ? [...s.items] : [e.name];
        dragged.current = true;
      }
      const paths = names0.map((n) => joinPath(from, n));
      const at = document.elementFromPoint(m.clientX, m.clientY)?.closest<HTMLElement>('[data-dropdir]');
      setDrag({ names: names0, x: m.clientX, y: m.clientY, over: moveTargetAt(at?.dataset.dropdir ?? null, paths, from) });
    };
    // The pointer is captured, so a release outside the window still ends the drag here; Escape,
    // a lost capture, the window losing the focus or going hidden cancel it (or a
    // cancelled drag leaves its chip on screen).
    const el = ev.currentTarget as HTMLElement;
    const pid = ev.pointerId;
    try {
      el.setPointerCapture(pid);
    } catch {
      /* not capturable (a synthetic event): the window listeners still end it */
    }
    const end = (e: Event) => {
      const how = internalDragEnd({ type: e.type, key: (e as KeyboardEvent).key, hidden: document.hidden });
      if (!how) return;
      if (how === 'cancel' && e.type === 'keydown') {
        e.preventDefault();
        e.stopPropagation();
      }
      stop();
      if (how === 'drop' && names0) {
        const u = e as PointerEvent;
        const paths = names0.map((n) => joinPath(from, n));
        const at = document.elementFromPoint(u.clientX, u.clientY)?.closest<HTMLElement>('[data-dropdir]');
        const dest = moveTargetAt(at?.dataset.dropdir ?? null, paths, from);
        if (dest) void move(paths, dest);
      }
      setDrag(null);
      // The click that follows a drag must not select.
      setTimeout(() => (dragged.current = false), 0);
    };
    const stop = () => {
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', end);
      window.removeEventListener('pointercancel', end);
      window.removeEventListener('keydown', end, true);
      window.removeEventListener('blur', end);
      document.removeEventListener('visibilitychange', end);
      el.removeEventListener('lostpointercapture', end);
      try {
        if (el.hasPointerCapture?.(pid)) el.releasePointerCapture(pid);
      } catch {
        /* already released */
      }
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', end);
    window.addEventListener('pointercancel', end);
    window.addEventListener('keydown', end, true);
    window.addEventListener('blur', end);
    document.addEventListener('visibilitychange', end);
    el.addEventListener('lostpointercapture', end);
  };

  const onListPointerDown = (ev: RPointerEvent<HTMLDivElement>) => {
    const list = listRef.current;
    if (ev.button !== 0 || !list || (ev.target as HTMLElement).closest('.ssh-frow')) return;
    // Empty space: the list takes the focus, a plain press clears, then a band may start.
    list.focus({ preventScroll: true });
    const additive = mac ? ev.metaKey : ev.ctrlKey;
    const base = additive ? new Set(selRef.current.items) : undefined;
    if (!additive) setSel(EMPTY_SELECTION);
    const r = list.getBoundingClientRect();
    const at = (x: number, y: number) => ({ x: x - r.left + list.scrollLeft, y: y - r.top + list.scrollTop });
    const p0 = at(ev.clientX, ev.clientY);
    let moved = false;
    const rows = () =>
      [...list.querySelectorAll<HTMLElement>('[data-name]')].map((el) => ({
        name: el.dataset.name ?? '',
        box: { top: el.offsetTop, bottom: el.offsetTop + el.offsetHeight, left: el.offsetLeft, right: el.offsetLeft + el.offsetWidth },
      }));
    const onMove = (m: PointerEvent) => {
      if (!moved && Math.hypot(m.clientX - ev.clientX, m.clientY - ev.clientY) < 4) return;
      moved = true;
      if (m.clientY < r.top + 16) list.scrollTop -= 14;
      else if (m.clientY > r.bottom - 16) list.scrollTop += 14;
      const p1 = at(m.clientX, Math.min(Math.max(m.clientY, r.top), r.bottom));
      const box = bandBox(p0.x, p0.y, p1.x, p1.y);
      setBand(box);
      const items = bandSelect(rows(), box, base);
      const order = names.filter((n) => items.has(n));
      setSel({ items, anchor: order[0] ?? null, focus: order[order.length - 1] ?? null });
    };
    // The band goes on a release anywhere, and on Escape, a cancelled pointer, the window losing
    // the focus or going hidden (the selection drawn so far stays).
    const onUp = (e: Event) => {
      if (!internalDragEnd({ type: e.type, key: (e as KeyboardEvent).key, hidden: document.hidden })) return;
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
      window.removeEventListener('pointercancel', onUp);
      window.removeEventListener('keydown', onUp, true);
      window.removeEventListener('blur', onUp);
      document.removeEventListener('visibilitychange', onUp);
      setBand(null);
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp);
    window.addEventListener('pointercancel', onUp);
    window.addEventListener('keydown', onUp, true);
    window.addEventListener('blur', onUp);
    document.addEventListener('visibilitychange', onUp);
  };

  // A Finder / Explorer drag that left the window, was cancelled or dropped anywhere: the
  // highlight goes (the bridge's ek-native-drag-end; dragend / drop for the webview's own drags).
  const clearNativeDrag = useCallback(() => {
    setDropActive(false);
    setDropTarget(null);
  }, []);
  useEffect(() => {
    const onEnd = (e: Event) => {
      if (nativeDragEnds(e.type, null)) clearNativeDrag();
    };
    const types = ['ek-native-drag-end', 'dragend', 'drop'];
    for (const t of types) window.addEventListener(t, onEnd);
    return () => {
      for (const t of types) window.removeEventListener(t, onEnd);
    };
  }, [clearNativeDrag]);

  const cutNames = useMemo(() => new Set(clip?.mode === 'cut' && clip.from === here ? clip.paths.map(baseName) : []), [clip, here]);

  return (
    <>
      <SftpView
        listing={listing}
        loading={loading || busy}
        error={connected ? error : t('ssh.sftpOffline')}
        following={follow.following}
        canFollow={connected}
        showHidden={showHidden}
        selection={sel.items}
        focusName={sel.focus}
        cutNames={cutNames}
        columns={columns}
        onColumns={setColumns}
        filter={filter}
        onFilter={setFilter}
        openName={openPath && here && parentPath(openPath) === here ? openPath.slice(openPath.lastIndexOf('/') + 1) : null}
        flashNames={flash}
        dropActive={dropActive}
        dropTarget={dropTarget}
        moveTarget={drag?.over ?? null}
        band={band}
        lang={i18n.language}
        onNavigate={navigate}
        onUp={() => {
          const up = here ? parentPath(here) : null;
          if (up) navigate(up);
        }}
        onRefresh={() => void load(here)}
        onToggleFollow={() => dispatch(follow.following ? { type: 'pause' } : { type: 'follow', cwd })}
        onRowClick={onRowClick}
        onRowPointerDown={onRowPointerDown}
        onRowContextMenu={(e) => {
          if (!selRef.current.items.has(e.name)) setSel(selectOnly(e.name));
        }}
        onListPointerDown={onListPointerDown}
        onKeyDown={onKeyDown}
        onClearSelection={() => setSel(EMPTY_SELECTION)}
        onOpen={open}
        rowActions={rowActions}
        listActions={listActions}
        menuItems={menuItems}
        onUploadClick={() => void pickUpload()}
        listRef={listRef}
        filterRef={filterRef}
        searchButton={envkit.files && <SearchButton size="xs" iconSize={15} shortcut={sc('search')} pressed={searching} disabled={!connected || !here} onClick={() => (searching ? closeSearch() : setSearching(true))} />}
        search={searching && connected ? <FileSearch search={search} here={here} onClose={closeSearch} onGo={goTo} /> : undefined}
        dropHandlers={{
          onDragOver: (e) => {
            if (!connected || !Array.from(e.dataTransfer?.types ?? []).includes('Files')) return;
            e.preventDefault();
            setDropActive(true);
          },
          onDragLeave: (e) => {
            // The bridge's dragleave goes to the inner element under the pointer; it carries
            // where the drag went (relatedTarget), so a move onto a child keeps the highlight.
            const rel = e.relatedTarget as Node | null;
            if (nativeDragEnds('dragleave', rel ? e.currentTarget.contains(rel) : null)) clearNativeDrag();
          },
          onDrop: (e) => {
            e.preventDefault();
            setDropActive(false);
            const target = dropTarget && here ? joinPath(here, dropTarget) : here;
            setDropTarget(null);
            const paths = dropPaths(e);
            if (target && paths.length) void upload(paths, target);
          },
        }}
        onRowDragOver={setDropTarget}
      />
      {drag &&
        createPortal(
          <div className={cn('ssh-dragchip', drag.over && 'ok')} style={{ left: drag.x + 14, top: drag.y + 10 }} aria-hidden>
            <Icon name={drag.names.length > 1 ? 'layers' : 'file'} size={13} />
            <span className="ssh-trunc">{drag.names.length > 1 ? drag.names.length : drag.names[0]}</span>
            {drag.over && <span className="dest">→ {baseName(drag.over) || '/'}</span>}
          </div>,
          document.body,
        )}
      <Modal open={ask?.kind === 'mkdir' || ask?.kind === 'newfile' || ask?.kind === 'rename'} onClose={() => setAsk(null)} title={ask?.kind === 'rename' ? t('ssh.renameTitle') : ask?.kind === 'newfile' ? t('ssh.newFile') : t('ssh.newFolder')}>
        <form
          className="flex flex-col gap-3"
          onSubmit={(e) => {
            e.preventDefault();
            if (!api || !here || !text.trim()) return;
            if (ask?.kind === 'mkdir') {
              const name = text.trim();
              void run(async () => {
                await api.sftp.mkdir(tab, here, name);
                setSel(selectOnly(name));
              }, name);
            }
            if (ask?.kind === 'newfile') {
              const name = text.trim();
              void run(async () => {
                const r = await api.sftp.newFile(tab, here, name);
                setSel(selectOnly(name));
                onOpenFile?.(r.path, true);
              }, name);
            }
            if (ask?.kind === 'rename') {
              const name = text.trim();
              const from = ask.entry.name;
              void run(async () => {
                await api.sftp.rename(tab, joinPath(here, from), joinPath(here, name));
                setSel(selectOnly(name));
              }, name);
            }
          }}
        >
          <Input
            dir="ltr"
            autoFocus
            value={text}
            onChange={(e) => setText(e.target.value)}
            onFocus={(e) => {
              // Rename: the name without its extension is selected, as in Finder / Explorer.
              const v = e.currentTarget.value;
              const dot = ask?.kind === 'rename' && !entryIsDir(ask.entry) ? v.lastIndexOf('.') : -1;
              e.currentTarget.setSelectionRange(0, dot > 0 ? dot : v.length);
            }}
            aria-label={t('ssh.col.name')}
            spellCheck={false}
          />
          <div className="flex flex-wrap justify-end gap-2">
            <Button type="button" onClick={() => setAsk(null)}>
              {t('ssh.cancel')}
            </Button>
            <Button type="submit" variant="primary" disabled={!text.trim() || text.includes('/')}>
              {ask?.kind === 'rename' ? t('ssh.rename') : t('ssh.create')}
            </Button>
          </div>
        </form>
      </Modal>
      <Modal open={ask?.kind === 'delete' || ask?.kind === 'protected'} onClose={() => setAsk(null)} title={t('ssh.deleteTitle')} guardChanges={false}>
        {(ask?.kind === 'delete' || ask?.kind === 'protected') && here && (
          <div className="flex flex-col gap-3">
            <p className="m-0 text-sm text-text-secondary">{entryIsDir(ask.entry) && ask.entry.kind !== 'link' ? t('ssh.deleteFolderBody', { name: ask.entry.name }) : t('ssh.deleteFileBody', { name: ask.entry.name })}</p>
            {ask.kind === 'protected' && (
              <>
                <p className="m-0 text-sm text-danger">{t('ssh.protectedBody')}</p>
                <Input dir="ltr" autoFocus value={text} onChange={(e) => setText(e.target.value)} placeholder={joinPath(here, ask.entry.name)} aria-label={t('ssh.typePath')} spellCheck={false} />
              </>
            )}
            <div className="flex flex-wrap justify-end gap-2">
              <Button onClick={() => setAsk(null)}>{t('ssh.cancel')}</Button>
              <Button
                variant="danger"
                autoFocus={ask.kind === 'delete'}
                disabled={ask.kind === 'protected' && text.trim() !== joinPath(here, ask.entry.name)}
                onClick={() => api && void run(() => api.sftp.remove(tab, joinPath(here, ask.entry.name), ask.kind === 'protected' ? text.trim() : undefined))}
              >
                {t('ssh.delete')}
              </Button>
            </div>
          </div>
        )}
      </Modal>
      <Modal open={ask?.kind === 'deleteMany'} onClose={() => setAsk(null)} title={t('ssh.deleteManyTitle', { count: ask?.kind === 'deleteMany' ? ask.entries.length : 0 })} guardChanges={false}>
        {ask?.kind === 'deleteMany' && (
          <div className="flex flex-col gap-3">
            <p className="m-0 text-sm text-text-secondary">{t('ssh.deleteManyBody')}</p>
            <ul className="m-0 max-h-40 overflow-y-auto ps-5 text-sm" dir="ltr">
              {ask.entries.slice(0, 12).map((e) => (
                <li key={e.name} className="truncate">
                  {e.name}
                  {entryIsDir(e) && e.kind !== 'link' ? '/' : ''}
                </li>
              ))}
              {ask.entries.length > 12 && <li className="list-none text-text-muted">+{ask.entries.length - 12}</li>}
            </ul>
            <div className="flex flex-wrap justify-end gap-2">
              <Button onClick={() => setAsk(null)}>{t('ssh.cancel')}</Button>
              <Button variant="danger" autoFocus busy={busy} disabled={busy} onClick={() => void deleteMany(ask.entries)}>
                {t('ssh.deleteN', { count: ask.entries.length })}
              </Button>
            </div>
          </div>
        )}
      </Modal>
      {caps.chmod && (
        <PermissionsDialog
          open={ask?.kind === 'perms'}
          tab={tab}
          items={ask?.kind === 'perms' ? ask.items : []}
          caps={caps}
          onClose={() => setAsk(null)}
          onDone={() => void reloadAndFlash(here, ask?.kind === 'perms' ? ask.items.map((i) => i.name) : [])}
        />
      )}
      <Modal open={ask?.kind === 'overwrite'} onClose={() => setAsk(null)} title={t('ssh.overwriteTitle')} guardChanges={false}>
        {ask?.kind === 'overwrite' && (
          <div className="flex flex-col gap-3">
            <p className="m-0 text-sm text-text-secondary">{t('ssh.overwriteBody', { count: ask.conflicts.length })}</p>
            <ul className="m-0 ps-5 text-sm" dir="ltr">
              {ask.conflicts.slice(0, 8).map((c) => (
                <li key={c}>{c}</li>
              ))}
            </ul>
            <div className="flex flex-wrap justify-end gap-2">
              <Button onClick={() => setAsk(null)}>{t('ssh.cancel')}</Button>
              <Button
                variant="danger"
                onClick={() => {
                  const a = ask;
                  setAsk(null);
                  void upload(a.paths, a.dir, true);
                }}
              >
                {t('ssh.overwrite')}
              </Button>
            </div>
          </div>
        )}
      </Modal>
    </>
  );
}
