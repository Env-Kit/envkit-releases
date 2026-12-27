import type { ReactNode } from 'react';
import { cn } from '@/lib/utils';

/**
 * The one loading placeholder. A block in the Raised tone with a faint sweep
 * across it (`.m-shimmer`: transform only, compositor-cheap; frozen under reduced motion / Reduce visual
 * effects). Purely decorative — hidden from screen readers; the CONTAINER
 * communicates loading (`role="status"` + a translated aria-label, or
 * {@link SkeletonGroup}) so the state is announced once, not once per bar.
 *
 * Size it like the content it stands in for (same height as the text line or
 * row), so nothing jumps when the real content arrives.
 */
export function Skeleton({ className }: { className?: string }) {
  return <div aria-hidden className={cn('skeleton m-shimmer rounded-md bg-surface-raised', className)} />;
}

/**
 * A loading region: announces itself once and fades in after a short delay, so
 * a load that finishes in under ~120 ms never flashes placeholders at all.
 */
export function SkeletonGroup({
  label,
  className,
  children,
  ...rest
}: {
  /** Translated "Loading …" text for screen readers. */
  label: string;
  className?: string;
  children: ReactNode;
} & Record<`data-${string}`, string>) {
  return (
    <div role="status" aria-label={label} aria-busy="true" className={cn('skeleton-in', className)} {...rest}>
      {children}
    </div>
  );
}

/** Lines of text: the last one shorter, like a real paragraph. */
export function SkeletonText({ lines = 2, className }: { lines?: number; className?: string }) {
  return (
    <div aria-hidden className={cn('flex flex-col gap-2', className)}>
      {Array.from({ length: lines }, (_, i) => (
        <Skeleton key={i} className={cn('h-3', i === lines - 1 && lines > 1 ? 'w-3/5' : 'w-full')} />
      ))}
    </div>
  );
}
