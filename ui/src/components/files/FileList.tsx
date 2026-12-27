/**
 * A folder's rows as a list box: shared by Servers → SFTP panel (pages/ssh/SftpPanel.tsx) and the
 * Files page's panes (pages/files). Drawing only: selection, keys, drags and menus come from the
 * owner through the props. Rows carry `data-name`, and a folder row `data-dropdir` (its full
 * path) for the owner's pointer drags.
 *
 * The column headers (lib/file-columns.ts) are the list's own: click (Enter / Space) sorts, drag
 * a header sideways to move it (Alt+Shift+arrow), drag the edge between two headers to resize
 * (double-click fits the content, Alt+arrow from the keyboard), right-click for which columns
 * show and Reset columns. The owner keeps the prefs (one copy per surface).
 */
import { memo, useMemo, useRef, useState, type KeyboardEvent as RKeyboardEvent, type MouseEvent as RMouseEvent, type PointerEvent as RPointerEvent, type Ref } from 'react';
import { useTranslation } from 'react-i18next';
import type { SftpEntry } from '@shared/ssh';
import { Icon } from '@/components/Icon';
import { useContextActions, type ContextAction } from '@/lib/context-actions';
import {
  autoFitWidth,
  COLUMN_DEFS,
  defaultColumns,
  dropBefore,
  gridTemplate,
  minRowWidth,
  moveColumn,
  moveColumnBy,
  nextColumnSort,
  resetColumns,
  RESIZE_STEP,
  resizeColumnBy,
  resizeEdge,
  setColumnWidth,
  toggleColumn,
  visibleColumns,
  type ColumnId,
  type ColumnPrefs,
} from '@/lib/file-columns';
import { extOf, ownerOf } from '@/lib/files';
import { formatOctal, type Box } from '@/lib/sftp';
import { entryIsDir, formatSize, joinPath, permString } from '@/lib/ssh';
import { cn } from '@/lib/utils';
import { FileIcon } from './FileIcon';

export function fileDate(mtime: number | null, lang: string): string {
  if (typeof mtime !== 'number') return '';
  const d = new Date(mtime * 1000);
  const now = new Date();
  const sameDay = d.toDateString() === now.toDateString();
  try {
    return sameDay ? d.toLocaleTimeString(lang, { hour: '2-digit', minute: '2-digit' }) : d.toLocaleDateString(lang, { day: 'numeric', month: 'short', year: d.getFullYear() === now.getFullYear() ? undefined : 'numeric' });
  } catch {
    return d.toISOString().slice(0, 10);
  }
}

/** A row's tooltip: name, link target, `rw-r--r-- 644`, owner:group. */
export function rowTitle(e: SftpEntry): string {
  const perm = typeof e.perm === 'number' ? `${permString(e.perm)}  ${formatOctal(e.perm)}` : '';
  const who = [e.owner ?? (typeof e.uid === 'number' ? String(e.uid) : ''), e.group ?? (typeof e.gid === 'number' ? String(e.gid) : '')].filter(Boolean).join(':');
  return [e.name, e.kind === 'link' && e.target ? `→ ${e.target}` : '', perm, who].filter(Boolean).join('\n');
}

