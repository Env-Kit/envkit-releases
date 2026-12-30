import { useTranslation } from 'react-i18next';
import { Button, Field, Hint, Input, NewDot, Section, StatusPill, Toggle } from '@/components/ui/primitives';
import { CopyButton } from '@/components/ui/CopyButton';
import { Icon } from '@/components/Icon';
import { useAction } from '@/lib/action';
import { useDirtyFlag } from '@/lib/dirty-guard';
import { envkit } from '@/lib/envkit';
import { formatLanPorts, parseLanPorts } from '@/lib/lan-ports';
import { useSavedDraft } from '@/lib/saved-draft';
import { useStore } from '@/lib/store';
import { useSeenFeature } from '@/lib/seen-feature';
import { coerceWebServer, isCaddyFamily, webServerPorts } from '../../../../shared/web-server';
import type { DevConfig } from '../../../../shared/config-types';
import type { SiteDetail } from '@/lib/types';

/**
 * LAN port (#190): the web server also serves this site over plain HTTP on ports of
 * its own, on every IPv4 address, for any Host. Other devices open
 * http://<LAN IP>:<port> with no hosts entries and no certificate. One site at most
 * can also be the one http://<LAN IP> itself opens. The engine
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
  const { seen, markSeen } = useSeenFeature('feat-site-lan-ports');
  const current = formatLanPorts(detail.lanPorts ?? []);
  const [ports, setPorts, portsStored] = useSavedDraft(current);
  const byIp = detail.lanIp === true;

  const webServer = coerceWebServer(config?.general?.web_server);
  const unsupported = isCaddyFamily(webServer);
  const lanOff = config?.general?.lan_access === false;
  const customConfig = detail.custom_config === true;
  const blocked = unsupported || lanOff || customConfig;
  // The same ports written another way ("8081,8082") are no change.
  const typed = parseLanPorts(ports);
  const dirty = (typed ? formatLanPorts(typed) : ports.trim()) !== current;
  const stored = useDirtyFlag(dirty, undefined, ports);
  const urls = detail.lanPortUrls ?? [];

  // The address as another device types it; the port only when the web server isn't on 80.
  const http = config?.services ? webServerPorts(config as unknown as DevConfig).port : 80;
  const exampleUrl = `http://192.168.1.10${http === 80 ? '' : `:${http}`}`;

  const save = (text: string) => {
    const next = parseLanPorts(text);
    return runAction({
      key: `site-lan-port-${name}`,
      label: t('siteDetail.lanPort.title'),
      successMessage: !next?.length
        ? t('siteDetail.lanPort.turnedOff')
        : next.length === 1
          ? t('siteDetail.lanPort.saved', { port: next[0] })
          : t('siteDetail.lanPort.savedSeveral', { ports: formatLanPorts(next) }),
      global: true,
      run: async () => {
        markSeen();
        if (!next) throw new Error(t('siteDetail.lanPort.invalid'));
        await envkit.sitesActions.setLanPort(name, { ports: next });
        stored();
        portsStored();
        await refresh();
        await onSaved();
      },
    });
  };

  const saveByIp = (on: boolean) =>
    runAction({
      key: `site-lan-ip-${name}`,
      label: t('siteDetail.lanPort.title'),
      successMessage: on ? t('siteDetail.lanPort.ipOn') : t('siteDetail.lanPort.ipOff'),
      global: true,
      run: async () => {
        markSeen();
        await envkit.sitesActions.setLanPort(name, { ip: on });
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
          {(current || byIp) && !blocked && (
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
          <Field label={t('siteDetail.lanPort.portsLabel')}>
            <Input
              controlSize="sm"
              className="max-w-52"
              value={ports}
              dir="ltr"
              placeholder="8081, 8082"
              disabled={blocked && !current}
              onChange={(e) => setPorts(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === 'Enter' && dirty && ports.trim() && !blocked) {
                  e.preventDefault();
                  void save(ports);
                }
              }}
            />
          </Field>
          <Button
            size="sm"
            variant="primary"
            disabled={blocked || !dirty || !ports.trim()}
            onClick={() => void save(ports)}
          >
            {t('siteDetail.lanPort.save')}
          </Button>
          {current && (
            <Button size="sm" busy={isBusy(`site-lan-port-${name}`)} onClick={() => void save('')}>
              {t('siteDetail.lanPort.turnOff')}
            </Button>
          )}
        </div>
        <Hint className="text-xs text-text-muted">{t('siteDetail.lanPort.portsHint')}</Hint>
        <div className="flex flex-col gap-1">
          <Toggle
            label={t('siteDetail.lanPort.ipToggle')}
            checked={byIp}
            disabled={(blocked && !byIp) || isBusy(`site-lan-ip-${name}`)}
            onChange={(on) => void saveByIp(on)}
          />
          <Hint className="text-xs text-text-muted">{t('siteDetail.lanPort.ipHint', { url: exampleUrl })}</Hint>
        </div>
        {(current || byIp) && !blocked && detail.enabled !== false && (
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
