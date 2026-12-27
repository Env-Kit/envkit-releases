import { useState } from 'react';
import { useTranslation } from 'react-i18next';

import { Button, Hint, NewDot, Section, StatusPill } from '@/components/ui/primitives';
import { Icon } from '@/components/Icon';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { hydeState } from '@/lib/hyde';
import { openDevServerLog } from '@/lib/logs-helpers';
import { useSeenFeature } from '@/lib/seen-feature';
import type { SiteDetail } from '@/lib/types';
import { useToast } from '@/lib/toast';

/**
 * Site → Overview of a HydePHP project (envkit-releases#269): Prepare for a linked one that isn't
 * running yet (never on its own: it runs the project's code), then its live preview or the static
 * site `php hyde build` wrote, one click apart.
 */
export function HydeSection({ name, detail, onChanged }: { name: string; detail: SiteDetail; onChanged: () => Promise<void> | void }) {
  const { t } = useTranslation();
  const toast = useToast();
  const { runAction, isBusy } = useAction();
  const seen = useSeenFeature('feat-site-hyde');
  const [failed, setFailed] = useState<string | null>(null);

  const state = hydeState(detail);
  const dir = `${detail.dev_server?.output_dir || '_site'}/`;
  const busy = ['prepare', 'build', 'mode', 'restart'].some((k) => isBusy(`hyde-${k}-${name}`));

  const act = (key: 'prepare' | 'build' | 'mode' | 'restart', label: string, run: () => Promise<unknown>, done?: string) => {
    seen.markSeen();
    setFailed(null);
    void runAction({
      key: `hyde-${key}-${name}`,
      label,
      global: true,
      successToast: false,
      run: async () => {
        try {
          await run();
          if (done) toast.success(done);
        } catch (e) {
          setFailed(e instanceof Error ? e.message : String(e));
          throw e;
        } finally {
          await onChanged();
        }
      },
    });
  };
  const build = () => act('build', t('siteDetail.hyde.build'), () => envkit.sitesActions.build(name), t('siteDetail.hyde.buildDone', { dir }));
  const mode = (m: 'dev' | 'prod') => act('mode', t(m === 'prod' ? 'siteDetail.hyde.showBuilt' : 'siteDetail.hyde.showLive'), () => envkit.sitesActions.setServeMode(name, m));

  return (
    <Section
      title={
        <span className="inline-flex items-center gap-2">
          HydePHP
          {!seen.seen && <NewDot title={t('nav.newFeature')} />}
          <StatusPill state={state === 'live' ? 'running' : state === 'built' ? 'ready' : state === 'failed' ? 'error' : 'stopped'}>
            {t(`siteDetail.hyde.state.${state}`)}
          </StatusPill>
        </span>
      }
    >
      <Hint>
        {state === 'off'
          ? t('siteDetail.hyde.prepareBody')
          : state === 'built'
            ? t('siteDetail.hyde.builtBody', { host: detail.hostname, dir })
            : t('siteDetail.hyde.liveBody', { dir })}
      </Hint>
      {(failed || (state === 'failed' && detail.devServerStatus?.message)) && (
        <p role="alert" className="mt-2 whitespace-pre-wrap break-words text-sm text-danger">
          {failed || detail.devServerStatus?.message}
        </p>
      )}
      <div className="mt-3 flex flex-wrap items-center gap-2">
        {state === 'off' || state === 'failed' ? (
          <Button
            variant="primary"
            size="sm"
            disabled={busy}
            busy={isBusy(`hyde-prepare-${name}`)}
            onClick={() => act('prepare', t('siteDetail.hyde.prepare'), () => envkit.sitesActions.prepareHyde!(name))}
          >
            <Icon name="play" size={14} />
            <span>{t('siteDetail.hyde.prepare')}</span>
          </Button>
        ) : (
          <Button variant="primary" size="sm" disabled={busy} busy={isBusy(`hyde-build-${name}`)} onClick={build}>
            <Icon name="optimize" size={14} />
            <span>{t('siteDetail.hyde.build')}</span>
          </Button>
        )}
        {state === 'live' && (
          <>
            <Button size="sm" disabled={busy} busy={isBusy(`hyde-mode-${name}`)} onClick={() => mode('prod')}>
              <Icon name="server" size={14} />
              <span>{t('siteDetail.hyde.showBuilt')}</span>
            </Button>
            <Button size="sm" disabled={busy} busy={isBusy(`hyde-restart-${name}`)} onClick={() => act('restart', t('siteDetail.restart'), () => envkit.site.restartDevServer(name))}>
              <Icon name="refresh" size={14} />
              <span>{t('siteDetail.restart')}</span>
            </Button>
          </>
        )}
        {state === 'built' && (
          <Button size="sm" disabled={busy} busy={isBusy(`hyde-mode-${name}`)} onClick={() => mode('dev')}>
            <Icon name="play" size={14} />
            <span>{t('siteDetail.hyde.showLive')}</span>
          </Button>
        )}
        {(state === 'live' || state === 'failed') && (
          <Button
            size="sm"
            variant="ghost"
            onClick={() =>
              void openDevServerLog(name).then((ok) => {
                if (!ok) toast.info(t('siteDetail.devOutputEmpty'));
              })
            }
          >
            <Icon name="log" size={14} />
            <span>{t('siteDetail.viewOutput')}</span>
          </Button>
        )}
      </div>
    </Section>
  );
}