export interface FileListProps {
  /** The rows to draw (sorted and filtered by the owner, by `columns.sort`). */
  entries: SftpEntry[];
  /** The folder shown (null: nothing listed yet). */
  here: string | null;
  /** The `..` row's folder (none: no row). */
  up: string | null;
  loading: boolean;
  error: string | null;
  /** The folder has loaded at least once (else the loading line shows). */
  listed: boolean;
  /** A filter is on (its "no match" line when nothing is left). */
  filtered?: boolean;
  truncated?: boolean;
  /** The selected names (and the row with the keyboard focus). */
  selection?: ReadonlySet<string>;
  focusName?: string | null;
  /** Names cut to a clipboard (drawn faded). */
  cutNames?: ReadonlySet<string>;
  /** The columns (default: Name, Size, Modified, sorted by name). */
  columns?: ColumnPrefs;
  /** A header changed them (sort, order, width, shown): none → the headers are plain text. */
  onColumns?: (next: ColumnPrefs) => void;
  /** The file open in an editor (its row is marked). */
  openName?: string | null;
  /** Rows that just arrived or changed: a brief flash. */
  flashNames?: ReadonlySet<string>;
  /** The folder row under an OS drop. */
  dropTarget?: string | null;
  /** The folder (full path) a dragged selection would land in. */
  moveTarget?: string | null;
  /** The rubber band, in the list's content coordinates. */
  band?: Box | null;
  lang: string;
  /** The list's accessible name. */
  label: string;
  /** A folder's full path from its row (default: POSIX). */
  join?: (dir: string, name: string) => string;
  onUp: () => void;
  onOpen: (e: SftpEntry) => void;
  onRowClick?: (e: SftpEntry, ev: RMouseEvent) => void;
  onRowPointerDown?: (e: SftpEntry, ev: RPointerEvent) => void;
  onRowContextMenu?: (e: SftpEntry) => void;
  onListPointerDown?: (ev: RPointerEvent<HTMLDivElement>) => void;
  onKeyDown?: (ev: RKeyboardEvent) => void;
  onFocus?: () => void;
  /** The right-click / Menu-key actions of a row, and of the list's empty space. */
  rowActions?: (e: SftpEntry) => ContextAction[];
  listActions?: () => ContextAction[];
  onRowDragOver?: (name: string | null) => void;
  listRef?: Ref<HTMLDivElement>;
  /** The list's id (the pane's label points at it). */
  id?: string;
}

/** The header's label of a column (also the column menu's). */
export function columnLabel(id: ColumnId, t: (k: string) => string): string {
  switch (id) {
    case 'name':
      return t('ssh.col.name');
    case 'size':
      return t('ssh.col.size');
    case 'mtime':
      return t('ssh.col.modified');
    case 'kind':
      return t('files.cols.type');
    case 'perm':
      return t('ssh.colPerms');
    case 'owner':
      return t('files.props.owner');
  }
}

/** The column menu (header right-click, a toolbar's View menu): each column on/off, then Reset. */
export function columnMenu(cols: ColumnPrefs, onColumns: (next: ColumnPrefs) => void, t: (k: string) => string): ContextAction[] {
  return [
    ...cols.order
      .filter((id) => id !== 'name')
      .map<ContextAction>((id) => ({
        id: `col-${id}`,
        label: columnLabel(id, t),
        icon: cols.hidden.includes(id) ? 'dismiss' : 'check',
        onSelect: () => onColumns(toggleColumn(cols, id)),
      })),
    { id: 'col-reset', label: t('files.cols.reset'), icon: 'refresh', separatorBefore: true, onSelect: () => onColumns(resetColumns(cols)) },
  ];
}

function cell(id: ColumnId, e: SftpEntry, dir: boolean, lang: string, t: (k: string) => string) {
  switch (id) {
    case 'name':
      return (
        <span key={id} className="nm" data-col={id}>
          <FileIcon entry={e} />
          <span className="ssh-trunc">{e.name}</span>
          {e.kind === 'link' && <Icon name="link" size={11} className="ssh-linkmark" aria-hidden />}
        </span>
      );
    case 'size':
      return (
        <span key={id} className="sz" data-col={id}>
          {e.kind === 'link' && e.target ? `→ ${e.target}` : dir ? '' : formatSize(e.size)}
        </span>
      );
    case 'mtime':
      return (
        <span key={id} className="dt" data-col={id}>
          {fileDate(e.mtime, lang)}
        </span>
      );
    case 'kind': {
      const ext = extOf(e);
      return (
        <span key={id} className="kd" data-col={id}>
          {dir ? t('files.props.folder') : e.kind === 'link' ? t('files.cols.link') : ext ? ext.toUpperCase() : t('files.props.file')}
        </span>
      );
    }
    case 'perm':
      return (
        <span key={id} className="pm" data-col={id} dir="ltr">
          {permString(e.perm)}
        </span>
      );
    case 'owner':
      return (
        <span key={id} className="ow" data-col={id} dir="ltr">
          {ownerOf(e)}
        </span>
      );
  }
}

