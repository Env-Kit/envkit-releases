import { useRef, type KeyboardEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { Icon } from '@/components/Icon';
import { SECRET_TYPE_ICON, SECRET_TYPES } from '@/lib/secrets';
import { cn } from '@/lib/utils';
import type { SecretType } from '@shared/secrets';

/**
 * Secrets → Add / Edit secret → Type: four tiles, each an icon in the project picker's tile box
 * plus its label. A radio group (arrow keys move and select, Home/End, RTL-aware). The selected
 * tile is the one place mint shows: its ring and icon (the Signal Rule: current selection).
 */
export function SecretTypePicker({ value, onChange, label }: { value: SecretType; onChange: (v: SecretType) => void; label: string }) {
  const { t } = useTranslation();
  const ref = useRef<HTMLDivElement>(null);
  const pick = (i: number) => {
    const n = SECRET_TYPES.length;
    const next = ((i % n) + n) % n;
    ref.current?.querySelectorAll<HTMLButtonElement>('[role="radio"]')[next]?.focus();
    onChange(SECRET_TYPES[next]);
  };
  const onKeyDown = (e: KeyboardEvent<HTMLButtonElement>, i: number) => {
    const rtl = document.documentElement.dir === 'rtl';
    if (e.key === (rtl ? 'ArrowLeft' : 'ArrowRight') || e.key === 'ArrowDown') pick(i + 1);
    else if (e.key === (rtl ? 'ArrowRight' : 'ArrowLeft') || e.key === 'ArrowUp') pick(i - 1);
    else if (e.key === 'Home') pick(0);
    else if (e.key === 'End') pick(SECRET_TYPES.length - 1);
    else return;
    e.preventDefault();
  };
  return (
    <div ref={ref} role="radiogroup" aria-label={label} className="grid grid-cols-4 gap-2">
      {SECRET_TYPES.map((type, i) => {
        const selected = type === value;
        const name = t(`secrets.types.${type}`);
        return (
          <button
            key={type}
            type="button"
            role="radio"
            aria-checked={selected}
            tabIndex={selected ? 0 : -1}
            data-type={type}
            title={name}
            onClick={() => onChange(type)}
            onKeyDown={(e) => onKeyDown(e, i)}
            className={cn(
              'flex min-w-0 cursor-pointer flex-col items-center gap-1.5 rounded-lg px-1 pb-2 pt-2.5 text-xs font-medium ring-1 ring-inset transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60',
              selected
                ? 'bg-surface text-foreground shadow-sm ring-primary/70'
                : 'text-text-secondary ring-border hover:bg-surface/60 hover:text-foreground',
            )}
          >
            <span
              aria-hidden
              className={cn(
                'flex size-7 shrink-0 items-center justify-center rounded-md border bg-surface/50 transition-colors',
                selected ? 'border-primary/40 text-primary' : 'border-border/60',
              )}
            >
              <Icon name={SECRET_TYPE_ICON[type]} size={15} />
            </span>
            <span className="max-w-full text-center leading-tight [overflow-wrap:anywhere]">{name}</span>
          </button>
        );
      })}
    </div>
  );
}
