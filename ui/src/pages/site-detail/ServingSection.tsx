import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Badge, Button, Field, Hint, Input, Spinner, StatusPill, Toggle } from '@/components/ui/primitives';
import { Icon } from '@/components/Icon';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { useSavedDraft } from '@/lib/saved-draft';
import { useStore } from '@/lib/store';
import type { SiteDetail } from '@/lib/types';

/**
 * Development ↔ Production serving controls for a Node site. Dev runs the framework
 * dev server (HMR); Prod builds the project and serves the production output
 * (static dist or a proxied prod server). Includes Build + Clear cache actions.
 */
export function ServingSection({
  name,
  detail,
  onSaved,
}: {
  name: string;
  detail: SiteDetail;
  onSaved: () => Promise<void> | void;
}) {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const { refresh } = useStore();
  /** What this page and the rest of the window show about the site, also after a change that failed halfway. */
  const reload = async () => {
    await onSaved();
    await refresh();
  };
  const isProd = detail.dev_server?.mode === 'prod';
  const [outputDir, setOutputDir, outputDirStored] = useSavedDraft(detail.dev_server?.output_dir ?? '', detail);
  const [startScript, setStartScript, startScriptStored] = useSavedDraft(detail.dev_server?.start_script ?? '', detail);
  const [buildState, setBuildState] = useState<string>('idle');

  useEffect(() => {
    let alive = true;
    void envkit.site.buildStatus(name).then((s) => alive && setBuildState(s?.state ?? 'idle'));
    return () => {
      alive = false;
    };
  }, [name, detail]);

  const setMode = (prod: boolean) =>
    runAction({
      key: `serve-mode-${name}`,
      label: t('siteDetail.serving.title'),
      global: true,
      run: async () => {
        try {
          await envkit.sitesActions.setServeMode(name, prod ? 'prod' : 'dev');
        } finally {
          await reload();
        }
      },
    });

  const build = () =>
    runAction({
      key: `serve-build-${name}`,
      label: t('siteDetail.serving.build'),
      run: async () => {
        setBuildState('building');
        try {
          const status = await envkit.sitesActions.build(name);
          setBuildState(status?.state ?? 'built');
        } finally {
          await reload();
        }
      },
    });

  const clearCache = () =>
    runAction({
      key: `serve-clearcache-${name}`,
      label: t('siteDetail.serving.clearCache'),
      run: async () => {
        await envkit.sitesActions.clearCache(name);
        await reload();
      },
    });

  const saveAdvanced = () =>
    runAction({
      key: `serve-adv-${name}`,
      label: t('siteDetail.serving.title'),
      run: async () => {
        await envkit.sitesActions.setDevServer(name, {
          output_dir: outputDir,
          start_script: startScript,
        });
        // Only after a save that worked: the reload puts the saved values into the fields.
        outputDirStored();
        startScriptStored();
        await reload();
      },
    });

  return (
    <div className="flex flex-col gap-3 border-t border-border/60 pt-4">
      <div className="flex items-center justify-between gap-3">
        <div>
          <div className="flex items-center gap-2">
            <Icon name="server" size={15} />
            <h3 className="text-sm font-semibold text-foreground">{t('siteDetail.serving.title')}</h3>
            <Badge tone={isProd ? 'primary' : 'success'}>
              {isProd ? t('siteDetail.serving.prod') : t('siteDetail.serving.dev')}
            </Badge>
          </div>
          <p className="mt-1 text-xs text-text-muted">{t('siteDetail.serving.hint')}</p>
        </div>
        <Toggle
          label={t('siteDetail.serving.prodToggle')}
          checked={isProd}
          onChange={(v) => void setMode(v)}
        />
      </div>

      {isProd && (
        <>
          <div className="flex items-center gap-2">
            <Button size="sm" onClick={() => void build()}>
              {buildState === 'building' ? <Spinner /> : <Icon name="optimize" size={14} />}
              <span>{t('siteDetail.serving.build')}</span>
            </Button>
            <Button variant="ghost" size="sm" onClick={() => void clearCache()}>
              <Icon name="clear" size={14} />
              <span>{t('siteDetail.serving.clearCache')}</span>
            </Button>
            {buildState !== 'idle' && (
              <StatusPill
                state={buildState === 'built' ? 'ready' : buildState === 'failed' ? 'error' : 'starting'}
                pulse={buildState === 'building'}
              >
                {t(`siteDetail.serving.buildState.${buildState}`)}
              </StatusPill>
            )}
          </div>

          <details className="text-sm">
            <summary className="cursor-pointer text-text-secondary">
              {t('siteDetail.serving.advanced')}
            </summary>
            <div className="mt-2 flex flex-col gap-2">
              <Field label={t('siteDetail.serving.outputDir')}>
                <Input
                  value={outputDir}
                  placeholder="dist"
                  onChange={(e) => setOutputDir(e.target.value)}
                />
              </Field>
              <Field label={t('siteDetail.serving.startScript')}>
                <Input
                  value={startScript}
                  placeholder="start"
                  onChange={(e) => setStartScript(e.target.value)}
                />
              </Field>
              <div>
                <Button size="sm" variant="ghost" busy={isBusy(`serve-adv-${name}`)} onClick={() => void saveAdvanced()}>
                  <Icon name="check" size={14} />
                  <span>{t('common.save')}</span>
                </Button>
              </div>
            </div>
          </details>
        </>
      )}
      <Hint>{t('siteDetail.serving.note')}</Hint>
    </div>
  );
}
