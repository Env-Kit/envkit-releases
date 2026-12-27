import type { ReactNode } from 'react';
import { Icon } from '@/components/Icon';
import { PANEL_CLASS } from '@/components/ui/primitives';
import { cn } from '@/lib/utils';

/** A collapsible "advanced" block — the details people rarely need stay out of the way. */
export function Disclosure({ title, children }: { title: string; children: ReactNode }) {
  return (
    <details className={cn(PANEL_CLASS, 'group')}>
      <summary className="flex cursor-pointer list-none items-center gap-2 px-5 py-3.5 text-sm font-medium text-text-secondary transition-colors hover:text-foreground">
        <Icon name="chevronRight" size={14} className="transition-transform group-open:rotate-90 rtl:rotate-180 rtl:group-open:rotate-90" aria-hidden />
        {title}
      </summary>
      <div className="flex flex-col gap-5 border-t border-border/60 px-5 py-4">{children}</div>
    </details>
  );
}

