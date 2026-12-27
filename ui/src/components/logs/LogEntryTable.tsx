import { memo, useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Collapse, IconButton, NewDot, SearchInput, StatusDot, statusPillClass } from '@/components/ui/primitives';
import { Dropdown } from '@/components/ui/Dropdown';
import { Icon, type IconName } from '@/components/Icon';
import { LogEntryDetail } from '@/components/logs/LogEntryDetail';
import { WholeFileSearch } from '@/components/logs/WholeFileSearch';
import { useLogEntries } from '@/components/logs/use-log-entries';
import { useNewestPin } from '@/components/logs/use-newest-pin';
import { formatBytes } from '@/lib/log-lines';
import {
  PAGE_SIZES,
  filterEntries,
  findEntryAt,
  levelChips,
  loadHiddenLevels,
  loadOrder,
  loadPageSize,
  pageContaining,
  pageOf,
  saveHiddenLevels,
  saveOrder,
  savePageSize,
  type SortOrder,
} from '@/lib/log-view';
import { useSeenAfterVisit, useSeenFeature } from '@/lib/seen-feature';
import { useToast } from '@/lib/toast';
import { cn } from '@/lib/utils';
import { countLevels, decodeLogLink, encodeLogLink, type EntryLevel, type LogFormat, type LogLink, type ParsedEntry } from '@shared/log-parse';
import { copyText } from '@/lib/clipboard';
import { useContextActions } from '@/lib/context-actions';

export const LEVEL_LOOK: Record<EntryLevel, { icon: IconName | null; tone: string; tint: string }> = {
  emergency: { icon: 'levelError', tone: 'text-danger', tint: 'bg-danger/[0.07]' },
  alert: { icon: 'levelError', tone: 'text-danger', tint: 'bg-danger/[0.07]' },
  critical: { icon: 'levelError', tone: 'text-danger', tint: 'bg-danger/[0.07]' },
  error: { icon: 'levelError', tone: 'text-danger', tint: 'bg-danger/[0.05]' },
  warning: { icon: 'levelWarning', tone: 'text-warning', tint: 'bg-warning/[0.05]' },
  notice: { icon: 'levelInfo', tone: 'text-accent', tint: '' },
  info: { icon: 'levelInfo', tone: 'text-accent', tint: '' },
  debug: { icon: 'levelDebug', tone: 'text-text-muted', tint: '' },
  none: { icon: null, tone: 'text-text-muted', tint: '' },
};

const pad = (n: number) => String(n).padStart(2, '0');
/** `2026-10-20 10:00:00` in local time — one shape for every format; the raw stamp is the tooltip. */
function formatTime(e: ParsedEntry): string {
  if (e.time === null) return e.ts ?? '';
  const d = new Date(e.time);
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
}

function LevelBadge({ level, label }: { level: EntryLevel; label: string }) {
  const look = LEVEL_LOOK[level];
  return (
    <span className={cn('flex min-w-0 items-center gap-1.5 text-xs font-medium', look.tone)}>
      {look.icon ? <Icon name={look.icon} size={13} className="shrink-0" aria-hidden /> : <span aria-hidden className="w-[13px] shrink-0 text-center">–</span>}
      <span className="truncate">{label}</span>
    </span>
  );
}

interface RowProps {
  entry: ParsedEntry;
  index: number;
  format: LogFormat;
  expanded: boolean;
  fresh: boolean;
  showChannel: boolean;
  levelLabel: string;
  detailId: string;
  onToggle: (offset: number) => void;
  /** Absent: the entry has no link to copy (a server's log read over SSH). */
  onCopyLink?: (offset: number) => void;
  marker: ReactNode;
}