/** One row; registers its own right-click actions (the app's context menu, keyboard too). */
const FileRow = memo(function FileRow({ e, p, cols, tabStop }: { e: SftpEntry; p: FileListProps; cols: ColumnId[]; tabStop: boolean }) {
  const { t } = useTranslation();
  const ref = useRef<HTMLButtonElement>(null);
  const dir = entryIsDir(e);
  const full = p.here ? (p.join ?? joinPath)(p.here, e.name) : null;
  useContextActions(ref, () => p.rowActions?.(e) ?? []);
  const selected = p.selection?.has(e.name) ?? false;
  return (
    <button
      ref={ref}
      type="button"
      role="option"
      aria-selected={selected}
      tabIndex={tabStop ? 0 : -1}
      data-name={e.name}
      data-dropdir={dir && full ? full : undefined}
      className={cn(
        'ssh-frow',
        selected && 'sel',
        p.focusName === e.name && 'focus',
        p.cutNames?.has(e.name) && 'cut',
        p.openName === e.name && 'open',
        p.flashNames?.has(e.name) && 'flash',
        (p.dropTarget === e.name || (full !== null && p.moveTarget === full)) && 'droptarget',
      )}
      title={rowTitle(e)}
      onPointerDown={(ev) => p.onRowPointerDown?.(e, ev)}
      onClick={(ev) => p.onRowClick?.(e, ev)}
      onDoubleClick={() => p.onOpen(e)}
      onContextMenu={() => p.onRowContextMenu?.(e)}
      onDragEnter={() => p.onRowDragOver?.(dir ? e.name : null)}
    >
      {cols.map((id) => cell(id, e, dir, p.lang, t))}
    </button>
  );
});

interface HeadDrag {
  id: ColumnId;
  /** The pointer's x, and where the header would land (null: last). */
  x: number;
  before: ColumnId | null;
  /** Where the dragged header's ghost starts (its offset from the pointer). */
  dx: number;
  width: number;
  top: number;
  height: number;
}

