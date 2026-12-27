import { useTranslation } from 'react-i18next';
import { Icon } from '@/components/Icon';
import { Button, StatusPill } from '@/components/ui/primitives';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { useStore } from '@/lib/store';

/** Picks another project folder for a site and saves it; the engine's reason is shown when it refuses that one too. */
export function useChangeSiteFolder(siteName: string, root: string, onChanged?: () => void | Promise<void>): () => void {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const { refresh } = useStore();
  return () =>
    void envkit.dialog.pickDirectory(root).then((dir) => {
      if (!dir) return;
      void runAction({
        key: `site-root-${siteName}`,
        label: t('siteDetail.changeProjectFolder'),
        successMessage: t('siteDetail.projectFolderSaved'),
        run: async () => {
          await envkit.sitesActions.setRoot(siteName, dir);
          await refresh();
          await onChanged?.();
        },
      });
    });
}

/** The two ways out of a refused folder (`not_ready === 'refused'`): another folder, or no site. */
export function SiteRefusedActions({ siteName, root, onChanged, onRemove }: { siteName: string; root: string; onChanged?: () => void | Promise<void>; onRemove: () => void }) {
  const { t } = useTranslation();
  const { isBusy } = useAction();
  const changeFolder = useChangeSiteFolder(siteName, root, onChanged);
  return (
    <>
      <Button size="sm" busy={isBusy(`site-root-${siteName}`)} onClick={changeFolder}>
        <Icon name="folder" size={14} />
        <span>{t('sites.refused.changeFolder')}</span>
      </Button>
      <Button size="sm" variant="ghost" onClick={onRemove}>
        {t('common.remove')}
      </Button>
    </>
  );
}

/** The Sites card's row for it, where a sleeping site has Wake. `why` is the engine's own sentence. */
export function SiteRefusedControls({ siteName, root, why, onRemove }: { siteName: string; root: string; why?: string; onRemove: () => void }) {
  const { t } = useTranslation();
  return (
    <div className="flex min-w-0 flex-col items-start gap-1.5">
      <StatusPill state="error" className="max-w-full">
        <span className="truncate">{t('sites.refused.status')}</span>
      </StatusPill>
      {why && (
        <p className="text-xs text-text-secondary [overflow-wrap:anywhere]">
          <bdi>{why}</bdi>
        </p>
      )}
      <div className="flex flex-wrap items-center gap-2">
        <SiteRefusedActions siteName={siteName} root={root} onRemove={onRemove} />
      </div>
    </div>
  );
}
