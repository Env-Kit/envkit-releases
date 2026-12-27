import { useTranslation } from 'react-i18next';
import { Button, Empty } from '@/components/ui/primitives';

/**
 * A first load that failed: says so (with the reason) and offers Retry, instead of a skeleton that
 * never ends or a wrong "nothing here". The shared `Empty` in its danger tone, for every page.
 */
export function LoadFailed({
  error,
  onRetry,
  align,
  className,
}: {
  /** The reason, already made readable (prettifyError). */
  error?: string | null;
  onRetry?: () => void;
  align?: 'center' | 'start';
  className?: string;
}) {
  const { t } = useTranslation();
  return (
    <Empty
      tone="danger"
      align={align}
      className={className}
      action={
        onRetry ? (
          <Button size="sm" onClick={onRetry}>
            {t('ux3.retry')}
          </Button>
        ) : undefined
      }
    >
      <p data-load-failed className="text-danger">
        {t('ux3.loadFailed')}
      </p>
      {error ? <p className="selectable break-words text-xs text-text-muted [overflow-wrap:anywhere]">{error}</p> : null}
    </Empty>
  );
}
