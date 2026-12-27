import { useTranslation } from 'react-i18next';
import { Button, Field, Hint, Input, NewDot, Section, StatusPill } from '@/components/ui/primitives';
import { CopyButton } from '@/components/ui/CopyButton';
import { Icon } from '@/components/Icon';
import { useAction } from '@/lib/action';
import { useDirtyFlag } from '@/lib/dirty-guard';
import { envkit } from '@/lib/envkit';
import { useSavedDraft } from '@/lib/saved-draft';
import { useStore } from '@/lib/store';
import { useSeenFeature } from '@/lib/seen-feature';
import { coerceWebServer, isCaddyFamily } from '../../../../shared/web-server';
import type { SiteDetail } from '@/lib/types';

/**
 * LAN port (#190): the web server also serves this site over plain HTTP on a port of
 * its own, on every IPv4 address, for any Host. Other devices open
 * http://<LAN IP>:<port> with no hosts entries and no certificate. The engine
 * refuses what can't work (LAN access off, Caddy/FrankenPHP, a taken port); this
 * card says so up front.
 */
export function LanPortSection({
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
  const { config, refresh } = useStore();
  const { seen, markSeen } = useSeenFeature('feat-site-lan-port');
  const current = detail.lanPort ?? null;
  const [port, setPort, portStored] = useSavedDraft(current === null ? '' : String(current));

  const webServer = coerceWebServer(config?.general?.web_server);
  const unsupported = isCaddyFamily(webServer);
  const lanOff = config?.general?.lan_access === false;
  const customConfig = detail.custom_config === true;
  const blocked = unsupported || lanOff || customConfig;
  const dirty = port.trim() !== (current === null ? '' : String(current));
  const stored = useDirtyFlag(dirty, undefined, port);
  const urls = detail.lanPortUrls ?? [];

  const save = (next: number | null) =>
    runAction({
      key: `site-lan-port-${name}`,
      label: t('siteDetail.lanPort.title'),
      successMessage: next === null ? t('siteDetail.lanPort.turnedOff') : t('siteDetail.lanPort.saved', { port: next }),
      global: true,
      run: async () => {
        markSeen();
        if (next !== null && (!Number.isInteger(next) || next < 1 || next > 65535)) {
          throw new Error(t('siteDetail.lanPort.invalid'));
        }
        await envkit.sitesActions.setLanPort(name, next);
        stored();
        portStored();
        await refresh();
        await onSaved();
      },
    });


  const note = unsupported
    ? t('siteDetail.lanPort.unsupported')
    : lanOff
      ? t('siteDetail.lanPort.lanAccessOff')
      : customConfig
        ? t('siteDetail.lanPort.customConfig')
        : null;

  return (
    <Section
      title={
        <span className="flex items-center gap-2">
          <Icon name="language" size={15} />
          <span>{t('siteDetail.lanPort.title')}</span>
          {current !== null && !blocked && (
            <StatusPill state="running">{t('siteDetail.lanPort.on')}</StatusPill>
          )}
          {!seen && <NewDot title={t('nav.newFeature')} />}
        </span>
      }
    >
      <div className="flex flex-col gap-3">
        <Hint>{t('siteDetail.lanPort.intro')}</Hint>
        {note && <Hint className="text-warning">{note}</Hint>}
        <div className="flex flex-wrap items-end gap-3">
          <Field label={t('siteDetail.lanPort.portLabel')}>
            <Input
              controlSize="sm"
              className="max-w-40"
              value={port}
              inputMode="numeric"
              placeholder="8081"
              disabled={blocked && current === null}
              onChange={(e) => setPort(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === 'Enter' && dirty && port.trim() && !blocked) {
                  e.preventDefault();
                  void save(Number(port.trim()));
                }
              }}
            />
          </Field>
          <Button
            size="sm"
            variant="primary"
            disabled={blocked || !dirty || !port.trim()}
            onClick={() => void save(Number(port.trim()))}
          >
            {t('siteDetail.lanPort.save')}
          </Button>
          {current !== null && (
            <Button size="sm" busy={isBusy(`site-lan-port-${name}`)} onClick={() => void save(null)}>
              {t('siteDetail.lanPort.turnOff')}
            </Button>
          )}
        </div>
        {current !== null && !blocked && (
          <div className="flex flex-col gap-2 border-t border-border pt-3">
            {urls.length === 0 ? (
              <Hint className="text-warning">{t('siteDetail.lanPort.noAddress')}</Hint>
            ) : (
              urls.map((url) => (
                <div key={url} className="flex items-center gap-2">
                  <button
                    type="button"
                    dir="ltr"
                    onClick={() => void envkit.shell.openExternal(url)}
                    title={url}
                    className="max-w-full truncate rounded-md border border-border bg-background/60 px-2.5 py-1 font-mono text-xs text-foreground transition-colors hover:border-foreground/20"
                  >
                    {url}
                  </button>
                  <CopyButton value={url} label={t('siteDetail.lanPort.copy')} />
                </div>
              ))
            )}
            <Hint className="text-xs text-text-muted">{t('siteDetail.lanPort.firewallHint')}</Hint>
            <Hint className="text-xs text-text-muted">{t('siteDetail.lanPort.appUrlNote')}</Hint>
          </div>
        )}
        <Hint className="text-xs text-text-muted">{t('siteDetail.lanPort.lanOnly')}</Hint>
      </div>
    </Section>
  );
}