/** One entry of the log view (also a server's log). */
export const EntryRow = memo(function EntryRow({ entry, index, format, expanded, fresh, showChannel, levelLabel, detailId, onToggle, onCopyLink, marker }: RowProps) {
  const { t } = useTranslation();
  const toast = useToast();
  const look = LEVEL_LOOK[entry.level];
  const a = entry.access;
  // Right-click on an entry: the actions of its detail, without opening it first.
  const rowRef = useRef<HTMLLIElement>(null);
  useContextActions(rowRef, () => [
    { id: 'toggle', label: expanded ? t('contextMenu.collapse') : t('contextMenu.expand'), icon: 'chevronDown', onSelect: () => onToggle(entry.offset) },
    {
      id: 'copy-entry',
      label: t('logs.v2.copyEntry'),
      icon: 'copy',
      onSelect: () => void copyText(entry.text).then((ok) => ok && toast.success(t('logs.v2.entryCopied'))),
    },
    ...(onCopyLink ? [{ id: 'copy-link', label: t('logs.v2.copyLink'), icon: 'link' as const, onSelect: () => onCopyLink(entry.offset) }] : []),
  ]);
  return (
    <li ref={rowRef} className={cn('border-b border-border/50', fresh && 'log-entry-in')}>
      <button
        type="button"
        data-entry-row={entry.offset}
        aria-expanded={expanded}
        aria-controls={expanded ? detailId : undefined}
        onClick={() => onToggle(entry.offset)}
        className={cn(
          'grid w-full items-center gap-3 px-4 py-1.5 text-start transition-colors hover:bg-surface/70 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/60',
          a ? ACCESS_COLS : showChannel ? COLS_CHANNEL : COLS,
          look.tint,
          expanded && 'bg-surface/80',
        )}
      >
        {a ? (
          <span className={cn('flex items-center gap-1.5 text-xs font-semibold tabular-nums', look.tone)}>
            {look.icon && <Icon name={look.icon} size={13} aria-hidden />}
            {a.status}
          </span>
        ) : (
          <LevelBadge level={entry.level} label={levelLabel} />
        )}
        <span dir="ltr" data-col="time" className={cn(NARROW_HIDE, 'truncate text-start font-mono text-2xs tabular-nums text-text-muted')} title={entry.ts ?? undefined}>
          {formatTime(entry)}
        </span>
        {a ? (
          <>
            <span className="font-mono text-2xs font-medium text-text-secondary">{a.method}</span>
            <span dir="ltr" className="truncate text-start font-mono text-xs text-foreground" title={a.path}>
              {a.path}
            </span>
            <span dir="ltr" className={cn(NARROW_HIDE, 'text-end font-mono text-2xs tabular-nums text-text-muted')}>{a.durationMs !== null ? `${a.durationMs} ms` : a.bytes !== null ? formatBytes(a.bytes) : ''}</span>
          </>
        ) : (
          <>
            {showChannel && (
              <span dir="ltr" className={cn(NARROW_HIDE, 'truncate text-start font-mono text-2xs text-text-muted')} title={entry.channel ?? undefined}>
                {entry.channel ?? ''}
              </span>
            )}
            <span dir="ltr" data-col="message" className="flex min-w-0 items-center gap-2 text-start">
              <span className={cn('truncate font-mono text-xs', ['emergency', 'alert', 'critical', 'error'].includes(entry.level) ? 'text-foreground' : 'text-text-secondary')}>
                {entry.message || '\u00a0'}
              </span>
              {entry.lines > 1 && <span className="shrink-0 rounded bg-surface-raised/70 px-1 text-2xs tabular-nums text-text-muted">+{entry.lines - 1}</span>}
            </span>
          </>
        )}
        <span className="flex items-center justify-end gap-1.5 text-2xs tabular-nums text-text-muted">
          {marker}
          {index}
          <Icon name="chevronDown" size={12} className={cn('shrink-0 transition-transform motion-reduce:transition-none', !expanded && '-rotate-90 rtl:rotate-90')} aria-hidden />
        </span>
      </button>
      <Collapse open={expanded}>
        <LogEntryDetail id={detailId} entry={entry} format={format} onCopyLink={onCopyLink ? () => onCopyLink(entry.offset) : undefined} />
      </Collapse>
    </li>
  );
});

