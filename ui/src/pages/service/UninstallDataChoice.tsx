import { useState } from 'react';
import { useTranslation } from 'react-i18next';

import { Callout, Checkbox, NewDot } from '@/components/ui/primitives';
import { useSeenFeature } from '@/lib/seen-feature';
import type { UninstallDataCase } from '@/lib/uninstall-plan';

/** Seen-feature id of "Also delete its data" in the Uninstall confirm. */
export const UNINSTALL_DELETE_DATA_FEATURE_ID = 'feat-service-uninstall-delete-data';

const PATH = 'block break-all rounded bg-foreground/5 px-2 py-1 font-mono text-xs';

/**
 * The body of the Uninstall confirm for one version: what happens to its data. KEEP is the
 * default (moved aside into the service folder); "Also delete its data" is opt-in, only when the
 * version's own data folder holds something, with the warning and the exact folder.
 */
export function UninstallDataChoice({
  name,
  dataCase,
  onDeleteChange,
}: {
  name: string;
  dataCase: UninstallDataCase;
  onDeleteChange: (on: boolean) => void;
}) {
  const { t } = useTranslation();
  const [del, setDel] = useState(false);
  const seen = useSeenFeature(UNINSTALL_DELETE_DATA_FEATURE_ID);
  const outside = dataCase.kind !== 'none' && dataCase.outside && (
    <span className="block space-y-1">
      <span className="block text-xs">{t('uninstallData.outside')}</span>
      <bdi dir="ltr" className={PATH}>{dataCase.outside}</bdi>
    </span>
  );
  const inside = dataCase.kind !== 'none' && dataCase.inside.length > 0 && (
    <span className="block space-y-1">
      <span className="block text-xs">{t('uninstallData.inside')}</span>
      {dataCase.inside.map((p) => (
        <bdi key={p} dir="ltr" className={PATH}>{p}</bdi>
      ))}
    </span>
  );
  if (dataCase.kind === 'none') return <span className="block">{t('serviceDetail.confirmUninstall', { name })}</span>;
  if (dataCase.kind === 'empty') {
    return (
      <span className="block space-y-2">
        <span className="block">{t(inside ? 'uninstallData.emptyKeeps' : 'uninstallData.empty', { name })}</span>
        {inside}
        {outside}
      </span>
    );
  }
  return (
    <span className="block space-y-3">
      <span className="block">{del ? t('uninstallData.deleteIntro', { name }) : t('uninstallData.keepIntro', { name })}</span>
      <span className="block space-y-1">
        <span className="block text-xs">{t('uninstallData.dataFolder')}</span>
        <bdi dir="ltr" className={PATH}>{dataCase.folder}</bdi>
      </span>
      {!del && (
        <span className="block space-y-1">
          <span className="block text-xs">{t('uninstallData.movedTo')}</span>
          <bdi dir="ltr" className={PATH}>{dataCase.movedTo}</bdi>
        </span>
      )}
      {inside}
      {outside}
      <label className="flex items-start gap-2 text-sm">
        <Checkbox
          className="mt-0.5"
          checked={del}
          onChange={(e) => {
            setDel(e.target.checked);
            onDeleteChange(e.target.checked);
            seen.markSeen();
          }}
        />
        <span className="inline-flex items-center gap-1.5">
          {t('uninstallData.deleteLabel')}
          {!seen.seen && <NewDot title={t('nav.newFeature')} />}
        </span>
      </label>
      {del && (
        <Callout tone="danger" role="alert">
          {t('uninstallData.deleteWarn')}
        </Callout>
      )}
    </span>
  );
}
