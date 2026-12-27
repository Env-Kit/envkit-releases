import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type CSSProperties } from 'react';
import { createPortal } from 'react-dom';
import { useTranslation } from 'react-i18next';
import { Icon } from '@/components/Icon';
import { SiteIcon } from '@/components/SiteIcon';
import { Input } from '@/components/ui/primitives';
import { MENU_ITEM, MENU_ITEM_ACTIVE, MENU_MAX_HEIGHT, MENU_SURFACE, MenuScrollHint, useScrollHint } from '@/components/ui/menu';
import { computeMenuPosition, type MenuPosition } from '@/lib/menu-position';
import { useOpenPopup } from '@/lib/open-popups';
import { projectPickerRows, SHARED_PROJECT, type ProjectPickerRow } from '@/lib/secrets';
import { useStore } from '@/lib/store';
import type { Site } from '@/lib/types';
import { cn } from '@/lib/utils';

/** The avatar box of a row: the Sites list's icon tile, one size down. */
const TILE = 'flex size-7 shrink-0 items-center justify-center rounded-md border border-border/60 bg-surface/50';

function RowAvatar({ row, site }: { row: ProjectPickerRow; site?: Site }) {
  if (site) {
    return (
      <span className={TILE}>
        <SiteIcon site={site} size={16} />
      </span>
    );
  }
  const icon = row.kind === 'shared' ? 'layers' : row.kind === 'custom' ? 'plus' : 'folder';
  return (
    <span className={cn(TILE, 'text-text-secondary')}>
      <Icon name={icon} size={14} aria-hidden />
    </span>
  );
}

/**
 * Secrets → Add secret / Import / Export → Project: a combobox over the sites and the projects
 * that already hold secrets. Each row shows the site's icon (favicon or framework logo, as on
 * Sites) and its domain; "Shared" is first. Typing filters by name or domain and keeps any typed
 * name (a project needn't be a site); empty means Shared. Arrow keys move, Enter picks the
 * highlighted row, Escape closes only the list (a parent dialog stays open).
 */
