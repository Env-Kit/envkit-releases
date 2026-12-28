import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Hint, NewDot, Section, StatusPill, Toggle } from '@/components/ui/primitives';
import { Icon } from '@/components/Icon';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { isFeatureSeen } from '@/lib/seen-feature';
import type { SiteDetail } from '@/lib/types';

/** Leaving the WordPress dashboard alone: its dot shows here and on the tab, which marks it seen (SiteDetail). */
export const LIVE_RELOAD_ADMIN_FEATURE_ID = 'feat-live-reload-skip-admin';

/**
 * Browser auto-refresh for a PHP site (#128): EnvKit watches the project and
 * reloads the open tab on save. No polling here — the status comes with the
 * site detail, which `onSaved` reloads after every toggle.
 */
export function LiveReloadSection({
  name,
  detail,
  onSaved,
}: {
  name: string;
  detail: SiteDetail;
  onSaved: () => Promise<void> | void;
}) {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const available = detail.liveReloadAvailable !== false;
  const enabled = available && detail.liveReload?.enabled === true;
  const status = enabled ? (detail.liveReloadStatus ?? 'off') : 'off';
  const database = detail.liveReload?.database === true;

  const skipAdmin = detail.liveReload?.skip_admin === true;
  const adminOffered = available && detail.framework === 'wordpress';
  const [showDot] = useState(() => !isFeatureSeen(LIVE_RELOAD_ADMIN_FEATURE_ID));

  const setEnabled = (next: boolean) =>
    runAction({
      key: `live-reload-${name}`,
      label: t('siteDetail.liveReload.title'),
      successMessage: next ? t('siteDetail.liveReload.enabled') : t('siteDetail.liveReload.disabled'),
      global: true,
      run: async () => {
        await envkit.sitesActions.setLiveReload(name, { enabled: next });
        await onSaved();
      },
    });

  const setDatabase = (next: boolean) =>
    runAction({
      key: `live-reload-db-${name}`,
      label: t('siteDetail.liveReload.databaseToggle'),
      successMessage: next ? t('siteDetail.liveReload.databaseEnabled') : t('siteDetail.liveReload.databaseDisabled'),
      run: async () => {
        await envkit.sitesActions.setLiveReload(name, { database: next });
        await onSaved();
      },
    });

  const setSkipAdmin = (next: boolean) =>
    runAction({
      key: `live-reload-admin-${name}`,
      label: t('siteDetail.liveReload.adminToggle'),
      successMessage: next ? t('siteDetail.liveReload.adminSkipped') : t('siteDetail.liveReload.adminIncluded'),
      run: async () => {
        await envkit.sitesActions.setLiveReload(name, { skipAdmin: next });
        await onSaved();
      },
    });

  const badge =
    status === 'watching' ? (
      <StatusPill state="running">{t('siteDetail.liveReload.watching')}</StatusPill>
    ) : status === 'vite' ? (
      <StatusPill state="ready">{t('siteDetail.liveReload.viteActive')}</StatusPill>
    ) : (
      <StatusPill state="muted">{t('siteDetail.liveReload.off')}</StatusPill>
    );

  return (
    <Section
      title={
        <span className="flex items-center gap-2">
          <Icon name="refresh" size={15} />
          <span>{t('siteDetail.liveReload.title')}</span>
          {badge}
        </span>
      }
      actions={
        <Toggle
          label={<span className="sr-only">{t('siteDetail.liveReload.toggle')}</span>}
          checked={enabled}
          disabled={!available}
          onChange={(v) => void setEnabled(v)}
        />
      }
    >
      <div className="flex flex-col gap-2">
        <Hint>{t('siteDetail.liveReload.hint')}</Hint>
        {!available ? (
          <Hint className="text-text-muted">
            {detail.octane?.enabled
              ? t('siteDetail.liveReload.octaneNote')
              : t('siteDetail.liveReload.customConfigNote')}
          </Hint>
        ) : (
          <Hint className="text-xs text-text-muted">{t('siteDetail.liveReload.restartNote')}</Hint>
        )}
        {available && (
          <div className="mt-1 flex flex-col gap-1 border-t border-border pt-3">
            <Toggle
              label={t('siteDetail.liveReload.databaseToggle')}
              checked={enabled && database}
              disabled={!enabled}
              onChange={(v) => void setDatabase(v)}
            />
            <Hint className="text-xs text-text-muted">
              {enabled ? t('siteDetail.liveReload.databaseHint') : t('siteDetail.liveReload.databaseNeedsLiveReload')}
            </Hint>
          </div>
        )}
        {adminOffered && (
          <div className="mt-1 flex flex-col gap-1 border-t border-border pt-3">
            <Toggle
              label={
                <span className="inline-flex items-center gap-1.5">
                  {t('siteDetail.liveReload.adminToggle')}
                  {showDot && <NewDot title={t('nav.newFeature')} />}
                </span>
              }
              checked={enabled && skipAdmin}
              disabled={!enabled}
              onChange={(v) => void setSkipAdmin(v)}
            />
            <Hint className="text-xs text-text-muted">
              {enabled ? t('siteDetail.liveReload.adminHint') : t('siteDetail.liveReload.databaseNeedsLiveReload')}
            </Hint>
          </div>
        )}
      </div>
    </Section>
  );
}
