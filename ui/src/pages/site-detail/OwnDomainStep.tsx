import { useEffect, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Callout, Field, Hint, Input, Toggle } from '@/components/ui/primitives';
import { Dropdown } from '@/components/ui/Dropdown';
import { Icon } from '@/components/Icon';
import { envkit } from '@/lib/envkit';
import { prettifyError } from '@/lib/pretty-error';
import { ShareErrorText } from './ShareErrorText';
import { canConnectOwnDomain, checkOwnDomainLabel, ownDomainTokenHintKey, type OwnDomainStatus, type OwnDomainZone } from '@shared/own-domain';
import type { ShareAuthRequest } from '@shared/ipc';
import { BackToPicker } from './SharePicker';
import { OwnDomainListError } from '@/components/OwnDomainListError';

const TOKENS_URL = 'https://dash.cloudflare.com/profile/api-tokens';
// Cloudflare's own labels, in the order its token form shows them. Not translated.
const TOKEN_PERMISSIONS = ['Account > Cloudflare Tunnel > Edit', 'Zone > DNS > Edit', 'Zone > Zone > Read'];
const LAST_NAME_KEY = (site: string) => `envkit.share.ownDomain.${site}`;

function readLastHost(site: string): string {
  try {
    return localStorage.getItem(LAST_NAME_KEY(site)) ?? '';
  } catch {
    return '';
  }
}

function writeLastHost(site: string, host: string): void {
  try {
    localStorage.setItem(LAST_NAME_KEY(site), host);
  } catch {
    /* a convenience only */
  }
}

/**
 * The Share dialog's step for Your own domain. First time: connect a Cloudflare
 * token. After that: pick one of the account's domains and type a name. The engine
 * makes every real check; this only saves a round trip for what it can see here.
 */
