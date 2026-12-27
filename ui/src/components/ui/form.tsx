import { useId, useRef, type KeyboardEvent, type ReactNode } from 'react';
import { Icon } from '@/components/Icon';
import { cn } from '@/lib/utils';

/*
 * The parts of a long dialog form (Files → a new connection, Servers → a session): titled groups,
 * a few choices laid open instead of hidden in a dropdown, the rarely needed options folded away,
 * and the buttons always in sight.
 */

/** A titled group of fields. Space and the heading separate groups, never a card in the dialog. */
export function FormSection({ title, children }: { title: string; children: ReactNode }) {
  const id = useId();
  return (
    <div role="group" aria-labelledby={id} className="flex flex-col gap-3">
      <h4 id={id} className="m-0 text-sm font-semibold text-foreground">
        {title}
      </h4>
      {children}
    </div>
  );
}

/** Where an arrow, Home or End key moves in a radio group of `count` (null: not such a key). */
export function radioKeyTarget(key: string, index: number, count: number, rtl: boolean): number | null {
  const wrap = (i: number) => (i + count) % count;
  if (key === 'ArrowDown' || key === (rtl ? 'ArrowLeft' : 'ArrowRight')) return wrap(index + 1);
  if (key === 'ArrowUp' || key === (rtl ? 'ArrowRight' : 'ArrowLeft')) return wrap(index - 1);
  if (key === 'Home') return 0;
  if (key === 'End') return count - 1;
  return null;
}

export interface Choice<T extends string> {
  value: T;
  label: string;
  hint?: string;
}

/**
 * Two to four choices, each a row with a radio mark and a line that says what it means. Arrow
 * keys, Home and End move and select; one tab stop. Mint is on the chosen row's mark only.
 */
export function ChoiceList<T extends string>({ label, value, options, onChange }: { label: string; value: T; options: Choice<T>[]; onChange: (v: T) => void }) {
  const ref = useRef<HTMLDivElement>(null);
  const baseId = useId();
  const onKeyDown = (e: KeyboardEvent, i: number) => {
    const next = radioKeyTarget(e.key, i, options.length, document.documentElement.dir === 'rtl');
    if (next === null) return;
    e.preventDefault();
    ref.current?.querySelectorAll<HTMLElement>('[role="radio"]')[next]?.focus();
    onChange(options[next].value);
  };
  return (
    <div ref={ref} role="radiogroup" aria-label={label} className="flex flex-col divide-y divide-border overflow-hidden rounded-lg border border-border">
      {options.map((o, i) => {
        const selected = o.value === value;
        const hintId = `${baseId}-${o.value}`;
        return (
          <button
            key={o.value}
            type="button"
            role="radio"
            aria-checked={selected}
            aria-label={o.label}
            aria-describedby={o.hint ? hintId : undefined}
            tabIndex={selected ? 0 : -1}
            data-value={o.value}
            onClick={() => onChange(o.value)}
            onKeyDown={(e) => onKeyDown(e, i)}
            className={cn(
              'flex w-full cursor-pointer items-start gap-3 px-3 py-2.5 text-start transition-colors first:rounded-t-lg last:rounded-b-lg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/60',
              selected ? 'bg-foreground/[0.04]' : 'hover:bg-foreground/[0.03]',
            )}
          >
            <span
              aria-hidden
              className={cn('mt-0.5 flex size-4 shrink-0 items-center justify-center rounded-full border transition-colors', selected ? 'border-primary' : 'border-text-muted/60')}
            >
              <span className={cn('size-2 rounded-full bg-primary transition-opacity', selected ? 'opacity-100' : 'opacity-0')} />
            </span>
            <span className="flex min-w-0 flex-col gap-0.5">
              <span className="text-sm font-medium text-foreground">{o.label}</span>
              {o.hint && (
                <span id={hintId} className="text-xs text-text-muted">
                  {o.hint}
                </span>
              )}
            </span>
          </button>
        );
      })}
    </div>
  );
}

/** Options most people never need, folded away. `open`: start open (one of them isn't the default). */
export function FormAdvanced({ title, open = false, children }: { title: string; open?: boolean; children: ReactNode }) {
  // Only how it starts: after that the user's own click decides.
  const start = useRef(open).current;
  return (
    <details open={start || undefined} className="group">
      <summary className="-ms-1 flex w-fit cursor-pointer list-none items-center gap-1.5 rounded-md px-1 py-0.5 text-sm font-semibold text-text-secondary transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60 [&::-webkit-details-marker]:hidden">
        <Icon name="chevronRight" size={14} className="transition-transform duration-200 group-open:rotate-90 rtl:rotate-180 rtl:group-open:rotate-90" aria-hidden />
        {title}
      </summary>
      <div className="flex flex-col gap-3 pt-3">{children}</div>
    </details>
  );
}

/**
 * The buttons at the foot of a side dialog's form, in sight while the form scrolls under them, with
 * what went wrong right above. Cancels the Modal body's padding, so it spans the dialog.
 */
export function FormFooter({ error, children }: { error?: string | null; children: ReactNode }) {
  return (
    <div className="sticky -bottom-6 -mx-6 -mb-6 mt-auto flex flex-col gap-3 border-t border-border bg-popover px-6 py-4">
      {error && (
        <p role="alert" className="m-0 text-sm text-danger">
          {error}
        </p>
      )}
      <div className="flex flex-wrap justify-end gap-2">{children}</div>
    </div>
  );
}