/** The header row: sort, move, resize, the column menu. */
function Headers({ cols, onColumns, listEl }: { cols: ColumnPrefs; onColumns?: (next: ColumnPrefs) => void; listEl: () => HTMLDivElement | null }) {
  const { t } = useTranslation();
  const rowRef = useRef<HTMLDivElement>(null);
  const [drag, setDragState] = useState<HeadDrag | null>(null);
  const dragRef = useRef<HeadDrag | null>(null);
  const setDrag = (d: HeadDrag | null) => {
    dragRef.current = d;
    setDragState(d);
  };
  const moved = useRef(false);
  const vis = visibleColumns(cols);
  useContextActions(rowRef, () => (onColumns ? columnMenu(cols, onColumns, t) : []));
  const rtl = () => (rowRef.current ? getComputedStyle(rowRef.current).direction === 'rtl' : false);
  const cells = () =>
    [...(rowRef.current?.querySelectorAll<HTMLElement>('[data-colhead]') ?? [])].map((el) => {
      const r = el.getBoundingClientRect();
      return { id: el.dataset.colhead as ColumnId, left: r.left, right: r.right };
    });

  const startMove = (id: ColumnId, ev: RPointerEvent<HTMLButtonElement>) => {
    if (!onColumns || ev.button !== 0) return;
    const head = ev.currentTarget.parentElement!.getBoundingClientRect();
    const x0 = ev.clientX;
    moved.current = false;
    const onMove = (m: PointerEvent) => {
      if (!moved.current && Math.abs(m.clientX - x0) < 6) return;
      moved.current = true;
      const others = cells().filter((c) => c.id !== id);
      setDrag({ id, x: m.clientX, before: dropBefore(others, m.clientX, rtl()), dx: x0 - head.left, width: head.width, top: head.top, height: head.height });
    };
    const end = (e: Event) => {
      if (e.type === 'keydown' && (e as KeyboardEvent).key !== 'Escape') return;
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', end);
      window.removeEventListener('pointercancel', end);
      window.removeEventListener('keydown', end, true);
      const d = dragRef.current;
      setDrag(null);
      if (d && e.type === 'pointerup') onColumns(moveColumn(cols, d.id, d.before));
      // The click that follows a drag is not a sort.
      if (moved.current) setTimeout(() => (moved.current = false), 0);
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', end);
    window.addEventListener('pointercancel', end);
    window.addEventListener('keydown', end, true);
  };

  const startResize = (id: ColumnId, ev: RPointerEvent<HTMLSpanElement>) => {
    if (!onColumns || ev.button !== 0) return;
    ev.preventDefault();
    ev.stopPropagation();
    const start = cols;
    const x0 = ev.clientX;
    const flip = rtl() ? -1 : 1;
    const row = rowRef.current?.parentElement;
    let last = start;
    // The widths follow the pointer on the element itself (no save per move); saved on release.
    const onMove = (m: PointerEvent) => {
      last = resizeEdge(start, id, (m.clientX - x0) * flip);
      row?.style.setProperty('--fl-cols', gridTemplate(last));
      row?.style.setProperty('--fl-min', `${minRowWidth(last)}px`);
    };
    const end = () => {
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', end);
      window.removeEventListener('pointercancel', end);
      document.body.classList.remove('fl-resizing');
      if (last !== start) onColumns(last);
    };
    document.body.classList.add('fl-resizing');
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', end);
    window.addEventListener('pointercancel', end);
  };

  const autoFit = (id: ColumnId) => {
    if (!onColumns) return;
    const list = listEl();
    const widths: number[] = [];
    list?.querySelectorAll<HTMLElement>(`[data-col="${id}"]`).forEach((el) => {
      // The name cell's text is truncated in its own span: measure what it would need.
      let w = 0;
      for (const c of el.children) w += (c as HTMLElement).scrollWidth + 8;
      widths.push(Math.max(el.scrollWidth, w || 0));
    });
    const label = rowRef.current?.querySelector<HTMLElement>(`[data-colhead="${id}"] .fl-label`);
    if (label) widths.push(label.scrollWidth + 20);
    onColumns(setColumnWidth(cols, id, autoFitWidth(id, widths)));
  };

  const onKey = (id: ColumnId, e: RKeyboardEvent<HTMLButtonElement>) => {
    if (!onColumns || !e.altKey || (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight')) return;
    e.preventDefault();
    e.stopPropagation();
    const forward = (e.key === 'ArrowRight') !== rtl();
    if (e.shiftKey) onColumns(moveColumnBy(cols, id, forward ? 1 : -1));
    else onColumns(resizeColumnBy(cols, id, forward ? RESIZE_STEP : -RESIZE_STEP));
    const el = e.currentTarget;
    requestAnimationFrame(() => (el.isConnected ? el : rowRef.current?.querySelector<HTMLElement>(`[data-colhead="${id}"] button`))?.focus());
  };

  return (
    <div ref={rowRef} className={cn('ssh-fhead', drag && 'moving')} role="row" aria-label={onColumns ? t('files.cols.label') : undefined} aria-hidden={onColumns ? undefined : true}>
      {vis.map((id, i) => {
        const on = cols.sort.key === id;
        const end = COLUMN_DEFS[id].end;
        const label = columnLabel(id, t);
        const last = i === vis.length - 1;
        return (
          <div
            key={id}
            role="columnheader"
            aria-sort={on ? (cols.sort.desc ? 'descending' : 'ascending') : undefined}
            data-colhead={id}
            className={cn('fl-head', end && 'end', drag?.id === id && 'dragging', drag && drag.before === id && drag.id !== id && 'insert-before', drag && drag.before === null && last && drag.id !== id && 'insert-after')}
          >
            {onColumns ? (
              <button
                type="button"
                className={cn('fl-sort', end && 'end', on && 'on')}
                title={t('files.cols.hint')}
                onPointerDown={(e) => startMove(id, e)}
                onClick={() => {
                  if (!moved.current) onColumns({ ...cols, sort: nextColumnSort(cols.sort, id) });
                }}
                onKeyDown={(e) => onKey(id, e)}
              >
                <span className="fl-label">{label}</span>
                <Icon name="chevronDown" size={12} className={cn('fl-arrow', !on && 'off', on && !cols.sort.desc && 'rotate-180')} aria-hidden />
              </button>
            ) : (
              <span className={cn('fl-label', end && 'text-end')}>{label}</span>
            )}
            {onColumns && !last && <span className="fl-grip" aria-hidden onPointerDown={(e) => startResize(id, e)} onDoubleClick={() => autoFit(id)} title={t('files.cols.resize')} />}
          </div>
        );
      })}
      {drag && (
        <div className="fl-ghost" aria-hidden style={{ left: drag.x - drag.dx, top: drag.top, width: drag.width, height: drag.height }}>
          {columnLabel(drag.id, t)}
        </div>
      )}
    </div>
  );
}

const DEFAULT_COLS = defaultColumns();

export function FileList(p: FileListProps) {
  const { t } = useTranslation();
  const listRef = useRef<HTMLDivElement | null>(null);
  useContextActions(listRef, () => p.listActions?.() ?? []);
  const cols = p.columns ?? DEFAULT_COLS;
  const vis = useMemo(() => visibleColumns(cols), [cols]);
  const stop = p.focusName && p.entries.some((e) => e.name === p.focusName) ? p.focusName : p.entries[0]?.name;
  const setListRef = (el: HTMLDivElement | null) => {
    listRef.current = el;
    if (typeof p.listRef === 'function') p.listRef(el);
    else if (p.listRef) (p.listRef as { current: HTMLDivElement | null }).current = el;
  };
  const style = { '--fl-cols': gridTemplate(cols), '--fl-min': `${minRowWidth(cols)}px` } as React.CSSProperties;
  return (
    <div className="fl" style={style}>
      <Headers cols={cols} onColumns={p.onColumns} listEl={() => listRef.current} />
      <div
        ref={setListRef}
        id={p.id}
        className="ssh-flist"
        role="listbox"
        aria-multiselectable
        aria-label={p.label}
        tabIndex={p.entries.length ? -1 : 0}
        aria-busy={p.loading || undefined}
        onPointerDown={p.onListPointerDown}
        onKeyDown={p.onKeyDown}
        onFocus={p.onFocus}
      >
        {p.error && <p className="ssh-sftp-msg m-0 text-danger">{p.error}</p>}
        {!p.error && !p.listed && <p className="ssh-sftp-msg m-0">{t('ssh.sftpLoading')}</p>}
        {p.here && p.up && (
          <button
            type="button"
            role="option"
            aria-selected={false}
            tabIndex={-1}
            data-dropdir={p.up}
            className={cn('ssh-frow', p.moveTarget === p.up && 'droptarget')}
            onDoubleClick={p.onUp}
            onDragEnter={() => p.onRowDragOver?.(null)}
          >
            {vis.map((id) =>
              id === 'name' ? (
                <span key={id} className="nm">
                  <FileIcon entry={{ name: '..', kind: 'dir' }} />
                  ..
                </span>
              ) : (
                <span key={id} />
              ),
            )}
          </button>
        )}
        {p.entries.map((e) => (
          <FileRow key={e.name} e={e} p={p} cols={vis} tabStop={e.name === stop} />
        ))}
        {p.listed && p.filtered && p.entries.length === 0 && <p className="ssh-sftp-msg m-0">{t('ssh.noFilterMatch')}</p>}
        {p.truncated && <p className="ssh-sftp-msg m-0">{t('ssh.truncated')}</p>}
        {p.band && <div className="ssh-band" style={{ left: p.band.left, top: p.band.top, width: p.band.right - p.band.left, height: p.band.bottom - p.band.top }} aria-hidden />}
      </div>
    </div>
  );
}

