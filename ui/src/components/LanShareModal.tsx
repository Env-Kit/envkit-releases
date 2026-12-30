import { useEffect, useMemo, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Callout, Field, Hint, Input } from '@/components/ui/primitives';
import { QrCode } from '@/components/ui/QrCode';
import { Dropdown } from '@/components/ui/Dropdown';
import { CopyButton } from '@/components/ui/CopyButton';
import { Modal } from '@/components/ui/Modal';
import { Skeleton } from '@/components/ui/Skeleton';
import { Icon } from '@/components/Icon';
import { envkit } from '@/lib/envkit';
import { useStore } from '@/lib/store';
import { trackSettingChange } from '@/lib/analytics';
import { useToast } from '@/lib/toast';
import { prettifyError } from '@/lib/pretty-error';
import { cn } from '@/lib/utils';
import type { LanShareInfo } from '@shared/ipc';

/** Rebuild hosts lines when the user picks a different LAN IP (hostnames stay sorted). */
function hostsBlock(ip: string, hostnames: string[]): string {
  if (!ip || hostnames.length === 0) return '';
  return hostnames.map((host) => `${ip} ${host}`).join('\n');
}

/**
 * One numbered step on the rail. The number is the only ornament: a neutral
 * ring with a hairline connector down to the next step, so the three actions
 * read as a checklist rather than a pile of unrelated controls.
 */
function Step({
  index,
  last,
  title,
  actions,
  children,
}: {
  index: number;
  last?: boolean;
  title: string;
  actions?: ReactNode;
  children: ReactNode;
}) {
  return (
    <li className="relative flex gap-3">
      {!last && (
        <span
          aria-hidden="true"
          className="absolute bottom-0 start-[11px] top-7 w-px bg-border"
        />
      )}
      <span
        aria-hidden="true"
        className="mt-0.5 flex size-6 shrink-0 items-center justify-center rounded-full border border-border bg-surface font-mono text-2xs font-semibold text-text-secondary"
      >
        {index}
      </span>
      <div className={cn('flex min-w-0 flex-1 flex-col gap-2', !last && 'pb-5')}>
        <div className="flex min-h-6 items-center justify-between gap-2">
          <h4 className="text-sm font-semibold text-foreground">{title}</h4>
          {actions}
        </div>
        {children}
      </div>
    </li>
  );
}

/**
 * One-screen helper for reaching `.test` sites from other devices on the LAN
 * (issue #81). Other devices need hosts entries → this PC's LAN IP, and the
 * local CA for HTTPS without warnings. No DNS server, no path routing.
 */
