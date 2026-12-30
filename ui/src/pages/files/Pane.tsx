/**
 * Files → one side of the commander: its toolbar (where, path bar, filter, search, hidden files,
 * refresh), the shared file list (components/files) and its keys. The commander owns the state
 * (lib/files.ts commanderReducer) and the file operations; the pane reports what was asked.
 */
import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent as RKeyboardEvent, type MouseEvent as RMouseEvent, type PointerEvent as RPointerEvent, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import type { FilesEntry, FilesSearchHit } from '@shared/files';
import { columnMenu, FileList } from '@/components/files/FileList';
import { FileSearch, SearchButton } from '@/components/files/FileSearch';
import { PathCrumbs } from '@/components/files/PathCrumbs';
import { Icon } from '@/components/Icon';
import { OverflowMenu } from '@/components/ui/OverflowMenu';
import { IconButton, Input } from '@/components/ui/primitives';
import type { ColumnPrefs } from '@/lib/file-columns';
import type { ContextAction } from '@/lib/context-actions';
import { envkit } from '@/lib/envkit';
import { useFileSearch } from '@/lib/file-search';
import { paneScroll } from './files-memo';
import { crumbsAny, filesCommandFor, filesShortcut, isBucketList, joinAny, parentAny, visibleFiles, type CommanderAction, type FilesCommand, type PaneState, type Side } from '@/lib/files';
import { bandBox, bandSelect, clickSelect, EMPTY_SELECTION, focusMoveFor, internalDragEnd, isTypeAhead, moveFocus, selectAll, typeAhead, type Box } from '@/lib/sftp';
import { entryIsDir, formatSize } from '@/lib/ssh';
import { cn } from '@/lib/utils';

export interface PaneProps {
  side: Side;
  pane: PaneState;
  active: boolean;
  mac: boolean;
  /** The pane's name ("This computer", the server's name). */
  label: string;
  /** The header: where this side is (and how to change it). */
  where: ReactNode;
  /** Buttons at the start of the toolbar (Upload, Download). */
  tools?: ReactNode;
  /** The list's columns and their sort (one copy for the Files page). */
  columns: ColumnPrefs;
  onColumns: (next: ColumnPrefs) => void;
  /** Makes the list's id unique when several commanders are mounted (tabs). */
  idPrefix: string;
  /** Drawn over the list instead of it (a server signing in). */
  cover?: ReactNode;
  /** The folder a dragged selection would land in (full path). */
  moveTarget: string | null;
  dispatch: (a: CommanderAction) => void;
  onCommand: (cmd: FilesCommand, entry?: FilesEntry) => void;
  onOpen: (e: FilesEntry) => void;
  onNavigate: (path: string | null) => void;
  /** Go to a search result: into a folder, or to a file in its folder. */
  onGo: (h: FilesSearchHit) => void;
  rowActions: (e: FilesEntry) => ContextAction[];
  listActions: () => ContextAction[];
  /** A row drag started (names in this pane). */
  onDragRows: (names: string[], x: number, y: number) => void;
  /** Files dropped from Finder / Explorer (into `dir`, or the folder shown). */
  onOsDrop: (paths: string[], dir: string | null) => void;
  /** Asked to edit the path (Ctrl/⌘L) from outside. */
  editPathSignal: number;
  filterSignal: number;
  lang: string;
  /** Where this pane's list scroll is kept (files-memo paneScroll): back on the page, or in another window, it is where it was. */
  scrollKey?: string;
}