export function ProjectPicker({ value, projects, onChange }: { value: string; projects: string[]; onChange: (v: string) => void }) {
  const { t } = useTranslation();
  const { status } = useStore();
  const sites = useMemo(() => new Map((status?.sites ?? []).map((s) => [s.name, s])), [status?.sites]);
  const [open, setOpen] = useState(false);
  // False right after opening: the whole list shows with the saved value highlighted.
  const [filtering, setFiltering] = useState(false);
  const [active, setActive] = useState(-1);
  const wrapRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLUListElement>(null);
  const [pos, setPos] = useState<(MenuPosition & { width: number }) | null>(null);
  const baseId = useId();
  const listId = `${baseId}-list`;
  const optionId = (i: number) => `${baseId}-opt-${i}`;

  const rows = useMemo(
    () => projectPickerRows(projects, value, { sharedLabel: t('secrets.shared'), hostOf: (p) => sites.get(p)?.hostname, showAll: !filtering }),
    [projects, value, t, sites, filtering],
  );
  const currentSite = value ? sites.get(value) : undefined;

  const openList = () => {
    if (open) return;
    setFiltering(false);
    const all = projectPickerRows(projects, value, { sharedLabel: '', showAll: true });
    setActive(all.findIndex((r) => r.value === value.trim()));
    setOpen(true);
  };
  const choose = (row: ProjectPickerRow) => {
    onChange(row.value);
    setOpen(false);
    inputRef.current?.focus();
  };

  useLayoutEffect(() => {
    if (!open) {
      setPos(null);
      return;
    }
    const wrap = wrapRef.current;
    const list = listRef.current;
    if (!wrap || !list) return;
    const rect = wrap.getBoundingClientRect();
    const rtl = document.documentElement.dir === 'rtl';
    // computeMenuPosition aligns to the anchor's END edge; the list lines up with the START edge.
    const placed = computeMenuPosition({
      anchorRect: rect,
      menuSize: { width: rect.width, height: list.offsetHeight },
      viewport: { width: window.innerWidth, height: window.innerHeight },
      dir: rtl ? 'ltr' : 'rtl',
      gap: 4,
    });
    setPos({ ...placed, width: rect.width });
  }, [open, rows.length]);

  useOpenPopup(open);
  useEffect(() => {
    if (!open) return;
    const inside = (n: EventTarget | null) => !!n && (wrapRef.current?.contains(n as Node) || listRef.current?.contains(n as Node));
    const onDown = (e: MouseEvent) => {
      if (!inside(e.target)) setOpen(false);
    };
    // The list is fixed: a page scroll would leave it behind (its own scroll is fine).
    const onScroll = (e: Event) => {
      if (!listRef.current?.contains(e.target as Node)) setOpen(false);
    };
    const onResize = () => setOpen(false);
    document.addEventListener('mousedown', onDown);
    window.addEventListener('scroll', onScroll, true);
    window.addEventListener('resize', onResize);
    return () => {
      document.removeEventListener('mousedown', onDown);
      window.removeEventListener('scroll', onScroll, true);
      window.removeEventListener('resize', onResize);
    };
  }, [open]);

  useEffect(() => {
    if (open && active >= 0) document.getElementById(optionId(active))?.scrollIntoView({ block: 'nearest' });
    // eslint-disable-next-line react-hooks/exhaustive-deps -- optionId is derived from the stable baseId
  }, [open, active]);

  const moreBelow = useScrollHint(listRef, open && pos !== null);

  const onKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
    switch (e.key) {
      case 'ArrowDown':
      case 'ArrowUp': {
        e.preventDefault();
        if (!open) {
          openList();
          return;
        }
        const n = rows.length;
        if (n === 0) return;
        const step = e.key === 'ArrowDown' ? 1 : -1;
        setActive((i) => (i < 0 ? (step > 0 ? 0 : n - 1) : (i + step + n) % n));
        return;
      }
      case 'Enter': {
        if (!open) return;
        // Enter inside a dialog form would also submit it: only the list's own choice here.
        e.preventDefault();
        const row = rows[active];
        if (row) choose(row);
        else setOpen(false);
        return;
      }
      case 'Escape':
        if (!open) return;
        e.preventDefault();
        e.stopPropagation();
        setOpen(false);
        return;
      case 'Tab':
        setOpen(false);
        return;
    }
  };

  const style: CSSProperties = pos
    ? { top: pos.top, left: pos.left, width: pos.width, maxHeight: pos.maxHeight, zIndex: 'calc(var(--z-modal) + 1)' }
    : { top: 0, left: 0, visibility: 'hidden' };

  const label = (row: ProjectPickerRow) =>
    row.kind === 'shared' ? t('secrets.shared') : row.kind === 'custom' ? t('secrets.editor.projectUse', { name: row.value }) : row.value;
  const hint = (row: ProjectPickerRow) => (row.kind === 'shared' ? t('secrets.editor.projectSharedHint') : row.kind === 'project' ? sites.get(row.value)?.hostname : undefined);

  return (
    <div ref={wrapRef} className="relative">
      <span className="pointer-events-none absolute inset-y-0 start-2.5 flex items-center text-text-muted" aria-hidden>
        {currentSite ? <SiteIcon site={currentSite} size={16} /> : <Icon name={value.trim() === SHARED_PROJECT ? 'layers' : 'folder'} size={15} />}
      </span>
      <Input
        ref={inputRef}
        role="combobox"
        aria-autocomplete="list"
        aria-expanded={open}
        aria-controls={open ? listId : undefined}
        aria-activedescendant={open && active >= 0 && rows[active] ? optionId(active) : undefined}
        autoComplete="off"
        spellCheck={false}
        value={value}
        placeholder={t('secrets.editor.projectPlaceholder')}
        maxLength={200}
        className="pe-9 ps-9"
        onChange={(e) => {
          onChange(e.target.value);
          setFiltering(true);
          setActive(-1);
          setOpen(true);
        }}
        onClick={openList}
        onKeyDown={onKeyDown}
        onBlur={(e) => {
          if (!listRef.current?.contains(e.relatedTarget as Node | null)) setOpen(false);
        }}
      />
      <button
        type="button"
        tabIndex={-1}
        aria-hidden
        onMouseDown={(e) => {
          // Keep the focus in the field; the button only opens and closes the list.
          e.preventDefault();
          inputRef.current?.focus();
          if (open) setOpen(false);
          else openList();
        }}
        className="absolute inset-y-0 end-1 my-auto flex size-7 items-center justify-center rounded-md text-text-muted hover:text-foreground"
      >
        <Icon name="chevronDown" size={14} className={cn('transition-transform duration-200', open && 'rotate-180')} />
      </button>

      {open &&
        rows.length > 0 &&
        createPortal(
          <ul ref={listRef} id={listId} role="listbox" aria-label={t('secrets.editor.project')} style={style} className={cn(MENU_SURFACE, MENU_MAX_HEIGHT)}>
            {rows.map((row, i) => {
              const selected = row.kind !== 'custom' && row.value === value.trim();
              const site = row.kind === 'project' ? sites.get(row.value) : undefined;
              const sub = hint(row);
              return (
                <li key={`${row.kind}\u0000${row.value}`} role="none" className={cn(row.kind === 'custom' && i > 0 && 'mt-1 border-t border-border/70 pt-1')}>
                  <div
                    id={optionId(i)}
                    role="option"
                    aria-selected={selected}
                    data-value={row.value}
                    onMouseEnter={() => setActive(i)}
                    onMouseDown={(e) => e.preventDefault()}
                    onClick={() => choose(row)}
                    className={cn(MENU_ITEM, 'cursor-default', i === active && MENU_ITEM_ACTIVE)}
                  >
                    <RowAvatar row={row} site={site} />
                    <span className="flex min-w-0 flex-1 flex-col">
                      <span className={cn('truncate font-medium', selected ? 'text-foreground' : 'text-text-secondary', i === active && 'text-foreground')}>{label(row)}</span>
                      {sub && (
                        <span className={cn('max-w-full self-start truncate text-xs text-text-muted', row.kind === 'project' && 'font-mono')} dir={row.kind === 'project' ? 'ltr' : undefined}>
                          {sub}
                        </span>
                      )}
                    </span>
                    {selected && <Icon name="check" size={14} className="shrink-0 text-primary" aria-hidden />}
                  </div>
                </li>
              );
            })}
            <MenuScrollHint show={moreBelow} />
          </ul>,
          document.body,
        )}
    </div>
  );
}
