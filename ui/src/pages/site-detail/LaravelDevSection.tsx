import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Hint, NewDot, Section, StatusPill, Toggle } from '@/components/ui/primitives';
import { Icon } from '@/components/Icon';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { useSeenFeature } from '@/lib/seen-feature';
import type { SiteDetail } from '@/lib/types';
import type { LaravelDevStatus } from '@shared/ipc';

/**
 * Laravel dev (engine/site-processes/laravel-dev.ts): what `composer dev` runs,
 * inside EnvKit. One switch adds a queue:listen worker and a Vite process; both
 * then show up as ordinary rows below, where they can be edited per site.
 */
export function LaravelDevSection({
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
  const fresh = useSeenFeature('feat-site-laravel-dev');
  const [state, setState] = useState<LaravelDevStatus | null>(null);

  // Re-read whenever the site's workers or processes change (edited below).
  useEffect(() => {
    let alive = true;
    envkit.sitesActions
      .laravelDev(name)
      .then((s) => alive && setState(s))
      .catch(() => alive && setState(null));
    return () => {
      alive = false;
    };
  }, [name, detail]);

  const toggle = (enabled: boolean) =>
    runAction({
      key: `laravel-dev-${name}`,
      label: t('siteDetail.laravelDev.title'),
      successMessage: t(enabled ? 'siteDetail.laravelDev.turnedOn' : 'siteDetail.laravelDev.turnedOff'),
      global: true,
      run: async () => {
        fresh.markSeen();
        const res = await envkit.sitesActions.setLaravelDev(name, enabled);
        setState(res.state);
        await onSaved();
      },
    });

  if (!state) return null;

  const part = (label: string, value: LaravelDevStatus['queue'], command: string) => (
    <li className="flex items-center gap-2">
      <StatusPill state={value === 'on' ? 'running' : value === 'off' ? 'stopped' : 'notSetUp'}>
        {t(`siteDetail.laravelDev.part.${value}`)}
      </StatusPill>
      <span className="text-sm text-foreground">{label}</span>
      <code className="truncate font-mono text-xs text-text-muted">{command}</code>
    </li>
  );

  return (
    <Section
      title={
        <span className="flex items-center gap-2">
          <Icon name="lightning" size={15} />
          <span>{t('siteDetail.laravelDev.title')}</span>
          {!fresh.seen && <NewDot title={t('nav.newFeature')} />}
        </span>
      }
      actions={
        <Toggle
          label={<span className="sr-only">{t('siteDetail.laravelDev.toggle')}</span>}
          checked={state.enabled}
          onChange={(v) => void toggle(v)}
        />
      }
    >
      <div className="flex flex-col gap-3">
        <Hint>{t('siteDetail.laravelDev.hint')}</Hint>
        <ul className="flex flex-col gap-2">
          {part(t('siteDetail.laravelDev.queue'), state.queue, 'php artisan queue:listen --tries=1 --timeout=0')}
          {part(t('siteDetail.laravelDev.vite'), state.vite, state.viteCommand)}
        </ul>
        {state.vite === 'unavailable' && (
          <Hint className="text-xs text-text-muted">{t('siteDetail.laravelDev.noDevScript')}</Hint>
        )}
        <Hint className="text-xs text-text-muted">{t('siteDetail.laravelDev.skipped')}</Hint>
      </div>
    </Section>
  );
}