export function Pane(p: PaneProps) {
  const { t } = useTranslation();
  const { pane, side, dispatch } = p;
  const here = pane.listing?.path ?? null;
  const entries = visibleFiles(pane.listing, p.columns.sort, pane.showHidden, pane.filter);
  const names = entries.map((e) => e.name);
  const listRef = useRef<HTMLDivElement | null>(null);
  const pathRef = useRef<HTMLInputElement | null>(null);
  const filterRef = useRef<HTMLInputElement | null>(null);
  const typed = useRef<{ text: string; at: number }>({ text: '', at: 0 });
  const [editing, setEditing] = useState<string | null>(null);
  const [band, setBand] = useState<Box | null>(null);
  const [osOver, setOsOver] = useState<string | null | false>(false);
  const openSearch = () => {
    scrolled.current = false;
    setSearching(true);
  };
  const search = useFileSearch(envkit.files, pane.conn ? { conn: pane.conn } : null);
  const closeSearch = () => {
    setSearching(false);
    requestAnimationFrame(() => listRef.current?.focus());
  };
  const sel = pane.sel;
  const setSel = (s: typeof sel) => dispatch({ type: 'select', side, sel: s });

  const [searching, setSearching] = useState(false);
  // The list's scroll: kept as it moves, put back once when the first listing shows and when
  // the list is back from a search.
  const listed = !!pane.listing && !p.cover && !searching;
  useEffect(() => {
    const el = listRef.current;
    const key = p.scrollKey;
    if (!el || !key || !listed) return;
    const keep = () => paneScroll.set(key, el.scrollTop);
    el.addEventListener('scroll', keep, { passive: true });
    return () => el.removeEventListener('scroll', keep);
  }, [p.scrollKey, listed]);
  const scrolled = useRef(false);
  useLayoutEffect(() => {
    if (scrolled.current || !listed || !p.scrollKey) return;
    scrolled.current = true;
    const top = paneScroll.get(p.scrollKey);
    if (top && listRef.current) listRef.current.scrollTop = top;
  }, [listed, p.scrollKey]);

  const focusRow = (name: string | null) => {
    if (name === null) return;
    requestAnimationFrame(() => {
      const el = listRef.current?.querySelector<HTMLElement>(`[data-name="${CSS.escape(name)}"]`);
      el?.focus({ preventScroll: true });
      el?.scrollIntoView({ block: 'nearest' });
    });
  };

  const editPath = () => {
    setEditing(here ?? '');
    requestAnimationFrame(() => pathRef.current?.select());
  };
  const openFilter = () => {
    if (pane.filter === null) dispatch({ type: 'filter', side, filter: '' });
    requestAnimationFrame(() => filterRef.current?.focus());
  };
  const first = useRef(true);
  useEffect(() => {
    if (first.current) return;
    if (p.editPathSignal) editPath();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [p.editPathSignal]);
  useEffect(() => {
    if (first.current) return;
    if (p.filterSignal) openFilter();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [p.filterSignal]);
  useEffect(() => {
    first.current = false;
  }, []);

  const onKeyDown = (e: RKeyboardEvent) => {
    if ((e.target as HTMLElement).tagName === 'INPUT') return;
    const move = focusMoveFor(e);
    if (move) {
      e.preventDefault();
      const next = moveFocus(sel, names, move, e.shiftKey);
      setSel(next);
      focusRow(next.focus);
      return;
    }
    if (e.key === ' ' && !e.ctrlKey && !e.metaKey && !e.altKey && sel.focus) {
      e.preventDefault();
      setSel(clickSelect(sel, names, sel.focus, { toggle: true }));
      return;
    }
    const cmd = filesCommandFor(e, p.mac);
    if (cmd) {
      if (cmd === 'path') editPath();
      else if (cmd === 'filter') openFilter();
      else if (cmd === 'search') openSearch();
      else if (cmd === 'selectAll') setSel(selectAll(names, sel));
      else if (cmd === 'clear') {
        if (pane.filter !== null) dispatch({ type: 'filter', side, filter: null });
        else setSel(EMPTY_SELECTION);
      } else if (cmd === 'parent') {
        const up = here ? parentAny(here) : null;
        if (up) p.onNavigate(up);
      } else {
        const focused = entries.find((x) => x.name === sel.focus);
        if (cmd === 'open' && !focused) return;
        p.onCommand(cmd, focused);
      }
      e.preventDefault();
      e.stopPropagation();
      return;
    }
    if (isTypeAhead(e)) {
      const now = Date.now();
      const text = now - typed.current.at > 800 ? e.key : typed.current.text + e.key;
      typed.current = { text, at: now };
      const hit = typeAhead(names, text, text.length > 1 ? sel.focus : sel.focus);
      if (hit) {
        setSel({ items: new Set([hit]), anchor: hit, focus: hit });
        focusRow(hit);
      }
    }
  };

  const onRowClick = (e: FilesEntry, ev: RMouseEvent) => {
    if (dragged.current) return;
    setSel(clickSelect(sel, names, e.name, { toggle: p.mac ? ev.metaKey : ev.ctrlKey, extend: ev.shiftKey }));
  };
  const dragged = useRef(false);
  const onRowPointerDown = (e: FilesEntry, ev: RPointerEvent) => {
    if (ev.button !== 0) return;
    dispatch({ type: 'activate', side });
    (ev.currentTarget as HTMLElement).focus({ preventScroll: true });
    if (ev.shiftKey || ev.ctrlKey || ev.metaKey) return;
    const start = { x: ev.clientX, y: ev.clientY };
    const onMove = (m: PointerEvent) => {
      if (Math.hypot(m.clientX - start.x, m.clientY - start.y) < 5) return;
      stop();
      dragged.current = true;
      const rows = sel.items.has(e.name) ? [...sel.items] : [e.name];
      if (!sel.items.has(e.name)) setSel({ items: new Set([e.name]), anchor: e.name, focus: e.name });
      p.onDragRows(rows, m.clientX, m.clientY);
      setTimeout(() => (dragged.current = false), 0);
    };
    const onUp = () => stop();
    const stop = () => {
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp);
  };

  const onListPointerDown = (ev: RPointerEvent<HTMLDivElement>) => {
    dispatch({ type: 'activate', side });
    const list = listRef.current;
    if (ev.button !== 0 || !list || (ev.target as HTMLElement).closest('.ssh-frow')) return;
    list.focus({ preventScroll: true });
    const additive = p.mac ? ev.metaKey : ev.ctrlKey;
    const base = additive ? new Set(sel.items) : undefined;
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
      const p1 = at(m.clientX, Math.min(Math.max(m.clientY, r.top), r.bottom));
      const box = bandBox(p0.x, p0.y, p1.x, p1.y);
      setBand(box);
      const items = bandSelect(rows(), box, base);
      const order = names.filter((n) => items.has(n));
      setSel({ items, anchor: order[0] ?? null, focus: order[order.length - 1] ?? null });
    };
    const onUp = (e: Event) => {
      if (!internalDragEnd({ type: e.type, key: (e as KeyboardEvent).key, hidden: document.hidden })) return;
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
      window.removeEventListener('pointercancel', onUp);
      window.removeEventListener('keydown', onUp, true);
      window.removeEventListener('blur', onUp);
      setBand(null);
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp);
    window.addEventListener('pointercancel', onUp);
    window.addEventListener('keydown', onUp, true);
    window.addEventListener('blur', onUp);
  };

  // Finder / Explorer drops (the bridge replays an OS drop as a DOM drop with real paths).
  const osFiles = (e: React.DragEvent) => e.dataTransfer?.types?.includes('Files');
  const onDragOver = (e: React.DragEvent) => {
    if (!osFiles(e) || p.cover) return;
    e.preventDefault();
    const dir = (e.target as HTMLElement).closest<HTMLElement>('[data-dropdir]')?.dataset.dropdir ?? null;
    setOsOver(dir);
  };
  const onDrop = (e: React.DragEvent) => {
    if (!osFiles(e) || p.cover) return;
    e.preventDefault();
    const dir = (e.target as HTMLElement).closest<HTMLElement>('[data-dropdir]')?.dataset.dropdir ?? null;
    setOsOver(false);
    const paths = [...(e.dataTransfer?.files ?? [])]
      .map((f) => (window as unknown as { envkit?: { dialog?: { pathForFile?: (f: File) => string | null } } }).envkit?.dialog?.pathForFile?.(f) ?? null)
      .filter((x): x is string => !!x);
    if (paths.length) p.onOsDrop(paths, dir);
  };

  const crumbs = here ? crumbsAny(here) : [];
  const up = here ? parentAny(here) : null;
  const listId = `${p.idPrefix}-list-${side}`;
  const folders = entries.filter(entryIsDir).length;
  const files = entries.length - folders;
  const selSize = entries.reduce((n, e) => (sel.items.has(e.name) && !entryIsDir(e) ? n + (e.size ?? 0) : n), 0);
  return (
    <section
      className={cn('fv-pane', p.active && 'active', osOver !== false && 'drop')}
      aria-label={p.label}
      data-pane={side}
      data-dropdir={here ?? undefined}
      onDragOver={onDragOver}
      onDragLeave={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setOsOver(false);
      }}
      onDrop={onDrop}
      onFocus={() => dispatch({ type: 'activate', side })}
    >
      <div className="fv-pane-head">
        <div className="fv-where">{p.where}</div>
        <div className="fv-toolbar">
          <div className={cn('fv-pathbox', editing !== null && 'editing')}>
            <Icon name="folder" size={14} className="fv-pathic" aria-hidden />
            {editing !== null ? (
              <input
                ref={pathRef}
                dir="ltr"
                className="fv-pathinput"
                aria-label={t('files.pathLabel')}
                value={editing}
                spellCheck={false}
                onChange={(e) => setEditing(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') {
                    e.preventDefault();
                    const v = editing.trim();
                    setEditing(null);
                    if (v) p.onNavigate(v);
                    listRef.current?.focus();
                  } else if (e.key === 'Escape') {
                    e.preventDefault();
                    e.stopPropagation();
                    setEditing(null);
                    listRef.current?.focus();
                  }
                }}
                onBlur={() => setEditing(null)}
              />
            ) : (
              <PathCrumbs crumbs={crumbs} label={t('files.pathLabel')} title={here ?? undefined} moveTarget={p.moveTarget} onNavigate={(path) => p.onNavigate(path)} onEdit={editPath} />
            )}
            {editing === null && (
              <button type="button" className="fv-pathedit" aria-label={t('files.editPath')} title={`${t('files.editPath')} (${filesShortcut('path', p.mac)})`} onClick={editPath} disabled={!!p.cover}>
                <Icon name="edit" size={13} />
              </button>
            )}
          </div>
          <div className="fv-tools" role="toolbar" aria-label={t('files.toolbar', { name: p.label })}>
            {p.tools}
            <IconButton size="sm" label={`${isBucketList(pane.conn, pane.listing?.path) ? t('files.menu.newBucket') : t('files.menu.newFolder')} (${filesShortcut('newFolder', p.mac)})`} onClick={() => p.onCommand('newFolder')} disabled={!!p.cover || !pane.listing}>
              <Icon name="folderPlus" size={15} />
            </IconButton>
            <IconButton size="sm" label={t('files.refresh')} onClick={() => p.onCommand('refresh')} disabled={!!p.cover} busy={pane.loading}>
              <Icon name="refresh" size={15} />
            </IconButton>
            <span className="fv-sep" aria-hidden />
            <IconButton size="sm" label={t('files.filter')} onClick={openFilter} disabled={!!p.cover} aria-pressed={pane.filter !== null} className={cn(pane.filter !== null && 'fv-pressed')}>
              <Icon name="filter" size={15} />
            </IconButton>
            <SearchButton size="sm" iconSize={15} shortcut={filesShortcut('search', p.mac)} pressed={searching} disabled={!!p.cover || !pane.listing} onClick={() => (searching ? closeSearch() : openSearch())} />
            <IconButton size="sm" label={pane.showHidden ? t('files.hideHidden') : t('files.showHidden')} aria-pressed={pane.showHidden} className={cn(pane.showHidden && 'fv-pressed')} onClick={() => dispatch({ type: 'hidden', side, show: !pane.showHidden })} disabled={!!p.cover}>
              <Icon name={pane.showHidden ? 'eye' : 'eyeOff'} size={15} />
            </IconButton>
            <OverflowMenu size="sm" label={t('files.cols.view')} triggerIcon="layout" items={columnMenu(p.columns, p.onColumns, t)} />
          </div>
        </div>
        {pane.filter !== null && (
          <Input
            ref={filterRef}
            controlSize="sm"
            className="fv-filter"
            placeholder={t('files.filterPlaceholder')}
            aria-label={t('files.filter')}
            value={pane.filter}
            onChange={(e) => dispatch({ type: 'filter', side, filter: e.target.value })}
            onKeyDown={(e) => {
              if (e.key === 'Escape') {
                e.preventDefault();
                e.stopPropagation();
                dispatch({ type: 'filter', side, filter: null });
                listRef.current?.focus();
              } else if (e.key === 'ArrowDown' || e.key === 'Enter') {
                e.preventDefault();
                const f = names[0] ?? null;
                if (f) {
                  setSel({ items: new Set([f]), anchor: f, focus: f });
                  focusRow(f);
                }
              }
            }}
          />
        )}
      </div>
      {p.cover ? (
        <div className="fv-cover">{p.cover}</div>
      ) : searching ? (
        <FileSearch
          search={search}
          here={here}
          onClose={closeSearch}
          onGo={(h) => {
            setSearching(false);
            p.onGo(h);
          }}
        />
      ) : (
        <div className="fv-listwrap">
          <FileList
            id={listId}
            entries={entries}
            here={here}
            up={up}
            loading={pane.loading}
            error={pane.error}
            listed={!!pane.listing}
            filtered={!!pane.filter}
            truncated={pane.listing?.truncated}
            selection={sel.items}
            focusName={sel.focus}
            moveTarget={p.moveTarget}
            dropTarget={osOver ? (entries.find((e) => here && joinAny(here, e.name) === osOver)?.name ?? null) : null}
            band={band}
            lang={p.lang}
            label={t('files.listLabel', { name: p.label })}
            columns={p.columns}
            onColumns={p.onColumns}
            join={joinAny}
            listRef={listRef}
            onUp={() => up && p.onNavigate(up)}
            onOpen={p.onOpen}
            onRowClick={onRowClick}
            onRowPointerDown={onRowPointerDown}
            onRowContextMenu={(e) => {
              if (!sel.items.has(e.name)) setSel({ items: new Set([e.name]), anchor: e.name, focus: e.name });
            }}
            onListPointerDown={onListPointerDown}
            onKeyDown={onKeyDown}
            rowActions={p.rowActions}
            listActions={p.listActions}
          />
        </div>
      )}
      <div className="fv-pane-foot">
        <span aria-live="polite" className="fv-foot-count">
          {pane.listing ? (
            <>
              <bdi>{t('files.status.folders', { count: folders })}</bdi>
              <span aria-hidden> · </span>
              <bdi>{t('files.status.files', { count: files })}</bdi>
            </>
          ) : null}
        </span>
        {sel.items.size > 0 && (
          <span className="fv-foot-sel" aria-live="polite">
            {t('ssh.sel.count', { count: sel.items.size })}
            {selSize > 0 && (
              <>
                <span aria-hidden> · </span>
                <bdi dir="ltr">{formatSize(selSize)}</bdi>
              </>
            )}
          </span>
        )}
      </div>
    </section>
  );
}