export function LanShareModal({
  open,
  onClose,
  siteName,
  onLanPortSaved,
}: {
  open: boolean;
  onClose: () => void;
  /** When set, only that site's hostnames are listed. */
  siteName?: string;
  /** Called after the dialog gave the site a LAN port, so the page behind can reload it. */
  onLanPortSaved?: () => void;
}) {
  const { t } = useTranslation();
  const toast = useToast();
  const [info, setInfo] = useState<LanShareInfo | null>(null);
  const [ip, setIp] = useState('');
  const [loading, setLoading] = useState(false);
  const [exporting, setExporting] = useState(false);

  const [reloadKey, setReloadKey] = useState(0);
  // Where the site opens by IP address (Site → Configuration → LAN port, #190): a phone opens
  // http://<LAN IP>, or with a LAN port http://<LAN IP>:<port>, with no hosts entries and no
  // certificate. The engine lists what is served now, the shortest address first.
  const [lan, setLan] = useState<{ ports: number[]; urls: string[] }>({ ports: [], urls: [] });
  const [portDraft, setPortDraft] = useState('');
  const [savingPort, setSavingPort] = useState(false);

  useEffect(() => {
    if (!open) return;
    let alive = true;
    setLoading(true);
    // A failed read fails the dialog: taken for "no ports", a port added here would replace them all.
    const portLookup = siteName
      ? envkit.site
          .detail(siteName)
          .then((d) => {
            const { lanPorts, lanPortUrls } = d as { lanPorts?: number[]; lanPortUrls?: string[] };
            return { ports: lanPorts ?? [], urls: lanPortUrls ?? [] };
          })
      : Promise.resolve({ ports: [], urls: [] });
    void Promise.all([envkit.lan.info(siteName), portLookup])
      .then(([data, found]) => {
        if (!alive) return;
        setInfo(data);
        setLan(found);
        setIp(data.addresses[0]?.address ?? '');
      })
      .catch((err) => {
        if (!alive) return;
        toast.error(prettifyError(err));
        setInfo(null);
      })
      .finally(() => {
        if (alive) setLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [open, siteName, reloadKey]);

  const hostsLines = useMemo(
    () => (info ? hostsBlock(ip, info.hostnames) : ''),
    [info, ip],
  );
  const selected = info?.addresses.find((a) => a.address === ip) ?? info?.addresses[0];
  const nonDefaultPorts =
    !!info && (info.webPorts.http !== 80 || info.webPorts.https !== 443);
  const phoneUrl = (siteName && selected && lan.urls.find((u) => new URL(u).hostname === selected.address)) || '';
  const siteUrls = useMemo(() => {
    if (!info) return [];
    const port = info.webPorts.https === 443 ? '' : `:${info.webPorts.https}`;
    return info.hostnames.slice(0, 4).map((h) => `https://${h}${port}`);
  }, [info]);


  // LAN access off: turn it on right here (the same save as the Settings switch) instead of
  // sending the user to Settings, then read the addresses again.
  const { refresh } = useStore();
  const [turningOn, setTurningOn] = useState(false);
  const turnOn = async () => {
    if (turningOn) return;
    setTurningOn(true);
    try {
      await envkit.settings.save({ general: { lan_access: true } });
      trackSettingChange('lan_access');
      await refresh();
      toast.success(t('lanShare.accessTurnedOn'));
      setReloadKey((k) => k + 1);
    } catch (err) {
      toast.error(prettifyError(err));
    } finally {
      setTurningOn(false);
    }
  };

  const assignPort = async () => {
    const next = Number(portDraft.trim());
    if (!siteName || savingPort) return;
    if (!Number.isInteger(next) || next < 1 || next > 65535) {
      toast.error(t('siteDetail.lanPort.invalid'), { reported: false });
      return;
    }
    setSavingPort(true);
    try {
      await envkit.sitesActions.setLanPort(siteName, { ports: [...lan.ports, next] });
      await refresh();
      setReloadKey((k) => k + 1);
      onLanPortSaved?.();
      toast.success(t('siteDetail.lanPort.saved', { port: next }));
    } catch (err) {
      toast.error(prettifyError(err));
    } finally {
      setSavingPort(false);
    }
  };

  const exportCa = async () => {
    if (exporting) return;
    setExporting(true);
    try {
      const res = await envkit.lan.exportCa();
      if (res.canceled) return;
      if (!res.ok) {
        toast.error(res.error ?? t('lanShare.exportFailed'));
        return;
      }
      if (res.path) toast.success(t('lanShare.caExported', { path: res.path }));
    } catch (err) {
      toast.error(prettifyError(err));
    } finally {
      setExporting(false);
    }
  };

  const addressPicker = (
    <>
    {info && info.addresses.length > 1 ? (
      <Dropdown
        value={ip}
        onChange={setIp}
        ariaLabel={t('lanShare.addressLabel')}
        className="max-w-xs"
        dir="ltr"
        options={info.addresses.map((a) => ({ value: a.address, label: `${a.address} (${a.interface})` }))}
      />
    ) : selected ? (
      <div className="flex flex-wrap items-center gap-2" dir="ltr">
        <span className="selectable rounded-md border border-border bg-background/60 px-2.5 py-1 font-mono text-sm text-foreground">
          {selected.address}
        </span>
        <span className="text-xs text-text-muted">{selected.interface}</span>
      </div>
    ) : (
      <Hint className="text-warning">{t('lanShare.addressEmpty')}</Hint>
    )}
    </>
  );

  const steps = (
    <ol className="flex flex-col">
      {/* ---- 1. Address ------------------------------------------------ */}
      <Step index={1} title={t('lanShare.stepAddress')}>
        {addressPicker}
        {selected && <Hint className="text-xs">{t('lanShare.addressSingleHint')}</Hint>}
      </Step>

      {/* ---- 2. Hosts lines ------------------------------------------- */}
      <Step
        index={2}
        title={t('lanShare.stepHosts')}
        actions={
          <CopyButton
            size="default"
            value={hostsLines}
            label={t('lanShare.copyHosts')}
            failToast={t('sites.copyFailed')}
            disabled={!hostsLines}
          />
        }
      >
        <pre
          className={cn(
            'selectable max-h-36 overflow-auto whitespace-pre rounded-lg border bg-background/60 px-3 py-2 font-mono text-xs leading-relaxed text-foreground',
            hostsLines ? 'border-border' : 'border-dashed border-border text-text-muted',
          )}
          dir="ltr"
        >
          {hostsLines || t('lanShare.hostsEmpty')}
        </pre>
        <Hint className="text-xs">{t('lanShare.hostsHint')}</Hint>
        <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1 text-xs text-text-muted">
          {[t('lanShare.hintWindows'), t('lanShare.hintUnix'), t('lanShare.hintPhones')].map(
            (line) => {
              const [label, ...rest] = line.split(':');
              const body = rest.join(':').trim();
              return body ? (
                <div key={line} className="contents">
                  <dt className="font-medium text-text-secondary">{label}</dt>
                  <dd className="selectable" dir="auto">
                    {body}
                  </dd>
                </div>
              ) : (
                <div key={line} className="col-span-2">
                  {line}
                </div>
              );
            },
          )}
        </dl>
        {siteUrls.length > 0 && (
          <div className="flex flex-wrap items-center gap-1.5 text-xs text-text-muted">
            <span className="basis-full">{t('lanShare.siteUrls')}</span>
            {siteUrls.map((u) => (
              <span
                key={u}
                className="selectable rounded-md border border-border bg-surface/60 px-2 py-0.5 font-mono text-2xs text-foreground"
                dir="ltr"
              >
                {u}
              </span>
            ))}
          </div>
        )}
      </Step>

      {/* ---- 3. Trust the CA ------------------------------------------ */}
      <Step
        index={3}
        last
        title={t('lanShare.stepTrust')}
        actions={
          <Button
            size="sm"
            variant="outline"
            busy={exporting}
            disabled={!info?.caFingerprint}
            onClick={() => void exportCa()}
          >
            <Icon name="download" size={14} />
            {t('lanShare.exportCa')}
          </Button>
        }
      >
        <Hint className="text-xs">{t('lanShare.trustHint')}</Hint>
        {info?.caFingerprint ? (
          <p className="text-xs text-text-muted">
            <span className="text-text-secondary">{t('lanShare.fingerprint')}</span>{' '}
            <span className="selectable break-all font-mono text-2xs" dir="ltr">
              {info.caFingerprint}
            </span>
          </p>
        ) : (
          <Hint className="text-xs text-warning">{t('lanShare.noCa')}</Hint>
        )}
      </Step>
    </ol>
  );

  const title = siteName
    ? t('lanShare.titleSite', { name: siteName })
    : t('lanShare.title');

  return (
    // The address picker only rewrites the lines shown below; nothing is saved.
    <Modal open={open} onClose={onClose} title={title} className="max-w-lg" guardChanges={false} focusPanel>
      <div className="flex flex-col gap-5">
        {info?.lanAccess === false ? (
          <Callout tone="warning" role="status" title={t('lanShare.accessOffTitle')}>
            <div className="flex flex-col items-start gap-2">
              <span>{t('lanShare.accessOffBody')}</span>
              {/* A blocker (macOS port below 1024, custom nginx vhosts) only stops turning it OFF. */}
              <Button size="sm" variant="primary" busy={turningOn} onClick={() => void turnOn()}>
                {t('lanShare.accessTurnOn')}
              </Button>
            </div>
          </Callout>
        ) : phoneUrl || siteName ? null : (
          // A site's dialog explains itself in the port step; the all-sites dialog keeps the intro.
          <p className="text-sm text-text-secondary">{t('lanShare.intro')}</p>
        )}

        {info && info.lanAccess !== false && <Hint className="text-xs">{t('lanShare.whoSees')}</Hint>}

        {info?.lanAccess === false ? null : loading && !info ? (
          <div className="flex flex-col gap-3" aria-live="polite" aria-busy="true">
            <Hint>{t('lanShare.loading')}</Hint>
            <Skeleton className="h-9 w-2/3" />
            <Skeleton className="h-24 w-full" />
            <Skeleton className="h-9 w-1/2" />
          </div>
        ) : phoneUrl ? (
          <>
            <div className="flex flex-col items-center gap-3 text-center">
              <p className="text-sm text-text-secondary">{t('lanShare.phoneHint')}</p>
              <div className="flex max-w-full items-center gap-2" dir="ltr">
                <span
                  className="selectable min-w-0 break-all font-mono text-lg font-semibold text-foreground"
                  data-lan-url
                >
                  {phoneUrl}
                </span>
                <CopyButton
                  value={phoneUrl}
                  label={t('siteDetail.lanPort.copy')}
                  failToast={t('sites.copyFailed')}
                />
              </div>
              <QrCode value={phoneUrl} label={t('lanShare.qrLabel', { url: phoneUrl })} />
              {info && info.addresses.length > 1 && addressPicker}
            </div>
            <details className="group rounded-lg border border-border px-3 py-2">
              <summary className="cursor-pointer select-none rounded-sm text-sm font-medium text-text-secondary outline-none focus-visible:ring-2 focus-visible:ring-ring/60">
                {t('lanShare.notOpening')}
              </summary>
              <div className="mt-3 flex flex-col gap-3">
                <Hint className="text-xs">{t('siteDetail.lanPort.firewallHint')}</Hint>
                <Hint className="text-xs">{t('lanShare.httpsOptional')}</Hint>
                {steps}
              </div>
            </details>
          </>
        ) : (
          <div className="flex flex-col gap-5">
            {siteName && info && info.addresses.length > 0 && (
              <div className="flex flex-col gap-2 rounded-lg border border-border px-3 py-3">
                <p className="text-sm text-text-secondary">{t('lanShare.assignPortHint')}</p>
                <div className="flex flex-wrap items-end gap-2">
                  <Field label={t('siteDetail.lanPort.portLabel')}>
                    <Input
                      controlSize="sm"
                      className="max-w-32"
                      value={portDraft}
                      inputMode="numeric"
                      placeholder="8081"
                      onChange={(e) => setPortDraft(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === 'Enter' && portDraft.trim()) {
                          e.preventDefault();
                          void assignPort();
                        }
                      }}
                    />
                  </Field>
                  <Button
                    size="sm"
                    variant="primary"
                    busy={savingPort}
                    disabled={!portDraft.trim()}
                    onClick={() => void assignPort()}
                  >
                    {t('siteDetail.lanPort.save')}
                  </Button>
                </div>
              </div>
            )}
            {siteName ? (
              // A site: the port above is the simple way; the hosts + certificate route stays one click away.
              <details className="group rounded-lg border border-border px-3 py-2">
                <summary className="cursor-pointer select-none rounded-sm text-sm font-medium text-text-secondary outline-none focus-visible:ring-2 focus-visible:ring-ring/60">
                  {t('lanShare.byNameInstead')}
                </summary>
                <div className="mt-3 flex flex-col gap-3">{steps}</div>
              </details>
            ) : (
              steps
            )}
          </div>
        )}

        <div className="flex items-center justify-between gap-3 border-t border-border pt-4">
          <span className="font-mono text-2xs text-text-muted" dir="ltr">
            {info && nonDefaultPorts && !phoneUrl && !siteName
              ? t('lanShare.portsHint', { http: info.webPorts.http, https: info.webPorts.https })
              : ''}
          </span>
          <Button variant="outline" onClick={onClose}>
            {t('lanShare.close')}
          </Button>
        </div>
      </div>
    </Modal>
  );
}

/** The way into the all-sites dialog, next to the LAN access switch in Settings → Ports. */
export function LanShareButton() {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  return (
    <>
      <Button variant="outline" size="sm" className="w-fit" onClick={() => setOpen(true)}>
        {t('lanShare.openDialog')}
      </Button>
      <LanShareModal open={open} onClose={() => setOpen(false)} />
    </>
  );
}
