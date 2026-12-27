import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type CSSProperties } from 'react';
import { createPortal } from 'react-dom';
import { useTranslation } from 'react-i18next';
import { Icon } from '@/components/Icon';
import { Spinner } from '@/components/ui/primitives';
import { computeMenuPosition, type MenuPosition } from '@/lib/menu-position';
import { relativeTime } from '@/lib/cron-describe';
import {
  BRANCH_SEARCH_MIN,
  branchLabel,
  filterBranches,
  goneBranchRows,
  goneRemotes,
  shouldFetchOnOpen,
} from '@/lib/git-branch-picker';
import { cn } from '@/lib/utils';
import type { GitBranchInfo, GitBranchList } from '@shared/ipc';

const PANEL_WIDTH = 352;

/**
 * The Git tab's branch switcher: ONE searchable list instead of a "source"
 * dropdown plus a branch dropdown. Local branches come first (current on top,
 * then most recent) with their ahead/behind; below them, branches that exist on
 * a remote but were never checked out here — picking one creates a local branch
 * tracking it. The footer says when the remote was last fetched and fetches on
 * demand; opening the list fetches first when that is stale (throttled), in the
 * background, so the list is usable immediately.
 *
 * Portaled + fixed like Dropdown, so the toolbar's overflow can't clip it.
 */
