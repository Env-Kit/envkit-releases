import { useTranslation } from 'react-i18next';
import { Skeleton as Bone } from '@/components/ui/Skeleton';
import { PANEL_CLASS } from '@/components/ui/primitives';
import { cn } from '@/lib/utils';

/** Placeholder while Setup MCP probes load (matches panel layout). */
export function SetupSkeleton() {
  const { t } = useTranslation();
  return (
    <div
      role="status"
      className="skeleton-in flex flex-col gap-4"
      aria-busy="true"
      aria-label={t('common.loading')}
    >
      <div className={cn(PANEL_CLASS, 'flex flex-col gap-3 p-4')}>
        <Bone className="h-5 w-28" />
        <Bone className="h-4 w-full max-w-lg" />
        <Bone className="h-4 w-3/4 max-w-md" />
        <div className="mt-1 flex items-center gap-3">
          <Bone className="h-6 w-11 shrink-0 rounded-full" />
          <Bone className="h-4 w-36" />
        </div>
        <Bone className="h-3 w-full max-w-sm" />
        <div className="mt-2 flex flex-wrap gap-2">
          <Bone className="h-8 w-28 rounded-lg" />
          <Bone className="h-8 w-32 rounded-lg" />
          <Bone className="h-8 w-24 rounded-lg" />
        </div>
        <Bone className="h-3 w-2/3 max-w-xs" />
      </div>

      <div className={cn(PANEL_CLASS, 'flex flex-col gap-3 p-4')}>
        <Bone className="h-5 w-36" />
        <Bone className="h-4 w-full max-w-md" />
        <Bone className="h-3 w-24" />
        <Bone className="h-20 w-full rounded-lg" />
        <Bone className="h-8 w-28 rounded-lg" />
        <Bone className="h-3 w-32" />
        <Bone className="h-28 w-full rounded-lg" />
        <Bone className="h-8 w-28 rounded-lg" />
      </div>
    </div>
  );
}
