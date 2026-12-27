import type { ReactNode } from 'react';
import { CopyButton } from '@/components/ui/CopyButton';
import { PATH_SLOT, withIsolatedPath } from '@/lib/isolated-path';
import { cn } from '@/lib/utils';

/**
 * "Type <name> to confirm" with a name that can be selected, and a button that copies it (text in
 * the window is not selectable by default). Keep it outside a `<label>`: a click in one moves the
 * focus to the input and drops the selection. Point the input here with `aria-labelledby={id}`.
 */
export function NameToType({ id, name, text, className }: { id: string; name: string; text: (slot: string) => string; className?: string }): ReactNode {
  return (
    <div className={cn('flex items-center gap-1', className)}>
      <span id={id} className="min-w-0">
        {withIsolatedPath(text(PATH_SLOT), name)}
      </span>
      <CopyButton value={name} iconSize={13} />
    </div>
  );
}