export function BranchPicker({
  branches,
  current,
  detached,
  dirty,
  disabled,
  onSelect,
  onFetch,
  onCleanUp,
}: {
  branches: GitBranchList;
  current: string;
  detached: boolean;
  dirty: boolean;
  disabled?: boolean;
  onSelect: (b: GitBranchInfo) => void;
  /** Fetch without throwing; the parent refreshes the overview afterwards. */
  onFetch: () => Promise<{ ok: boolean; output: string }>;
  /** Open the "Clean up" dialog for local branches whose upstream was deleted. */
  onCleanUp?: () => void;
}) {
  const { t, i18n } = useTranslation();
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState('');
  const [activeIdx, setActiveIdx] = useState(0);
  const [fetching, setFetching] = useState(false);
  const [fetchError, setFetchError] = useState<string | null>(null);
  const lastAttempt = useRef<number | null>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const panelRef = useRef<HTMLDivElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const listId = useId();
  const [pos, setPos] = useState<(MenuPosition & { width: number }) | null>(null);

  const remoteCount = branches.remotes.length;
  const gone = useMemo(() => goneBranchRows(branches.list), [branches.list]);
  const showSearch = branches.list.length >= BRANCH_SEARCH_MIN;
  const groups = useMemo(() => filterBranches(branches.list, query), [branches.list, query]);
  // Keyboard order = visual order; rows in another worktree can't be picked.
  const selectable = useMemo(
    () => [...groups.local, ...groups.remote].filter((b) => !b.worktreePath),
    [groups],
  );

  const fetchNow = async () => {
    if (fetching) return;
    lastAttempt.current = Date.now();
    setFetching(true);
    try {
      const r = await onFetch();
      setFetchError(r.ok ? null : r.output || t('siteDetail.git.fetchFailed'));
    } catch (err) {
      setFetchError(String(err));
    } finally {
      setFetching(false);
    }
  };

  // A later successful fetch (the toolbar's Fetch, the tab's fetch on open)
  // makes an earlier "couldn't reach the remote" untrue.
  useEffect(() => {
    if (branches.lastFetchedAt && branches.lastFetchedAt > (lastAttempt.current ?? 0)) setFetchError(null);
  }, [branches.lastFetchedAt]);

  const openPicker = () => {
    if (disabled) return;
    setQuery('');
    setOpen(true);
    if (
      shouldFetchOnOpen({
        remotes: remoteCount,
        lastFetchedAt: branches.lastFetchedAt,
        lastAttemptAt: lastAttempt.current,
        now: Date.now(),
      })
    ) {
      void fetchNow();
    }
  };

  useLayoutEffect(() => {
    if (!open) {
      setPos(null);
      return;
    }
    const trigger = triggerRef.current;
    const panel = panelRef.current;
    if (!trigger || !panel) return;
    const rect = trigger.getBoundingClientRect();
    const width = Math.min(PANEL_WIDTH, window.innerWidth - 16);
    const rtl = document.documentElement.dir === 'rtl';
    const placed = computeMenuPosition({
      anchorRect: rect,
      menuSize: { width, height: panel.offsetHeight },
      viewport: { width: window.innerWidth, height: window.innerHeight },
      // Align to the trigger's START edge (computeMenuPosition aligns to END).
      dir: rtl ? 'ltr' : 'rtl',
      gap: 4,
    });
    setPos({ ...placed, width });
    // Re-place when the content height changes (filtering, a fetch adding rows).
  }, [open, groups.local.length, groups.remote.length, fetching, fetchError]);

  useEffect(() => {
    if (!open) return;
    if (showSearch) searchRef.current?.focus();
    else panelRef.current?.focus();
    const inside = (el: EventTarget | null) =>
      !!el && (triggerRef.current?.contains(el as Node) || panelRef.current?.contains(el as Node));
    const onPointerDown = (e: MouseEvent) => {
      if (!inside(e.target)) setOpen(false);
    };
    const onScroll = (e: Event) => {
      if (!panelRef.current?.contains(e.target as Node)) setOpen(false);
    };
    const onResize = () => setOpen(false);
    document.addEventListener('mousedown', onPointerDown);
    window.addEventListener('scroll', onScroll, true);
    window.addEventListener('resize', onResize);
    return () => {
      document.removeEventListener('mousedown', onPointerDown);
      window.removeEventListener('scroll', onScroll, true);
      window.removeEventListener('resize', onResize);
    };
  }, [open, showSearch]);

  // Start on the current branch; after typing, on the first match.
  useEffect(() => {
    if (!open) return;
    const i = query ? 0 : selectable.findIndex((b) => b.current);
    setActiveIdx(Math.max(0, i));
  }, [open, query, selectable]);

  useEffect(() => {
    if (!open) return;
    const el = panelRef.current?.querySelector<HTMLElement>(`[data-idx="${activeIdx}"]`);
    el?.scrollIntoView({ block: 'nearest' });
  }, [open, activeIdx]);

  const choose = (b: GitBranchInfo) => {
    if (b.worktreePath) return;
    setOpen(false);
    triggerRef.current?.focus();
    if (!b.current) onSelect(b);
  };

  const onKeyDown = (e: React.KeyboardEvent) => {
    switch (e.key) {
      case 'Escape':
        e.preventDefault();
        e.stopPropagation();
        setOpen(false);
        triggerRef.current?.focus();
        break;
      case 'ArrowDown':
        e.preventDefault();
        setActiveIdx((i) => Math.min(selectable.length - 1, i + 1));
        break;
      case 'ArrowUp':
        e.preventDefault();
        setActiveIdx((i) => Math.max(0, i - 1));
        break;
      case 'Enter':
        e.preventDefault();
        if (selectable[activeIdx]) choose(selectable[activeIdx]);
        break;
      case 'Tab':
        setOpen(false);
        break;
    }
  };

  const style: CSSProperties = pos
    ? { top: pos.top, left: pos.left, width: pos.width, maxHeight: pos.maxHeight, zIndex: 'calc(var(--z-modal) + 1)' }
    : { top: 0, left: 0, visibility: 'hidden' };

  const lang = i18n.resolvedLanguage || i18n.language || 'en';
  const status = fetching
    ? t('siteDetail.git.fetching')
    : fetchError
      ? t('siteDetail.git.fetchFailed')
      : remoteCount === 0
        ? t('siteDetail.git.noRemote')
        : branches.lastFetchedAt
          ? t('siteDetail.git.fetchedAgo', { when: relativeTime(new Date(branches.lastFetchedAt), lang) })
          : t('siteDetail.git.neverFetched');

  const optionId = (b: GitBranchInfo) => `${listId}-${b.local ? 'l' : 'r'}-${b.ref}`;
  const active = selectable[activeIdx];

  const row = (b: GitBranchInfo) => {
    const idx = selectable.indexOf(b);
    const blocked = !!b.worktreePath;
    const label = branchLabel(b, remoteCount);
    const title = blocked
      ? t('siteDetail.git.branchInWorktreeHint', { path: b.worktreePath })
      : b.local
        ? b.upstreamGone
          ? t('siteDetail.git.branchGoneHint', { upstream: b.upstream })
          : b.ref
        : t('siteDetail.git.branchTrackHint', { ref: b.ref });
    return (
      <li
        key={optionId(b)}
        id={optionId(b)}
        role="option"
        aria-selected={b.current}
        aria-disabled={blocked || undefined}
        data-idx={blocked ? undefined : idx}
        title={title}
        onMouseEnter={() => !blocked && setActiveIdx(idx)}
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => choose(b)}
        className={cn(
          'flex items-center gap-2 px-3 py-1.5 text-sm',
          blocked ? 'cursor-not-allowed opacity-60' : 'cursor-pointer',
          !blocked && idx === activeIdx && 'bg-surface',
          b.current ? 'text-primary' : 'text-text-secondary',
        )}
      >
        <span className="grid size-4 shrink-0 place-items-center">
          {b.current ? (
            <Icon name="check" size={13} />
          ) : !b.local ? (
            <Icon name="cloudDownload" size={13} className="text-text-muted" />
          ) : null}
        </span>
        {/* <bdi> keeps a name's slashes/dashes in order inside an RTL row. */}
        <span className="min-w-0 flex-1 truncate text-start font-mono text-xs">
          <bdi>{label}</bdi>
        </span>
        <span className="flex shrink-0 items-center gap-1.5 text-2xs tabular-nums">
          {b.local && b.ahead > 0 && (
            <span className="text-success" title={t('siteDetail.git.aheadHint')}>
              ↑{b.ahead}
            </span>
          )}
          {b.local && b.behind > 0 && (
            <span className="text-warning" title={t('siteDetail.git.behindHint')}>
              ↓{b.behind}
            </span>
          )}
          {b.upstreamGone && <span className="text-warning">{t('siteDetail.git.branchGone')}</span>}
          {blocked && <span className="text-text-muted">{t('siteDetail.git.branchInWorktree')}</span>}
          {!b.local && <span className="text-text-muted">{t('siteDetail.git.branchNotCheckedOut')}</span>}
        </span>
      </li>
    );
  };

  const groupHeader = (text: string, count: number) => (
    <li role="presentation" className="flex items-center gap-1.5 px-3 pt-2 pb-1">
      <span className="text-xs font-medium text-text-muted">{text}</span>
      <span className="text-2xs text-text-muted tabular-nums">{count}</span>
    </li>
  );

  const triggerText = detached ? t('siteDetail.git.detached') : current;

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-label={t('siteDetail.git.branch')}
        disabled={disabled}
        onClick={() => (open ? setOpen(false) : openPicker())}
        onKeyDown={(e) => {
          if (!open && (e.key === 'ArrowDown' || e.key === 'Enter' || e.key === ' ')) {
            e.preventDefault();
            openPicker();
          }
        }}
        className={cn(
          'flex h-8 min-w-[9rem] max-w-[16rem] items-center justify-between gap-2 rounded-md border border-input bg-background/60 px-2.5 text-sm text-foreground',
          'transition-colors hover:border-border focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60',
          'disabled:cursor-not-allowed disabled:opacity-50',
        )}
      >
        <span className={cn('truncate text-start font-mono text-xs', detached && 'text-text-muted')} title={triggerText}>
          <bdi>{triggerText}</bdi>
        </span>
        <Icon
          name="chevronDown"
          size={14}
          className={cn('shrink-0 text-text-muted transition-transform duration-200', open && 'rotate-180')}
        />
      </button>

      {open &&
        createPortal(
          <div
            ref={panelRef}
            tabIndex={-1}
            onKeyDown={onKeyDown}
            style={style}
            className="fixed flex flex-col overflow-hidden rounded-lg border border-border bg-surface-raised shadow-xl focus:outline-none"
          >
            {showSearch && (
              <div className="flex items-center gap-2 border-b border-border/70 px-3 py-2">
                <Icon name="search" size={13} className="shrink-0 text-text-muted" />
                <input
                  ref={searchRef}
                  value={query}
                  onChange={(e) => setQuery(e.target.value)}
                  placeholder={t('siteDetail.git.branchSearch')}
                  aria-label={t('siteDetail.git.branchSearch')}
                  aria-controls={listId}
                  aria-activedescendant={active ? optionId(active) : undefined}
                  className="min-w-0 flex-1 bg-transparent text-sm text-foreground placeholder:text-text-muted focus:outline-none"
                />
              </div>
            )}

            <ul
              id={listId}
              role="listbox"
              aria-label={t('siteDetail.git.branch')}
              className="min-h-0 flex-1 overflow-auto py-1"
              style={{ maxHeight: '18rem' }}
            >
              {groups.local.length > 0 && remoteCount > 0 && groups.remote.length > 0 &&
                groupHeader(t('siteDetail.git.branchesLocal'), groups.local.length)}
              {groups.local.map(row)}
              {groups.remote.length > 0 &&
                groupHeader(
                  remoteCount === 1
                    ? t('siteDetail.git.branchesRemote', { remote: branches.remotes[0] })
                    : t('siteDetail.git.branchesRemoteMany'),
                  groups.remote.length,
                )}
              {groups.remote.map(row)}
              {groups.local.length + groups.remote.length === 0 && (
                <li role="presentation" className="px-3 py-3 text-sm text-text-muted">
                  {t('siteDetail.git.branchNoMatch', { q: query.trim() })}
                </li>
              )}
            </ul>

            {gone.length > 0 && onCleanUp && (
              <div className="flex items-center gap-2 border-t border-border/70 px-3 py-2 text-xs">
                <span className="min-w-0 flex-1 text-warning">
                  {t('siteDetail.git.goneBanner', { count: gone.length, remote: goneRemotes(gone) })}
                </span>
                <button
                  type="button"
                  onClick={() => {
                    setOpen(false);
                    onCleanUp();
                  }}
                  className={cn(
                    'inline-flex shrink-0 items-center gap-1.5 rounded px-1.5 py-1 text-text-secondary transition-colors',
                    'hover:bg-surface hover:text-primary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60',
                  )}
                >
                  <Icon name="trash" size={12} />
                  {t('siteDetail.git.cleanUp')}
                </button>
              </div>
            )}

            {dirty && (
              <p className="border-t border-border/70 px-3 py-2 text-xs text-text-muted">
                {t('siteDetail.git.dirtySwitchHint')}
              </p>
            )}

            <div className="flex items-center gap-2 border-t border-border/70 px-3 py-2 text-xs">
              <span
                role="status"
                className={cn('min-w-0 flex-1 truncate', fetchError ? 'text-warning' : 'text-text-muted')}
                title={fetchError ?? undefined}
              >
                {status}
              </span>
              {remoteCount > 0 && (
                <button
                  type="button"
                  onClick={() => void fetchNow()}
                  disabled={fetching}
                  className={cn(
                    'inline-flex shrink-0 items-center gap-1.5 rounded px-1.5 py-1 text-text-secondary transition-colors',
                    'hover:bg-surface hover:text-primary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60',
                    'disabled:cursor-default disabled:opacity-60',
                  )}
                >
                  {fetching ? <Spinner className="size-3" /> : <Icon name="refresh" size={12} />}
                  {t('siteDetail.git.fetchNow')}
                </button>
              )}
            </div>
          </div>,
          document.body,
        )}
    </>
  );
}