// The viewer is a container (`@container` on the scroller). Under 32rem (the 900x600 minimum
// window leaves it about 20rem) the fixed Time, Channel and Duration columns would take every
// pixel and the message none: they are left out there (NARROW_HIDE; the time stays in the row's
// title and its detail) and come back from `@lg` up.
export const COLS = 'grid-cols-[5.5rem_minmax(0,1fr)_3rem] @lg:grid-cols-[7rem_9.5rem_minmax(0,1fr)_4rem]';
const COLS_CHANNEL = 'grid-cols-[5.5rem_minmax(0,1fr)_3rem] @lg:grid-cols-[7rem_9.5rem_6.5rem_minmax(0,1fr)_4rem]';
const ACCESS_COLS = 'grid-cols-[3.5rem_3.5rem_minmax(0,1fr)_3rem] @lg:grid-cols-[4rem_9.5rem_3.5rem_minmax(0,1fr)_5rem_4rem]';
export const NARROW_HIDE = 'hidden @lg:block';

/** Longest text "Explain with AI" sends from the log view (the engine caps again). */
const MAX_EXPLAIN_TEXT = 12_000;

/**
 * What "Explain with AI" asks about: the expanded entry, else the entries on
 * the current page in display order, cut at MAX_EXPLAIN_TEXT.
 */
/** One filter-chip look for the level toggles and the "more levels" chip. */
export const FILTER_CHIP =
  'flex h-7 items-center gap-1.5 rounded-full px-2.5 text-xs font-medium ring-1 ring-inset transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60';

export function explainText(entries: readonly { offset: number; text: string }[], visible: readonly number[], expanded: number | null): string {
  const open = expanded === null ? undefined : entries.find((e) => e.offset === expanded);
  const parts = open ? [open.text] : visible.map((i) => entries[i]?.text ?? '').filter(Boolean);
  let out = '';
  for (const p of parts) {
    if (out.length + p.length + 1 > MAX_EXPLAIN_TEXT) {
      if (!out) out = p.slice(0, MAX_EXPLAIN_TEXT);
      break;
    }
    out += (out ? '\n' : '') + p;
  }
  return out;
}

/**
 * Logs viewer v2: a log as a table of ENTRIES (level, time, channel, message,
 * index). Level chips with live counts (remembered per source), whole-entry
 * search with a regex toggle, newest/oldest first, pages, an expandable entry
 * (stack, context, copy, link), live follow that pauses while hidden, and the
 * whole-file search for anything older than the loaded window.
 *
 * Keyboard: ↑/↓ moves between entries, Enter/Space expands, `/` focuses the
 * search, Esc clears it (or collapses the open entry).
 */
