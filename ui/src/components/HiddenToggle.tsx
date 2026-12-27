import { useTranslation } from 'react-i18next';
import { Icon } from '@/components/Icon';
import { Button } from '@/components/ui/primitives';

/**
 * "Hidden (N)" next to a page's filters (Sites, Services): shows the hidden items in
 * place, dimmed, so they can be unhidden. Rendered only while something is hidden.
 */
export function HiddenToggle({
  count,
  on,
  onChange,
  className,
}: {
  count: number;
  on: boolean;
  onChange: (on: boolean) => void;
  className?: string;
}) {
  const { t } = useTranslation();
  if (count <= 0) return null;
  return (
    <Button
      size="sm"
      variant={on ? 'outline' : 'ghost'}
      aria-pressed={on}
      title={on ? t('hidden.hideAgainHint') : t('hidden.showHint')}
      onClick={() => onChange(!on)}
      className={className}
    >
      <Icon name={on ? 'eye' : 'eyeOff'} size={14} aria-hidden="true" />
      {t('hidden.toggle', { count })}
    </Button>
  );
}
