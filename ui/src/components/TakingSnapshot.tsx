import { useTranslation } from 'react-i18next';
import { ProgressBar } from '@/components/ui/primitives';

/** While a drop writes its copy, which can take minutes for a big database. */
export function TakingSnapshot() {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-1.5" role="status">
      <ProgressBar indeterminate />
      <p className="text-xs text-text-muted">{t('databases.snapshots.taking')}</p>
    </div>
  );
}
