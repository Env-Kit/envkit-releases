import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { AddBoostGuidelineResult, BoostGuidelineStatus } from '../../../../shared/boost-types';
import { Button, Hint, IconButton, Panel } from '@/components/ui/primitives';
import { Icon } from '@/components/Icon';
import { envkit } from '@/lib/envkit';
import { prettifyError } from '@/lib/pretty-error';
import { useToast } from '@/lib/toast';

/**
 * Laravel Boost (APP-7): offer to add `.ai/guidelines/envkit.md` and run
 * `php artisan boost:update`. Shown only for a Laravel site that requires
 * laravel/boost and whose EnvKit guideline is missing or older than this
 * build's; nothing when it is current or the file isn't EnvKit's. The project
 * is only written when the user clicks.
 */
export function BoostGuidelineCard({ name }: { name: string }) {
  const { t } = useTranslation();
  const toast = useToast();
  const [status, setStatus] = useState<BoostGuidelineStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<AddBoostGuidelineResult | null>(null);

  useEffect(() => {
    let alive = true;
    envkit.site
      .boostGuidelineStatus(name)
      .then((s) => alive && setStatus(s))
      .catch(() => alive && setStatus(null));
    return () => {
      alive = false;
    };
  }, [name]);

  const offer = status && (status.state === 'missing' || status.state === 'outdated') ? status.state : null;
  if (!offer && !result) return null;

  const run = async () => {
    setBusy(true);
    try {
      const r = await envkit.site.addBoostGuideline(name);
      setResult(r);
      if (r.update.ok) toast.success(t('siteDetail.boost.done'));
      else toast.error(t('siteDetail.boost.failed'), { reported: false });
      setStatus(await envkit.site.boostGuidelineStatus(name));
    } catch (err) {
      toast.error(prettifyError(err), { reported: false });
    } finally {
      setBusy(false);
    }
  };

  const configHint =
    status?.boostConfig === 'missing'
      ? t('siteDetail.boost.configMissing')
      : status?.boostConfig === 'guidelines-off'
        ? t('siteDetail.boost.guidelinesOff')
        : null;

  return (
    <Panel className="px-4 py-3" aria-label={t('siteDetail.boost.title')}>
      {offer && (
        <div className="flex flex-wrap items-center gap-3">
          <span className="flex size-9 shrink-0 items-center justify-center rounded-lg bg-foreground/5 text-text-secondary ring-1 ring-inset ring-border">
            <Icon name="rocket" />
          </span>
          <div className="min-w-0 flex-1">
            <p className="text-sm font-semibold text-foreground">{t('siteDetail.boost.title')}</p>
            <p className="mt-0.5 text-xs text-text-secondary">
              {offer === 'outdated' ? t('siteDetail.boost.updateBody') : t('siteDetail.boost.addBody')}
            </p>
            {configHint && <Hint className="mt-1 text-warning">{configHint}</Hint>}
          </div>
          <Button size="sm" variant="outline" busy={busy} onClick={() => void run()}>
            {offer === 'outdated' ? t('siteDetail.boost.update') : t('siteDetail.boost.add')}
          </Button>
        </div>
      )}
      {busy && !result && <p className="mt-2 text-xs text-text-muted" role="status">{t('siteDetail.boost.running')}</p>}
      {result && (
        <div className={offer ? 'mt-3' : undefined}>
          <div className="flex items-center justify-between gap-2">
            <p className={result.update.ok ? 'text-xs font-medium text-foreground' : 'text-xs font-medium text-danger'} role="status">
              {result.update.ok ? t('siteDetail.boost.done') : t('siteDetail.boost.failed')}
            </p>
            <IconButton size="sm" label={t('common.dismiss')} onClick={() => setResult(null)}>
              <Icon name="dismiss" size={14} />
            </IconButton>
          </div>
          <p className="mt-1 text-xs text-text-muted">{t('siteDetail.boost.outputLabel')}</p>
          <pre
            dir="ltr"
            className="mt-1 max-h-60 overflow-auto rounded-lg border border-border bg-background/60 p-3 font-mono text-xs text-text-secondary"
          >
            {`$ ${result.update.command}\n${result.update.output}`}
          </pre>
        </div>
      )}
    </Panel>
  );
}
