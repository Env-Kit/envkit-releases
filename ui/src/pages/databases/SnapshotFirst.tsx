import { useEffect, useId } from 'react';
import { useTranslation } from 'react-i18next';
import { Checkbox, Hint, NewDot } from '@/components/ui/primitives';
import { recordFeatureSeen, useSeenFeature } from '@/lib/seen-feature';

const FEATURE = 'feat-databases-drop-snapshot';

/** MongoDB has no snapshots here, so there is no copy to offer before a drop. */
export const canSnapshot = (engine: string): boolean => engine === 'mysql' || engine === 'postgres';

/** "Take a snapshot first" in the dialogs that drop databases; ticked by the dialog each time it opens. */
export function SnapshotFirst({
  engine,
  checked,
  onChange,
  disabled,
}: {
  engine: string;
  checked: boolean;
  onChange: (on: boolean) => void;
  disabled?: boolean;
}) {
  const { t } = useTranslation();
  const { seen } = useSeenFeature(FEATURE);
  const hintId = useId();
  const offered = canSnapshot(engine);
  // The dot stays for the whole first look and is gone the next time a drop dialog opens.
  useEffect(() => {
    if (offered) return () => recordFeatureSeen(FEATURE);
  }, [offered]);

  if (!offered) return <Hint className="text-xs">{t('databases.dropSnapshot.mongo')}</Hint>;
  return (
    <div className="flex flex-col gap-1">
      <div className="flex items-center gap-2">
        <label className="flex items-center gap-2 text-sm text-foreground">
          <Checkbox
            checked={checked}
            disabled={disabled}
            onChange={(e) => onChange(e.target.checked)}
            aria-describedby={hintId}
          />
          {t('databases.dropSnapshot.first')}
        </label>
        {!seen && <NewDot title={t('nav.newFeature')} />}
      </div>
      <p id={hintId} className="ps-6 text-xs text-text-muted">
        {t('databases.dropSnapshot.hint')}
      </p>
    </div>
  );
}
