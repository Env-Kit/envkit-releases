import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button } from '@/components/ui/primitives';
import { Icon } from '@/components/Icon';
import { envkit } from '@/lib/envkit';
import { canDownloadLatest as canWith, openLatestDownload as openWith } from '@/lib/latest-download';

/** Whether this shell can find and open the newest release without the engine (the new app). */
export const canDownloadLatest = (): boolean => canWith(envkit);

/** Open the newest installer for this OS (the releases page when that fails). */
export const openLatestDownload = (): Promise<void> => openWith(envkit);

/** "Download the latest version": the way out when the engine is not connected. */
export function DownloadLatestButton({ variant = 'primary' }: { variant?: 'primary' | 'outline' }) {
  const { t } = useTranslation();
  const [busy, setBusy] = useState(false);
  if (!canDownloadLatest()) return null;
  return (
    <Button
      size="sm"
      variant={variant}
      busy={busy}
      disabled={busy}
      onClick={() => {
        setBusy(true);
        void openLatestDownload().finally(() => setBusy(false));
      }}
    >
      <Icon name="download" size={14} />
      {t('update.downloadLatest')}
    </Button>
  );
}
