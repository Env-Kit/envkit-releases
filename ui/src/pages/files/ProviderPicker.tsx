import { useRef, type KeyboardEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { Icon } from '@/components/Icon';
import { ServiceLogo } from '@/components/ServiceLogo';
import { radioKeyTarget } from '@/components/ui/form';
import { cn } from '@/lib/utils';
import { S3_PRESETS, type S3Preset } from './s3-presets';

/**
 * Files → S3 connection → Provider: a tile per provider with its own mark (assets/service-logos/
 * SOURCES.md), "Other S3-compatible" last with a neutral icon. A radio group:
 * arrow keys, Home and End move and select, one tab stop. `autoFocus`: a new connection opens here.
 */
export function ProviderPicker({ value, onChange, autoFocus = false }: { value: S3Preset; onChange: (v: S3Preset) => void; autoFocus?: boolean }) {
  const { t } = useTranslation();
  const ref = useRef<HTMLDivElement>(null);
  const onKeyDown = (e: KeyboardEvent, i: number) => {
    const next = radioKeyTarget(e.key, i, S3_PRESETS.length, document.documentElement.dir === 'rtl');
    if (next === null) return;
    e.preventDefault();
    ref.current?.querySelectorAll<HTMLElement>('[role="radio"]')[next]?.focus();
    onChange(S3_PRESETS[next].id);
  };
  return (
    <div ref={ref} role="radiogroup" aria-label={t('files.store.s3.provider')} className="grid grid-cols-4 gap-2">
      {S3_PRESETS.map((p, i) => {
        const selected = p.id === value;
        return (
          <button
            key={p.id}
            type="button"
            role="radio"
            aria-checked={selected}
            tabIndex={selected ? 0 : -1}
            autoFocus={autoFocus && selected}
            data-value={p.id}
            onClick={() => onChange(p.id)}
            onKeyDown={(e) => onKeyDown(e, i)}
            className={cn(
              'relative flex min-w-0 cursor-pointer flex-col items-center gap-2 rounded-lg px-1.5 pb-2.5 pt-3.5 text-xs font-medium ring-1 ring-inset transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring',
              selected ? 'bg-surface text-foreground ring-primary/70' : 'text-text-secondary ring-border hover:bg-foreground/[0.03] hover:text-foreground',
            )}
          >
            {/* The name is right there: the mark itself is decoration for a screen reader. */}
            <span aria-hidden className="flex size-7 shrink-0 items-center justify-center">
              {p.logo ? <ServiceLogo id={p.logo} size={28} /> : <Icon name="box" size={22} />}
            </span>
            <span className="flex min-h-[2lh] max-w-full items-center text-center leading-tight">{p.label || t('files.store.s3.other')}</span>
            {/* The choice is a check as well as a colour. */}
            {selected && <Icon name="check" size={14} aria-hidden className="absolute end-1.5 top-1.5 shrink-0 text-primary" />}
          </button>
        );
      })}
    </div>
  );
}
