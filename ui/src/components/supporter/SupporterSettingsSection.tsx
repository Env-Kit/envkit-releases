import { useTranslation } from 'react-i18next';
import { Button } from '@/components/ui/primitives';
import { Icon } from '@/components/Icon';
import { openSupporterPanel, useSupporter } from '@/lib/supporter';
import { envkit } from '@/lib/envkit';
import { useSupportConfig } from '@/lib/use-support';
import { KOFI_URL, SupporterPickers } from './SupporterPanel';

/**
 * Settings → General → Supporter extras, the same two states as the support dialog:
 * - supporter: the heart badge and "You're a supporter, thank you", the pickers, and a quiet
 *   "Support again on Ko-fi";
 * - not yet: one line, "Activate…" (opens the dialog with the Ko-fi email already open) and the
 *   tiles as a locked preview (a tile shows the theme larger, never applies it).
 */
export function SupporterSettingsSection() {
  const { t } = useTranslation();
  const s = useSupporter();
  const support = useSupportConfig();
  return (
    <section aria-label={t('supporter.settingsTitle')} className="space-y-3" data-supporter-settings>
      <h3 className="text-sm font-medium">{t('supporter.settingsTitle')}</h3>
      {s.unlocked ? (
        <>
          <div className="flex flex-wrap items-center justify-between gap-2">
            <p className="flex items-center gap-2 text-sm text-text-secondary" data-supporter-settings-status>
              <span aria-hidden className="flex size-6 items-center justify-center rounded-full bg-primary/12 text-primary">
                <Icon name="heart" size={12} />
              </span>
              {t('supporter.thanksTitle')}
            </p>
            <Button variant="link" className="text-xs" onClick={() => void envkit.shell.openExternal(support.url || KOFI_URL)} data-supporter-settings-again>
              {t('supporter.koFiAgain')}
              <Icon name="external" size={12} />
            </Button>
          </div>
          <SupporterPickers />
        </>
      ) : (
        <>
          <div className="flex flex-wrap items-center justify-between gap-2">
            <p className="text-sm text-text-secondary">{t('supporter.settingsLocked')}</p>
            <Button onClick={() => openSupporterPanel({ activate: true })} data-supporter-settings-activate>
              {t('supporter.settingsActivate')}
            </Button>
          </div>
          <SupporterPickers locked />
        </>
      )}
    </section>
  );
}
