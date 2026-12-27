import { useEffect, useId, useMemo, useRef, useState, type InputHTMLAttributes, type KeyboardEvent } from 'react';
import { createPortal } from 'react-dom';
import { Icon } from '@/components/Icon';
import { ListOption, useAnchoredList } from '@/components/ui/listbox';
import { MENU_MAX_HEIGHT, MENU_SURFACE, MenuScrollHint, useScrollHint } from '@/components/ui/menu';
import { Input, type ControlSize } from '@/components/ui/primitives';
import { filterSuggestions, stepSuggestion, type Suggestion } from '@/lib/combobox-model';
import { cn } from '@/lib/utils';

export type ComboboxOption = Suggestion;

/**
 * A text field with suggestions, in place of the native `<datalist>` (its popup is drawn by the
 * system and clashes with every theme). Anything can be typed; the list only offers. Opening it
 * with a click, the chevron or an arrow key shows every suggestion, typing narrows them.
 *
 * ARIA: the WAI-ARIA "editable combobox with list autocomplete": focus stays in the field, which
 * points at the list (`aria-controls`) and the highlighted row (`aria-activedescendant`). Arrows
 * move, Home / End go to the first / last row while one is highlighted (else they move the caret),
 * Enter takes the highlighted row, Escape closes only the list (a dialog behind it stays), Tab
 * closes it and moves on. The list is portaled, so a dialog can't clip it, and opens above the
 * field when there is no room below (`useAnchoredList`, shared with Dropdown).
 */
export function Combobox({
  value,
  onChange,
  options,
  className,
  listLabel,
  controlSize = 'default',
  dir,
  disabled,
  ...rest
}: Omit<InputHTMLAttributes<HTMLInputElement>, 'value' | 'onChange' | 'list' | 'role' | 'type'> & {
  value: string;
  onChange: (value: string) => void;
  options: readonly ComboboxOption[];
  /** The list's name when the field has no `aria-label` of its own (default: its `<label>`). */
  listLabel?: string;
  controlSize?: ControlSize;
  dir?: 'ltr' | 'rtl';
}) {
  const [open, setOpen] = useState(false);
  // False until the user types: a freshly opened list shows every suggestion, not only the ones
  // that match the value already there.
  const [filtering, setFiltering] = useState(false);
  const [active, setActive] = useState(-1);
  const wrapRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLUListElement>(null);
  const baseId = useId();
  const listId = `${baseId}-list`;
  const optionId = (i: number) => `${baseId}-opt-${i}`;

  const rows = useMemo(() => filterSuggestions(options, filtering ? value : ''), [options, filtering, value]);
  const shown = open && !disabled && rows.length > 0;
  const { style, placed } = useAnchoredList({
    open: shown,
    onClose: () => setOpen(false),
    anchorRef: wrapRef,
    listRef,
    count: rows.length,
    follow: true,
  });
  const moreBelow = useScrollHint(listRef, shown && placed);
  const labelText = shown ? (listLabel ?? rest['aria-label'] ?? inputRef.current?.labels?.[0]?.innerText?.trim()) : undefined;

  useEffect(() => {
    if (shown && active >= 0) document.getElementById(`${baseId}-opt-${active}`)?.scrollIntoView({ block: 'nearest' });
  }, [shown, active, baseId]);

  const openAll = () => {
    setFiltering(false);
    setActive(options.findIndex((o) => o.value === value));
    setOpen(true);
  };
  const choose = (o: ComboboxOption) => {
    if (o.value !== value) onChange(o.value);
    setOpen(false);
    inputRef.current?.focus();
  };

  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    rest.onKeyDown?.(e);
    // Enter and the arrows belong to an input method (Japanese, Chinese) while it composes.
    if (e.defaultPrevented || e.nativeEvent.isComposing) return;
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      if (options.length === 0) return;
      e.preventDefault();
      if (!shown) openAll();
      else setActive((i) => stepSuggestion(rows.length, i, e.key === 'ArrowDown' ? 1 : -1));
      return;
    }
    if (!shown) return;
    switch (e.key) {
      case 'Home':
      case 'End':
        if (active < 0 || e.shiftKey) return;
        e.preventDefault();
        setActive(e.key === 'Home' ? 0 : rows.length - 1);
        break;
      case 'ArrowLeft':
      case 'ArrowRight':
        setActive(-1);
        break;
      case 'Enter':
        // Takes the row, or closes the list; a second Enter submits the form.
        e.preventDefault();
        if (rows[active]) choose(rows[active]);
        else setOpen(false);
        break;
      case 'Escape':
        // Handled here, so a parent Modal's Escape doesn't see it.
        e.preventDefault();
        e.stopPropagation();
        setOpen(false);
        break;
      case 'Tab':
        setOpen(false);
        break;
    }
  };

  return (
    <div ref={wrapRef} dir={dir} className="relative w-full">
      <Input
        {...rest}
        ref={inputRef}
        disabled={disabled}
        controlSize={controlSize}
        role="combobox"
        aria-autocomplete="list"
        aria-haspopup="listbox"
        aria-expanded={shown}
        aria-controls={shown ? listId : undefined}
        aria-activedescendant={shown && rows[active] ? optionId(active) : undefined}
        autoComplete="off"
        value={value}
        className={cn(options.length > 0 && 'pe-9', className)}
        onChange={(e) => {
          onChange(e.target.value);
          setFiltering(true);
          setActive(-1);
          setOpen(true);
        }}
        onClick={(e) => {
          rest.onClick?.(e);
          if (!shown) openAll();
        }}
        onKeyDown={onKeyDown}
        onBlur={(e) => {
          rest.onBlur?.(e);
          setOpen(false);
        }}
      />
      {options.length > 0 && (
        // Mouse only: the field opens the same list from the keyboard, so this is neither a tab
        // stop nor part of the field's name.
        <button
          type="button"
          tabIndex={-1}
          aria-hidden
          disabled={disabled}
          onMouseDown={(e) => e.preventDefault()}
          onClick={(e) => {
            e.preventDefault();
            inputRef.current?.focus();
            if (shown) setOpen(false);
            else openAll();
          }}
          className="absolute inset-y-0 end-0 flex w-9 items-center justify-center rounded-e-md text-text-muted hover:text-foreground disabled:pointer-events-none disabled:opacity-40"
        >
          <Icon name="chevronDown" size={14} className={cn('transition-transform duration-200', shown && 'rotate-180')} />
        </button>
      )}
      {shown &&
        createPortal(
          <ul
            ref={listRef}
            id={listId}
            role="listbox"
            aria-label={labelText || undefined}
            dir={dir}
            style={style}
            // Dragging the list's scrollbar must not blur the field (that would close the list).
            onMouseDown={(e) => e.preventDefault()}
            className={cn(MENU_SURFACE, MENU_MAX_HEIGHT, 'min-w-[12rem]')}
          >
            {rows.map((o, i) => (
              <ListOption
                key={o.value}
                id={optionId(i)}
                value={o.value}
                label={o.label ?? o.value}
                hint={o.hint}
                selected={o.value === value}
                active={i === active}
                onActive={() => setActive(i)}
                onChoose={() => choose(o)}
              />
            ))}
            <MenuScrollHint show={moreBelow} />
          </ul>,
          document.body,
        )}
    </div>
  );
}