export function LogEntryTable({
  sourceId,
  label,
  anchor = null,
  onOpenLink,
  heightClass = 'min-h-0 flex-1',
  reloadKey = 0,
  onMeta,
  explain,
}: {
  sourceId: string;
  /** File name shown by the whole-file search. */
  label: string;
  /** A linked entry's byte offset: opened, expanded and focused once loaded. */
  anchor?: number | null;
  /** A pasted `envkit://logs?…` link (any source). */
  onOpenLink?: (link: LogLink) => void;
  heightClass?: string;
  /** Bump to re-read the file. */
  reloadKey?: number;
  /** The file actually read (a logical source's newest file). */
  onMeta?: (meta: { file: string; size: number } | null) => void;
  /**
   * "Explain with AI" in the toolbar (site Logs view): called with the open
   * entry's text, else the entries on the current page (capped).
   */
  explain?: { onExplain: (text: string) => void; busy?: boolean; isNew?: boolean };
}) {
  const { t } = useTranslation();
  const toast = useToast();
  const data = useLogEntries(sourceId, { anchor });
  const { entries, meta } = data;
  const format = meta?.format ?? 'generic';
  const metaFile = meta?.file;
  const metaSize = meta?.size;
  useEffect(() => {
    onMeta?.(metaFile !== undefined && metaSize !== undefined ? { file: metaFile, size: metaSize } : null);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [metaFile, metaSize]);

  const [query, setQuery] = useState('');
  const [regex, setRegex] = useState(false);
  const [order, setOrderState] = useState<SortOrder>(loadOrder);
  const [pageSize, setPageSizeState] = useState(loadPageSize);
  const [page, setPage] = useState(0);
  const [hidden, setHiddenState] = useState<Set<EntryLevel>>(() => loadHiddenLevels(sourceId));
  const [showRare, setShowRare] = useState(false);
  const [expanded, setExpanded] = useState<number | null>(null);
  const [searching, setSearching] = useState(false);
  const [pendingAnchor, setPendingAnchor] = useState<number | null>(anchor);
  const searchRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLOListElement>(null);
  const scrollerRef = useRef<HTMLDivElement>(null);
  const focusAfter = useRef<number | null>(null);
  const wholeFileMarker = useSeenAfterVisit('feat-logs-whole-file-search', true);
  // New in the Logs viewer v2: one dot on the first entry until one is expanded.
  const expandMarker = useSeenFeature('feat-logs-entries-v2');

  const prevSource = useRef(sourceId);
  useEffect(() => {
    if (prevSource.current === sourceId) return;
    prevSource.current = sourceId;
    setHiddenState(loadHiddenLevels(sourceId));
    setQuery('');
    setPage(0);
    setExpanded(null);
    setSearching(false);
  }, [sourceId]);
  useEffect(() => setPendingAnchor(anchor), [anchor, sourceId]);
  const firstReload = useRef(true);
  useEffect(() => {
    if (firstReload.current) {
      firstReload.current = false;
      return;
    }
    data.reload();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [reloadKey]);

  const setHidden = (next: Set<EntryLevel>) => {
    setHiddenState(next);
    saveHiddenLevels(sourceId, next);
    setPage(0);
  };
  const setOrder = (o: SortOrder) => {
    setOrderState(o);
    saveOrder(o);
    setPage(0);
  };

  const counts = useMemo(() => countLevels(entries), [entries]);
  const chips = useMemo(() => levelChips(counts, hidden), [counts, hidden]);
  const filtered = useMemo(() => filterEntries(entries, { text: query, regex, hidden, order }), [entries, query, regex, hidden, order]);
  const info = pageOf(filtered.indices.length, page, pageSize);
  const visible = filtered.indices.slice(info.start, info.end);
  const showChannel = useMemo(() => entries.some((e) => e.channel), [entries]);
  // Newest is page 0, at the top. A live line stays there; scrolling down to
  // read an older row on this page is left alone.
  const pin = useNewestPin(scrollerRef, entries, order === 'newest', `${order}:${info.page}`, 'data-entry-row');

  // A linked entry: clear what would hide it, open its page, expand and focus it.
  useEffect(() => {
    if (pendingAnchor === null || !meta || data.loading) return;
    const at = findEntryAt(entries, pendingAnchor);
    // Not in this window yet: wait for the one read around it.
    if (at === -1 && data.loadedAnchor !== pendingAnchor) return;
    setPendingAnchor(null);
    if (at === -1) {
      toast.error(t('logs.v2.linkNotFound'), { reported: false });
      return;
    }
    const e = entries[at]!;
    const nextHidden = new Set(hidden);
    nextHidden.delete(e.level);
    setHiddenState(nextHidden);
    setQuery('');
    const all = filterEntries(entries, { text: '', regex: false, hidden: nextHidden, order }).indices;
    setPage(pageContaining(all.indexOf(at), pageSize));
    setExpanded(e.offset);
    focusAfter.current = e.offset;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pendingAnchor, meta, data.loading, data.loadedAnchor, entries]);

  useEffect(() => {
    const target = focusAfter.current;
    if (target === null) return;
    const el = listRef.current?.querySelector<HTMLButtonElement>(`[data-entry-row="${target}"]`);
    if (el) {
      focusAfter.current = null;
      el.focus();
      el.scrollIntoView({ block: 'nearest' });
    }
  });

  // `/` focuses the search from anywhere in the page (not while typing elsewhere).
  useEffect(() => {
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (e.key !== '/' || e.metaKey || e.ctrlKey || e.altKey) return;
      const tgt = e.target as HTMLElement | null;
      if (tgt && (tgt.closest('input, textarea, select, [contenteditable="true"]') || tgt.closest('[role="dialog"]'))) return;
      e.preventDefault();
      searchRef.current?.focus();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);

  const toggle = useCallback(
    (offset: number) => {
      expandMarker.markSeen();
      setExpanded((cur) => (cur === offset ? null : offset));
    },
    [expandMarker],
  );

  const copyLink = useCallback(
    (offset: number) => {
      void copyText(encodeLogLink({ source: sourceId, offset })).then((ok) => ok && toast.success(t('logs.v2.linkCopied')));
    },
    [sourceId, toast, t],
  );

  const onListKey = (e: KeyboardEvent<HTMLOListElement>) => {
    if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp' && e.key !== 'Escape' && e.key !== 'Home' && e.key !== 'End') return;
    const rows = [...(listRef.current?.querySelectorAll<HTMLButtonElement>('[data-entry-row]') ?? [])];
    const cur = rows.indexOf(document.activeElement as HTMLButtonElement);
    if (e.key === 'Escape') {
      if (expanded !== null) {
        e.preventDefault();
        const row = listRef.current?.querySelector<HTMLButtonElement>(`[data-entry-row="${expanded}"]`);
        setExpanded(null);
        row?.focus();
      }
      return;
    }
    e.preventDefault();
    const next =
      e.key === 'Home' ? 0 : e.key === 'End' ? rows.length - 1 : e.key === 'ArrowDown' ? Math.min(rows.length - 1, cur + 1) : Math.max(0, cur - 1);
    if (e.key === 'ArrowDown' && cur === rows.length - 1 && info.page < info.pages - 1) {
      setPage(info.page + 1);
      focusAfter.current = entries[filtered.indices[info.end]!]?.offset ?? null;
      return;
    }
    if (e.key === 'ArrowUp' && cur === 0 && info.page > 0) {
      setPage(info.page - 1);
      focusAfter.current = entries[filtered.indices[info.start - 1]!]?.offset ?? null;
      return;
    }
    rows[next]?.focus();
  };

  const levelName = (l: EntryLevel) => t(`logs.v2.level.${l}`);
  const freshHidden = data.fresh.size > 0 && (order === 'oldest' ? info.page < info.pages - 1 : info.page > 0);
  const isLive = data.following && !data.paused && !meta?.anchored;
  const isEmpty = Boolean(meta) && entries.length === 0 && !data.loading;
  const rangeFrom = filtered.indices.length ? info.start + 1 : 0;

  return (
    <div className={cn('flex flex-col', heightClass)}>
      {/* Search · level chips · order · live · whole file */}
      <div className="flex flex-wrap items-center gap-2 border-b border-border/60 bg-background/30 px-4 py-2">
        <div className="relative min-w-44 flex-1 sm:max-w-sm">
          {/* The shared SearchInput, with the regex toggle and clear button over its end. */}
          <SearchInput
            ref={searchRef}
            type="text"
            // The buttons lie over the frame's end: the room for them is the frame's, which follows the
            // window's direction, not the field's.
            wrapperClassName={cn('w-full pe-14', filtered.error && 'border-danger/60')}
            dir={query ? 'ltr' : undefined}
            value={query}
            spellCheck={false}
            onChange={(e) => {
              const link = decodeLogLink(e.target.value);
              if (link && onOpenLink) {
                setQuery('');
                onOpenLink(link);
                return;
              }
              setQuery(e.target.value);
              setPage(0);
            }}
            onKeyDown={(e) => {
              if (e.key === 'Escape') {
                if (query) {
                  e.preventDefault();
                  e.stopPropagation();
                  setQuery('');
                } else (e.target as HTMLInputElement).blur();
              } else if (e.key === 'ArrowDown') {
                e.preventDefault();
                listRef.current?.querySelector<HTMLButtonElement>('[data-entry-row]')?.focus();
              }
            }}
            placeholder={t('logs.v2.searchPlaceholder')}
            aria-label={t('logs.v2.searchPlaceholder')}
            aria-invalid={filtered.error ? true : undefined}
            className={cn('text-start text-xs', regex && 'font-mono')}
          />
          <span className="absolute end-1 top-1/2 flex -translate-y-1/2 items-center gap-0.5">
            {!query && (
              <kbd aria-hidden className="rounded border border-border px-1 font-mono text-2xs leading-4 text-text-muted">
                /
              </kbd>
            )}
            {query && (
              <button type="button" onClick={() => setQuery('')} aria-label={t('common.clear')} className="rounded p-0.5 text-text-muted hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60">
                <Icon name="clear" size={13} />
              </button>
            )}
            <button
              type="button"
              dir="ltr"
              aria-pressed={regex}
              onClick={() => setRegex((v) => !v)}
              title={t('logs.v2.regex')}
              aria-label={t('logs.v2.regex')}
              className={cn(
                'rounded px-1 font-mono text-2xs font-semibold transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60',
                regex ? 'bg-primary/15 text-primary' : 'text-text-muted hover:text-foreground',
              )}
            >
              .*
            </button>
          </span>
        </div>

        <div role="group" aria-label={t('logs.v2.levels')} className="flex flex-wrap items-center gap-1">
          {chips
            .filter((c) => showRare || !c.rare)
            .map((c) => {
              const on = !hidden.has(c.level);
              const look = LEVEL_LOOK[c.level];
              return (
                <button
                  key={c.level}
                  type="button"
                  aria-pressed={on}
                  onClick={() => {
                    const next = new Set(hidden);
                    if (on) next.add(c.level);
                    else next.delete(c.level);
                    setHidden(next);
                  }}
                  className={cn(
                    FILTER_CHIP,
                    on ? cn('bg-surface/70 ring-border', look.tone) : 'text-text-muted ring-border/50 line-through decoration-text-muted/60 hover:text-text-secondary',
                  )}
                >
                  {look.icon && <Icon name={look.icon} size={12} aria-hidden />}
                  {levelName(c.level)}
                  <span className={cn('tabular-nums', on ? 'text-text-secondary' : 'text-text-muted')}>{c.count.toLocaleString()}</span>
                </button>
              );
            })}
          {chips.some((c) => c.rare) && (
            <button
              type="button"
              aria-expanded={showRare}
              onClick={() => setShowRare((v) => !v)}
              className={cn(FILTER_CHIP, 'text-text-muted ring-border/50 hover:text-foreground')}
            >
              {showRare ? t('logs.v2.fewerLevels') : t('logs.v2.moreLevels', { count: chips.filter((c) => c.rare).length })}
            </button>
          )}
        </div>

        <div className="ms-auto flex items-center gap-1">
          {explain && (
            <Button
              size="sm"
              variant="ghost"
              className="h-8"
              busy={explain.busy}
              disabled={visible.length === 0}
              title={t('aiAgent.explainLogsHint')}
              onClick={() => explain.onExplain(explainText(entries, visible, expanded))}
            >
              <Icon name="sparkles" size={13} />
              {t('aiAgent.explain')}
              {explain.isNew && <NewDot title={t('nav.newFeature')} />}
            </Button>
          )}
          <button
            type="button"
            aria-pressed={isLive}
            disabled={Boolean(meta?.anchored)}
            onClick={() => data.setPaused((p) => !p)}
            title={isLive ? t('logs.v2.pause') : t('logs.v2.resume')}
            className={cn(
              statusPillClass(isLive ? 'running' : 'paused'),
              'h-8 transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60 disabled:opacity-50',
            )}
          >
            <StatusDot state={isLive ? 'running' : 'paused'} size="xs" className="bg-current" />
            {isLive ? t('logs.live') : t('logs.paused')}
          </button>
          <IconButton
            size="sm"
            onClick={() => setOrder(order === 'newest' ? 'oldest' : 'newest')}
            label={order === 'newest' ? t('logs.sortNewest') : t('logs.sortOldest')}
          >
            <Icon name="sort" size={14} className={cn('transition-transform', order === 'oldest' && 'rotate-180')} />
          </IconButton>
          <span className="relative inline-flex">
            <IconButton
              size="sm"
              aria-pressed={searching}
              onClick={() => {
                wholeFileMarker.markSeen();
                setSearching((v) => !v);
              }}
              label={t('logs.search.action')}
            >
              <Icon name="log" size={14} />
            </IconButton>
            {!wholeFileMarker.seen && <NewDot className="pointer-events-none absolute -end-0.5 -top-0.5" title={t('nav.newFeature')} />}
          </span>
        </div>
      </div>

      {searching && (
        <WholeFileSearch
          sources={[{ id: sourceId, label }]}
          onClose={() => setSearching(false)}
          onShowInViewer={(hit) => {
            setSearching(false);
            setPendingAnchor(hit.offset);
            data.jumpTo(hit.offset);
          }}
        />
      )}

      {filtered.error && (
        <p role="alert" className="border-b border-border/60 px-4 py-1.5 text-2xs text-danger">
          {t('logs.v2.invalidRegex', { error: filtered.error })}
        </p>
      )}

      <div
        ref={scrollerRef}
        onScroll={(e) => pin.onScroll(e.currentTarget)}
        className="@container relative min-h-0 flex-1 overflow-y-auto overscroll-contain bg-background"
      >
        {visible.length > 0 && (
          <div
            aria-hidden
            className={cn(
              'sticky top-0 z-10 grid gap-3 border-b border-border/60 bg-background/95 px-4 py-1.5 text-2xs font-medium text-text-muted',
              format === 'access' ? ACCESS_COLS : showChannel ? COLS_CHANNEL : COLS,
            )}
          >
            {format === 'access' ? (
              <>
                <span>{t('logs.v2.col.status')}</span>
                <span className={NARROW_HIDE}>{t('logs.v2.col.time')}</span>
                <span>{t('logs.v2.col.method')}</span>
                <span>{t('logs.v2.col.path')}</span>
                <span className={cn(NARROW_HIDE, 'text-end')}>{t('logs.v2.col.duration')}</span>
              </>
            ) : (
              <>
                <span>{t('logs.v2.col.level')}</span>
                <span className={NARROW_HIDE}>{t('logs.v2.col.time')}</span>
                {showChannel && <span className={NARROW_HIDE}>{t('logs.v2.col.channel')}</span>}
                <span>{t('logs.v2.col.message')}</span>
              </>
            )}
            <span className="text-end">#</span>
          </div>
        )}
        <ol ref={listRef} onKeyDown={onListKey} aria-label={t('logs.v2.entriesLabel', { file: label })} className="flex flex-col">
          {visible.map((i, k) => {
            const e = entries[i]!;
            return (
              <EntryRow
                key={e.offset}
                entry={e}
                index={data.dropped + i + 1}
                format={format}
                expanded={expanded === e.offset}
                fresh={data.fresh.has(e.offset)}
                showChannel={showChannel}
                levelLabel={levelName(e.level)}
                detailId={`log-entry-${e.offset}`}
                onToggle={toggle}
                onCopyLink={copyLink}
                marker={k === 0 && info.page === 0 && !expandMarker.seen ? <NewDot title={t('nav.newFeature')} /> : null}
              />
            );
          })}
        </ol>
        {(data.loading && !meta) || isEmpty || data.error || (meta && entries.length > 0 && visible.length === 0) ? (
          <div className="pointer-events-none absolute inset-0 flex flex-col items-center justify-center gap-3 p-6 text-center">
            <span className="flex size-11 items-center justify-center rounded-xl bg-surface-raised/60 ring-1 ring-inset ring-border">
              <Icon name={entries.length ? 'search' : 'log'} size={18} className="text-text-muted" aria-hidden />
            </span>
            <p className="max-w-xs text-sm text-text-secondary" role="status">
              {data.error ?? (data.loading && !meta ? t('common.loading') : isEmpty ? t('logs.empty') : t('logs.v2.noMatch'))}
            </p>
          </div>
        ) : null}
        {freshHidden && (
          <button
            type="button"
            onClick={() => setPage(order === 'newest' ? 0 : info.pages - 1)}
            className="sticky bottom-3 mx-auto mt-2 flex items-center gap-1.5 rounded-full bg-surface px-3.5 py-1.5 text-xs font-medium text-primary shadow-lg ring-1 ring-primary/40 transition-colors hover:bg-primary/10"
          >
            <Icon name="arrowUp" size={13} className={cn(order === 'oldest' && 'rotate-180')} aria-hidden />
            {t('logs.v2.newEntries', { count: data.fresh.size })}
          </button>
        )}
      </div>

      {/* Pages */}
      {filtered.indices.length > 0 && (
        <div className="flex flex-wrap items-center gap-2 border-t border-border/60 px-4 py-1.5 text-2xs text-text-muted">
          <span className="tabular-nums">
            {t('logs.v2.range', { from: rangeFrom.toLocaleString(), to: info.end.toLocaleString(), total: filtered.indices.length.toLocaleString() })}
          </span>
          <span className="ms-auto flex items-center gap-1">
            <IconButton size="sm" disabled={info.page === 0} onClick={() => setPage(info.page - 1)} label={t('logs.v2.prevPage')}>
              <Icon name="chevronLeft" size={14} className="rtl:rotate-180" />
            </IconButton>
            <span className="px-1 tabular-nums">{t('logs.v2.page', { page: info.page + 1, pages: info.pages })}</span>
            <IconButton size="sm" disabled={info.page >= info.pages - 1} onClick={() => setPage(info.page + 1)} label={t('logs.v2.nextPage')}>
              <Icon name="chevronRight" size={14} className="rtl:rotate-180" />
            </IconButton>
            <Dropdown
              controlSize="sm"
              className="w-28"
              ariaLabel={t('logs.v2.perPage')}
              value={String(pageSize)}
              options={PAGE_SIZES.map((n) => ({ value: String(n), label: t('logs.v2.perPageN', { count: n }) }))}
              onChange={(v) => {
                setPageSizeState(Number(v));
                savePageSize(Number(v));
                setPage(0);
              }}
            />
          </span>
        </div>
      )}

      {/* Footer: totals, size, parse time, history */}
      <footer className="flex flex-wrap items-center gap-x-4 gap-y-1 border-t border-border/60 px-4 py-1.5 text-2xs text-text-muted">
        <span>
          {t('logs.v2.entries')} <span className="tabular-nums text-text-secondary">{entries.length.toLocaleString()}</span>
        </span>
        {(query || hidden.size > 0) && (
          <span>
            {t('logs.v2.shown')} <span className="tabular-nums text-text-secondary">{filtered.indices.length.toLocaleString()}</span>
          </span>
        )}
        {meta && (
          <span>
            {t('logs.v2.fileSize')} <span dir="ltr" className="tabular-nums text-text-secondary">{formatBytes(meta.size)}</span>
          </span>
        )}
        {meta && (
          <span>
            {t('logs.v2.parsed')} <span className="tabular-nums text-text-secondary">{t('logs.v2.ms', { ms: meta.parseMs })}</span>
          </span>
        )}
        {meta && meta.anchored ? (
          <span className="ms-auto flex items-center gap-2">
            {t('logs.v2.aroundEntry')}
            <Button size="sm" variant="ghost" className="h-6 px-2 text-2xs" onClick={data.backToLatest}>
              {t('logs.v2.backToLatest')}
            </Button>
          </span>
        ) : meta && meta.start > 0 ? (
          <span className="ms-auto flex items-center gap-2">
            <Icon name="clock" size={12} aria-hidden />
            {t('logs.v2.windowCut', { size: formatBytes(meta.end - meta.start), total: formatBytes(meta.size) })}
            {data.canLoadOlder && (
              <Button size="sm" variant="ghost" className="h-6 px-2 text-2xs" onClick={data.loadOlder}>
                {t('logs.v2.loadOlder')}
              </Button>
            )}
          </span>
        ) : null}
        <span className="sr-only">{t('logs.v2.keysHint')}</span>
      </footer>
    </div>
  );
}
