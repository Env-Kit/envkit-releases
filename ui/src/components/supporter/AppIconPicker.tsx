import { useTranslation } from 'react-i18next';
import { Icon } from '@/components/Icon';
import { cn } from '@/lib/utils';
import { SUPPORTER_ICONS, type SupporterIconId } from '@/lib/supporter';
import defaultIcon from '../../../../assets/icon.png';
import gold from '../../../../assets/app-icons/gold-256.png';
import midnight from '../../../../assets/app-icons/midnight-256.png';
import mono from '../../../../assets/app-icons/mono-256.png';
import outline from '../../../../assets/app-icons/outline-256.png';

/** The real app icon art, shared with the panel's preview strip. */
export const APP_ICON_ART: Record<SupporterIconId, string> = { default: defaultIcon, gold, midnight, mono, outline };

/** The app icons as 64 px tiles with their real PNGs, names under. Locked: a preview only, a lock on each supporter icon. */
export function AppIconPicker({
  value,
  locked,
  onPick,
}: {
  value: SupporterIconId;
  locked: boolean;
  onPick?: (id: SupporterIconId) => void;
}) {
  const { t } = useTranslation();
  return (
    <div
      role={locked ? 'list' : 'radiogroup'}
      aria-label={t('supporter.iconsHeading')}
      className="grid grid-cols-[repeat(auto-fill,minmax(5.5rem,1fr))] gap-3"
    >
      {SUPPORTER_ICONS.map((id) => {
        const selected = value === id;
        const lockedTile = locked && id !== 'default';
        const body = (
          <>
            <span
              className={cn(
                'relative mx-auto flex size-16 items-center justify-center rounded-2xl transition-shadow',
                selected && 'ring-2 ring-primary ring-offset-2 ring-offset-background',
              )}
            >
              <img src={APP_ICON_ART[id]} alt="" className="size-16" draggable={false} />
              {lockedTile && (
                <span className="absolute -end-1 -top-1 flex size-5 items-center justify-center rounded-full border border-border bg-popover text-text-secondary">
                  <Icon name="lock" size={10} />
                </span>
              )}
            </span>
            <span
              className={cn(
                'mt-1.5 flex items-center justify-center gap-1 text-xs',
                selected ? 'font-medium text-foreground' : 'text-text-secondary',
              )}
            >
              {selected && !locked && <Icon name="check" size={12} />}
              {t(`supporter.icon.${id}`)}
              {lockedTile && <span className="sr-only">({t('supporter.locked')})</span>}
            </span>
          </>
        );
        if (locked) {
          return (
            <div key={id} role="listitem" data-supporter-icon-preview={id}>
              {body}
            </div>
          );
        }
        return (
          <button
            key={id}
            type="button"
            role="radio"
            aria-checked={selected}
            aria-label={t(`supporter.icon.${id}`)}
            data-supporter-icon-option={id}
            onClick={() => onPick?.(id)}
            className="rounded-lg p-0.5 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60 [&:hover>span:first-child]:opacity-90"
          >
            {body}
          </button>
        );
      })}
    </div>
  );
}