export function OwnDomainStep({
  siteName,
  initialHost,
  error,
  clearError,
  onBack,
  onStart,
  passwordFields,
  durationField,
  requireAuth,
  authValid,
  formAuth,
  startArea,
  building,
}: {
  siteName: string;
  /** A name to start from (the one a failed resume used), before the last one typed here. */
  initialHost?: string;
  error: string | null;
  clearError: () => void;
  onBack: () => void;
  onStart: (hostname: string, auth: ShareAuthRequest, extra?: string[]) => void;
  passwordFields: ReactNode;
  durationField: ReactNode;
  requireAuth: boolean;
  authValid: boolean;
  formAuth: () => ShareAuthRequest;
  /** Puts the start button in place, or the ways on while the site's files aren't built (ShareCard). */
  startArea: (canStart: boolean, start: (extra?: string[]) => void, button: ReactNode) => ReactNode;
  /** The site's build runs: a share waits for its files. */
  building: boolean;
}) {
  const { t } = useTranslation();
  const [status, setStatus] = useState<OwnDomainStatus | null>(null);
  const [zones, setZones] = useState<OwnDomainZone[] | null>(null);
  const [zoneName, setZoneName] = useState('');
  const [label, setLabel] = useState('');
  const [useRoot, setUseRoot] = useState(false);
  const [token, setToken] = useState('');
  const [busy, setBusy] = useState(false);
  const [localError, setLocalError] = useState<string | null>(null);

  const applyZones = (list: OwnDomainZone[]) => {
    setZones(list);
    // Back to the name this site used last, when its domain is still there.
    const last = initialHost || readLastHost(siteName);
    const zone = list.find((z) => last === z.name || last.endsWith(`.${z.name}`)) ?? list[0];
    setZoneName(zone?.name ?? '');
    if (zone && last === zone.name) setUseRoot(true);
    else if (zone && last.endsWith(`.${zone.name}`)) setLabel(last.slice(0, -zone.name.length - 1));
  };

  useEffect(() => {
    let alive = true;
    void envkit.share.ownDomain.status().then(async (next) => {
      if (!alive) return;
      setStatus(next);
      if (!next.connected) return;
      try {
        const list = await envkit.share.ownDomain.zones();
        if (alive) applyZones(list);
      } catch (e) {
        if (!alive) return;
        setLocalError(prettifyError(e));
        // A refused or unreadable token now reads as not connected: bring the form back.
        setStatus(await envkit.share.ownDomain.status());
      }
    });
    return () => {
      alive = false;
    };
    // Loaded once, when the step opens.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const connect = async () => {
    setBusy(true);
    setLocalError(null);
    try {
      applyZones(await envkit.share.ownDomain.connect(token));
      setToken('');
      setStatus(await envkit.share.ownDomain.status());
    } catch (e) {
      setLocalError(prettifyError(e));
    } finally {
      setBusy(false);
    }
  };

  const check = checkOwnDomainLabel(label, zoneName);
  const hostname = !zoneName ? '' : useRoot ? zoneName : check.ok ? `${check.value}.${zoneName}` : '';
  const canStart = hostname !== '' && authValid;
  const start = (extra?: string[]) => {
    if (!canStart) return;
    writeLastHost(siteName, hostname);
    onStart(hostname, formAuth(), extra);
  };

  const shownError = error ?? localError;

  return (
    <div className="flex flex-col gap-3">
      <BackToPicker onClick={onBack} />
      <p className="text-sm text-text-secondary">{t('siteDetail.share.provider.ownDomainDescription')}</p>
      {status?.error && <OwnDomainListError error={status.error} />}

      {status && !status.connected ? (
        <div className="flex flex-col gap-3 rounded-lg border border-border bg-surface/40 p-3">
          <p className="text-sm font-medium text-foreground">{t('siteDetail.share.provider.ownDomainConnectTitle')}</p>
          <ol className="flex list-decimal flex-col gap-1 ps-5 text-sm text-text-secondary">
            <li>
              <button
                type="button"
                className="inline-flex items-center gap-1 text-foreground underline underline-offset-2"
                onClick={() => void envkit.shell.openExternal(TOKENS_URL)}
              >
                {t('siteDetail.share.provider.ownDomainCreateToken')}
                <Icon name="external" size={12} />
              </button>
            </li>
            <li>
              {t('siteDetail.share.provider.ownDomainPermissions')}
              <ul dir="ltr" className="mt-1 flex flex-col gap-0.5 text-start font-mono text-xs">
                {TOKEN_PERMISSIONS.map((p) => (
                  <li key={p}>{p}</li>
                ))}
              </ul>
            </li>
            <li>{t('siteDetail.share.provider.ownDomainPasteStep')}</li>
          </ol>
          <Field label={t('siteDetail.share.provider.ownDomainTokenLabel')}>
            <Input
              type="password"
              value={token}
              dir="ltr"
              spellCheck={false}
              autoComplete="off"
              onChange={(e) => {
                setToken(e.target.value);
                setLocalError(null);
              }}
              onKeyDown={(e) => {
                if (e.key === 'Enter' && token.trim()) void connect();
              }}
            />
          </Field>
          <Hint>
            {t(ownDomainTokenHintKey(status))}
          </Hint>
          <Button
            variant="primary"
            className="w-full"
            busy={busy}
            disabled={!token.trim() || !canConnectOwnDomain(status)}
            onClick={() => void connect()}
          >
            {t('siteDetail.share.provider.ownDomainConnect')}
          </Button>
        </div>
      ) : (
        <>
          <Field label={t('siteDetail.share.provider.ownDomainNameLabel')}>
            <div className="field field-within field-ring flex h-[38px] items-stretch overflow-hidden p-px rounded-md bg-background/60">
              {!useRoot && <Input
                value={label}
                autoFocus
                dir="ltr"
                spellCheck={false}
                autoComplete="off"
                placeholder="demo"
                onChange={(e) => {
                  setLabel(e.target.value);
                  clearError();
                  setLocalError(null);
                }}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') start();
                }}
                aria-invalid={label !== '' && !check.ok}
                bare
              />}
              <Dropdown
                bare
                dir="ltr"
                value={zoneName}
                ariaLabel={t('siteDetail.share.provider.ownDomainZoneLabel')}
                onChange={setZoneName}
                className={
                  useRoot
                    ? 'w-full bg-surface/60 font-mono text-xs text-text-secondary'
                    : 'max-w-[55%] shrink-0 border-s border-input bg-surface/60 font-mono text-xs text-text-secondary'
                }
                options={(zones ?? []).map((z) => ({ value: z.name, label: useRoot ? z.name : `.${z.name}` }))}
              />
            </div>
          </Field>
          <Toggle
            label={t('siteDetail.share.provider.ownDomainUseRoot')}
            checked={useRoot}
            onChange={(next) => {
              setUseRoot(next);
              clearError();
              setLocalError(null);
            }}
          />
          <Hint>
            {useRoot
              ? t('siteDetail.share.provider.ownDomainRootHint', { url: `https://${zoneName}` })
              : label !== '' && !check.ok
              ? t(`siteDetail.share.provider.ownDomainInvalid.${check.reason}`)
              : hostname
                ? t('siteDetail.share.preview', { url: `https://${hostname}` })
                : t('siteDetail.share.provider.ownDomainNameHint')}
          </Hint>
          {passwordFields}
          {durationField}
          {!requireAuth && <Hint>{t('siteDetail.share.publicWarning')}</Hint>}
        </>
      )}

      {shownError && (
        <Callout tone="danger" role="alert" title={t('siteDetail.share.errorTitle')}>
          <ShareErrorText text={shownError} />
        </Callout>
      )}

      {status?.connected &&
        startArea(
          canStart,
          start,
          <Button variant="primary" className="w-full" disabled={!canStart || building} onClick={() => start()}>
            {t('siteDetail.share.startButton')}
          </Button>,
        )}
    </div>
  );
}
