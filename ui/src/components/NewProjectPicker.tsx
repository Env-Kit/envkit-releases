import { useLayoutEffect, useRef, useState, type KeyboardEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { FrameworkLogo, type FrameworkLogoId } from '@/components/FrameworkLogo';
import { BetaBadge } from '@/components/LaravelRustSetup';
import { Modal } from '@/components/ui/Modal';
import { Empty, NewDot, SearchInput, SegmentedControl } from '@/components/ui/primitives';
import {
  displayOrder,
  filterEntries,
  NEW_PROJECT_GROUP_OF,
  NEW_PROJECT_GROUPS,
  nextCardIndex,
  type NewProjectGroup,
  type PickerEntry,
  type PickerKey,
} from '@/lib/new-project-picker';
import { cn } from '@/lib/utils';

export type NewProjectChoice = PickerEntry & {
  logo: FrameworkLogoId;
  /** The language, drawn small on the logo's corner (tells the three Laravels apart). */
  lang?: FrameworkLogoId;
  beta?: boolean;
  isNew?: boolean;
  /** Opens that project type's own create dialog (unchanged from the old dropdown). */
  run: () => void;
};

type GroupFilter = NewProjectGroup | 'all';

const ARROW_KEYS = new Set<string>(['ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight', 'Home', 'End']);

/**
 * Sites → New project: one dialog with every project type, grouped and
 * filterable, instead of a long scrolling dropdown.
 * Focus starts in the search box; typing filters, Enter opens the first match,
 * Down enters the cards and the arrows move between them as drawn (Up from the
 * top goes back to the search box), Escape clears the search, then closes.
 * A row of group filters (All, PHP, Rust & Go, JavaScript, Other) sits next to
 * the search; the cards below are one grid of equal-height cards in group
 * order, so their edges line up and all ten fit the smallest window (900×600).
 */
export function NewProjectPicker({
  open,
  onClose,
  choices,
}: {
  open: boolean;
  onClose: () => void;
  choices: readonly NewProjectChoice[];
}) {
  const { t } = useTranslation();
  const [query, setQuery] = useState('');
  const [group, setGroup] = useState<GroupFilter>('all');
  const searchRef = useRef<HTMLInputElement>(null);
  const gridRef = useRef<HTMLUListElement>(null);
  const resultsRef = useRef<HTMLDivElement>(null);
  // The full list's height, kept while a search narrows it, so the dialog doesn't shrink and
  // jump to a new centre with every letter typed.
  const [fullHeight, setFullHeight] = useState<number | undefined>(undefined);
  useLayoutEffect(() => {
    if (open && !query && group === 'all' && resultsRef.current) setFullHeight(resultsRef.current.offsetHeight);
  }, [open, query, group, choices]);

  const groupLabel = (g: NewProjectGroup) => t(`sites.newPicker.group.${g}`);
  const shown = filterEntries(choices, query, groupLabel).filter((c) => group === 'all' || NEW_PROJECT_GROUP_OF[c.id] === group);
  const ordered = displayOrder(shown);
  const groupsPresent = NEW_PROJECT_GROUPS.filter((g) => choices.some((c) => NEW_PROJECT_GROUP_OF[c.id] === g));
  const first = ordered[0];

  const close = () => {
    setQuery('');
    setGroup('all');
    onClose();
  };
  const pick = (choice: NewProjectChoice) => {
    close();
    choice.run();
  };

  const cards = () => [...(gridRef.current?.querySelectorAll<HTMLButtonElement>('[data-picker-card]') ?? [])];

  const onGridKey = (e: KeyboardEvent<HTMLUListElement>) => {
    const list = cards();
    const at = list.indexOf(document.activeElement as HTMLButtonElement);
    if (at === -1) return;
    if (ARROW_KEYS.has(e.key)) {
      e.preventDefault();
      const rects = list.map((el) => {
        const r = el.getBoundingClientRect();
        return { left: r.left, top: r.top, width: r.width, height: r.height };
      });
      // Spatial, so the mirrored Arabic/Persian layout needs no special case.
      const next = nextCardIndex(rects, at, e.key as PickerKey);
      if (next === -1) searchRef.current?.focus();
      else list[next]?.focus();
      return;
    }
    // Type-to-filter from a card: the letter goes to the search box.
    if (e.key.length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey && e.key !== ' ') {
      e.preventDefault();
      setQuery((q) => q + e.key);
      searchRef.current?.focus();
    } else if (e.key === 'Backspace') {
      e.preventDefault();
      setQuery((q) => q.slice(0, -1));
      searchRef.current?.focus();
    }
  };

  const onSearchKey = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      cards()[0]?.focus();
    } else if (e.key === 'Enter') {
      e.preventDefault();
      if (first) pick(first);
    } else if (e.key === 'Escape' && query) {
      // Marked handled, so the dialog stays open: the first Escape only clears the search.
      e.preventDefault();
      setQuery('');
    }
  };

  return (
    <Modal
      open={open}
      onClose={close}
      title={t('sites.newProject')}
      guardChanges={false}
      className="max-w-4xl"
    >
      <div className="flex flex-col gap-2.5">
        <div className="flex flex-col gap-2 sm:flex-row sm:items-center">
        <SearchInput
          wrapperClassName="flex-1"
          ref={searchRef}
          autoFocus
          controlSize="default"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={onSearchKey}
          placeholder={t('sites.newPicker.searchPlaceholder')}
          aria-label={t('sites.newPicker.searchAria')}
          aria-describedby="new-project-picker-hint"
          autoComplete="off"
          spellCheck={false}
        />
        <SegmentedControl<GroupFilter>
          aria-label={t('sites.newPicker.groupFilter')}
          value={group}
          onChange={setGroup}
          options={[
            { value: 'all', label: t('sites.newPicker.all') },
            ...groupsPresent.map((g) => ({ value: g, label: groupLabel(g) })),
          ]}
        />
        </div>
        <p id="new-project-picker-hint" className="sr-only">
          {t('sites.newPicker.keyboardHint')}
        </p>
        {/* Announces the match count while typing (screen readers only). */}
        <p className="sr-only" role="status" aria-live="polite">
          {query ? t('sites.newPicker.resultCount', { count: ordered.length }) : ''}
        </p>
        <div ref={resultsRef} style={query || group !== 'all' ? { minHeight: fullHeight } : undefined}>
          {ordered.length === 0 ? (
            <Empty>{t('sites.newPicker.noMatch', { query: query.trim() })}</Empty>
          ) : (
            <ul ref={gridRef} onKeyDown={onGridKey} className="grid grid-cols-1 gap-2 sm:grid-cols-2 md:grid-cols-3">
              {ordered.map((choice) => {
                const target = !!(query || group !== 'all') && choice === first;
                return (
                  <li key={choice.id} className="flex">
                    <button
                      type="button"
                      data-picker-card=""
                      onClick={() => pick(choice)}
                      aria-describedby={`new-project-desc-${choice.id}`}
                      className={cn(
                        'group flex w-full items-start gap-3 rounded-lg border border-border bg-surface/40 px-3 py-2 text-start transition-colors',
                        'hover:border-foreground/20 hover:bg-surface focus-visible:border-ring focus-visible:outline-none focus-visible:ring-[3px] focus-visible:ring-ring/20',
                        // With a search or filter, Enter opens this one: show which.
                        target && 'border-primary/50 bg-primary/[0.06]',
                      )}
                    >
                      <span
                        aria-hidden
                        className="relative flex size-9 shrink-0 items-center justify-center rounded-md border border-border/60 bg-background/70 transition-colors group-hover:border-foreground/15"
                      >
                        <FrameworkLogo id={choice.logo} size={20} />
                        {choice.lang && (
                          <span className="absolute -bottom-2 -end-2 flex size-[22px] items-center justify-center rounded-md border border-border bg-popover text-foreground shadow-sm">
                            <FrameworkLogo id={choice.lang} size={17} />
                          </span>
                        )}
                      </span>
                      <span className="flex min-w-0 flex-1 flex-col gap-0.5">
                        <span className="flex min-w-0 items-center gap-1.5 text-sm font-medium text-foreground">
                          <span className="truncate">{choice.label}</span>
                          {choice.beta && <BetaBadge />}
                          {choice.isNew && <NewDot title={t('nav.newFeature')} />}
                        </span>
                        <span id={`new-project-desc-${choice.id}`} className="text-xs leading-snug text-text-muted">
                          {choice.desc}
                        </span>
                      </span>
                    </button>
                  </li>
                );
              })}
            </ul>
          )}
        </div>
        <div aria-hidden className="flex flex-wrap items-center gap-x-4 gap-y-1 border-t border-border pt-2.5 text-xs text-text-muted [&_kbd]:inline-flex [&_kbd]:h-4 [&_kbd]:min-w-[1.125rem] [&_kbd]:items-center [&_kbd]:justify-center [&_kbd]:rounded [&_kbd]:border [&_kbd]:border-border [&_kbd]:bg-background [&_kbd]:px-1 [&_kbd]:font-mono [&_kbd]:text-2xs [&_kbd]:text-text-secondary">
          <span className="inline-flex items-center gap-1.5">
            <span className="inline-flex gap-0.5">
              <kbd>↑</kbd>
              <kbd>↓</kbd>
              <kbd>←</kbd>
              <kbd>→</kbd>
            </span>
            {t('sites.newPicker.keyMove')}
          </span>
          <span className="inline-flex items-center gap-1.5">
            <kbd>↵</kbd>
            {t('sites.newPicker.keyOpen')}
          </span>
          <span className="inline-flex items-center gap-1.5">
            <kbd>esc</kbd>
            {t('sites.newPicker.keyClose')}
          </span>
        </div>
      </div>
    </Modal>
  );
}
