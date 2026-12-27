import { useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { useTranslation } from 'react-i18next';
import { Icon, type IconName } from '@/components/Icon';
import { cn } from '@/lib/utils';
import { CONTROL_SIZES, type ControlSize } from '@/components/ui/primitives';
import {
  MENU_GROUP_LABEL,
  MENU_MAX_HEIGHT,
  MENU_SURFACE,
  MenuScrollHint,
  useScrollHint,
} from '@/components/ui/menu';
import { HINT_LIST_WIDTH, ListOption, useAnchoredList } from '@/components/ui/listbox';
import { edgeEnabled, groupRuns, isTypeAheadKey, stepEnabled, typeAheadIndex } from '@/lib/dropdown-model';

/** A pause this long starts a new type-ahead word (what Chromium's <select> uses). */
const TYPE_AHEAD_RESET_MS = 700;

export interface DropdownOption<T extends string = string> {
  value: T;
  label: string;
  /** Optional secondary line (e.g. a path or hint) shown under the label. */
  hint?: string;
  /** Shown but not choosable (the native `<option disabled>`). */
  disabled?: boolean;
  /** Consecutive options with the same group sit under one heading (the native `<optgroup>`). */
  group?: string;
  /** A leading icon (the title-bar Theme picker). */
  icon?: IconName;
  /** Text direction of this one option (a language named in its own script). */
  dir?: 'ltr' | 'rtl';
}

/**
 * A compact trigger instead of the form-field box (the title-bar Theme / Language pickers): its
 * own classes and content; the list, keyboard and ARIA stay the Dropdown's.
 */
export interface DropdownTrigger {
  className: string;
  content: ReactNode;
  title?: string;
}

/**
 * The one picker of the app (every former native `<select>` uses it). A styled trigger
 * that opens a popover list matching the theme (the native popup is OS-rendered and clashes).
 *
 * ARIA: the WAI-ARIA "select-only combobox" — focus stays on the trigger (`role=combobox`),
 * which points at the open list (`aria-controls`) and its active option
 * (`aria-activedescendant`). Keyboard: Enter/Space/ArrowDown/ArrowUp open; arrows, Home/End
 * move (skipping disabled options); Enter/Space choose; Escape closes only the list (a parent
 * Modal stays open); Tab closes it and moves on; typing letters jumps like a native select
 * (open or closed). Clicking a wrapping `<label>` / `Field` opens it, and `id` takes a
 * `<label htmlFor>`.
 *
 * The list is portaled to <body> at a fixed position so an `overflow-hidden` ancestor (a
 * section card, a modal body, an ActionBar) can't clip it, lines up with the trigger's START
 * edge (RTL-aware), and opens above the trigger when there isn't room below (#150, same rule
 * as OverflowMenu/#135). Every option carries `data-value`, and the trigger `data-value` of
 * the current value, for the UI runner's `select` verb.
 */
export function Dropdown<T extends string = string>({
  value,
  options,
  onChange,
  className,
  placeholder,
  disabled = false,
  ariaLabel,
  controlSize = 'default',
  id,
  dir,
  bare = false,
  trigger,
  align = 'start',
  listLabel,
}: {
  value: T;
  options: DropdownOption<T>[];
  onChange: (value: T) => void;
  className?: string;
  /** Trigger text while no option has `value` (default: "Select…"). */
  placeholder?: string;
  disabled?: boolean;
  ariaLabel?: string;
  /** `sm` lines up with `Button size="sm"` in a toolbar row. */
  controlSize?: ControlSize;
  /** The trigger's id, for a `<label htmlFor>`. */
  id?: string;
  /** Text direction of the trigger and the list (e.g. `ltr` for IP addresses or paths). */
  dir?: 'ltr' | 'rtl';
  /** No border, fill or rounding of its own: one half of a joined control whose wrapper draws them. */
  bare?: boolean;
  /** Replaces the field-style trigger (see {@link DropdownTrigger}). */
  trigger?: DropdownTrigger;
  /** Which trigger edge the list lines up with (logical, RTL-aware). */
  align?: 'start' | 'end';
  /** The list's name when it differs from the trigger's `ariaLabel` (e.g. "Theme" vs "Theme: Dark"). */
  listLabel?: string;
}) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const [activeIdx, setActiveIdx] = useState(0);
  const ref = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const listRef = useRef<HTMLUListElement>(null);
  const typed = useRef<{ buffer: string; at: number }>({ buffer: '', at: 0 });
  const baseId = useId();
  const listId = `${baseId}-list`;
  const optionId = (i: number) => `${baseId}-opt-${i}`;
  const current = options.find((o) => o.value === value);
  const currentIdx = options.findIndex((o) => o.value === value);
  // The list's name when the trigger is named by a <label> (a Field) rather than `ariaLabel`.
  const [labelText, setLabelText] = useState<string | undefined>(undefined);

  const { style, placed } = useAnchoredList({
    open,
    onClose: () => setOpen(false),
    anchorRef: ref,
    listRef,
    count: options.length,
    align,
    minWidth: options.some((o) => o.hint) ? HINT_LIST_WIDTH : undefined,
  });
  useLayoutEffect(() => {
    if (open) setLabelText(triggerRef.current?.labels?.[0]?.innerText?.trim() || undefined);
  }, [open]);

  const moreBelow = useScrollHint(listRef, open && placed);

  // Keep the active option in view while the keyboard moves through a long list.
  useEffect(() => {
    if (!open) return;
    document.getElementById(`${baseId}-opt-${activeIdx}`)?.scrollIntoView({ block: 'nearest' });
  }, [open, activeIdx, baseId]);

  const openAt = (idx: number) => {
    setActiveIdx(idx >= 0 ? idx : Math.max(0, edgeEnabled(options)));
    setOpen(true);
  };
  const choose = (i: number) => {
    const o = options[i];
    if (!o || o.disabled) return;
    if (o.value !== value) onChange(o.value);
    setOpen(false);
  };

  const typeAhead = (key: string) => {
    const now = Date.now();
    const buf = now - typed.current.at > TYPE_AHEAD_RESET_MS ? key : typed.current.buffer + key;
    typed.current = { buffer: buf, at: now };
    const from = open ? activeIdx : currentIdx;
    const hit = typeAheadIndex(options, buf, from);
    if (hit < 0) return;
    if (open) setActiveIdx(hit);
    else openAt(hit);
  };

  const onKeyDown = (e: React.KeyboardEvent) => {
    if (disabled) return;
    const typing = typed.current.buffer !== '' && Date.now() - typed.current.at <= TYPE_AHEAD_RESET_MS;
    if (isTypeAheadKey(e, typing)) {
      e.preventDefault();
      typeAhead(e.key);
      return;
    }
    if (!open) {
      if (e.key === 'Enter' || e.key === ' ' || e.key === 'ArrowDown' || e.key === 'ArrowUp') {
        e.preventDefault();
        openAt(currentIdx);
      }
      return;
    }
    switch (e.key) {
      case 'Escape':
        // Close only the list: React handles this at the root before the event
        // reaches a parent Modal's window listener, so stopping it here (and
        // marking it handled) keeps the dialog open.
        e.preventDefault();
        e.stopPropagation();
        setOpen(false);
        break;
      case 'Tab':
        // Close and let the Tab move focus as usual (a Modal's trap still applies).
        setOpen(false);
        break;
      case 'ArrowDown':
        e.preventDefault();
        setActiveIdx((i) => stepEnabled(options, i, 1));
        break;
      case 'ArrowUp':
        e.preventDefault();
        setActiveIdx((i) => stepEnabled(options, i, -1));
        break;
      case 'Home':
      case 'PageUp':
        e.preventDefault();
        setActiveIdx((i) => {
          const first = edgeEnabled(options);
          return first >= 0 ? first : i;
        });
        break;
      case 'End':
      case 'PageDown':
        e.preventDefault();
        setActiveIdx((i) => {
          const last = edgeEnabled(options, true);
          return last >= 0 ? last : i;
        });
        break;
      case 'Enter':
      case ' ':
        e.preventDefault();
        choose(activeIdx);
        break;
    }
  };

  const renderOption = (o: DropdownOption<T>, i: number) => (
    <ListOption
      key={`${o.group ?? ''}\u0000${o.value}`}
      id={optionId(i)}
      value={o.value}
      label={o.label}
      hint={o.hint}
      icon={o.icon}
      dir={o.dir}
      disabled={o.disabled}
      selected={o.value === value}
      active={i === activeIdx}
      onActive={() => setActiveIdx(i)}
      onChoose={() => choose(i)}
    />
  );

  return (
    <div ref={ref} className={cn('relative', className)}>
      <button
        ref={triggerRef}
        id={id}
        type="button"
        role="combobox"
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={open ? listId : undefined}
        aria-activedescendant={open && options[activeIdx] ? optionId(activeIdx) : undefined}
        aria-label={ariaLabel}
        title={trigger?.title}
        data-value={value}
        dir={dir}
        disabled={disabled}
        onClick={() => {
          if (disabled) return;
          if (open) setOpen(false);
          else openAt(currentIdx);
        }}
        onKeyDown={onKeyDown}
        className={trigger ? trigger.className : cn(
          'flex w-full items-center justify-between gap-2 text-start text-foreground',
          // Framed trigger: the `.field` edge + seamless focus ring (globals.css), 2px ring at 60 % as before.
          bare
            ? 'bg-transparent px-2 text-xs transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/60'
            : 'field field-ring rounded-md bg-background/60 hover:[--field-edge:var(--border)]',
          CONTROL_SIZES[controlSize],
          bare && 'px-2 text-xs',
          'disabled:cursor-not-allowed disabled:opacity-50',
        )}
      >
        {trigger ? (
          trigger.content
        ) : (
          <>
            <span className={cn('truncate', !current && 'text-text-muted')}>
              {current?.label ?? placeholder ?? t('common.selectPlaceholder')}
            </span>
            <Icon
              name="chevronDown"
              size={14}
              className={cn('shrink-0 text-text-muted transition-transform duration-200', open && 'rotate-180')}
            />
          </>
        )}
      </button>

      {open &&
        createPortal(
          <ul
            ref={listRef}
            id={listId}
            role="listbox"
            aria-label={listLabel ?? ariaLabel ?? labelText}
            dir={dir}
            style={style}
            className={cn(MENU_SURFACE, MENU_MAX_HEIGHT, 'min-w-[12rem]')}
          >
            {groupRuns(options).map((run, r) =>
              run.group === undefined ? (
                run.items.map(({ item, index }) => renderOption(item, index))
              ) : (
                <li key={`g${r}`} role="none">
                  <div role="group" aria-labelledby={`${baseId}-g${r}`}>
                    <div
                      id={`${baseId}-g${r}`}
                      role="presentation"
                      className={MENU_GROUP_LABEL}
                    >
                      {run.group}
                    </div>
                    <ul role="none">{run.items.map(({ item, index }) => renderOption(item, index))}</ul>
                  </div>
                </li>
              ),
            )}
            <MenuScrollHint show={moreBelow} />
          </ul>,
          document.body,
        )}
    </div>
  );
}
