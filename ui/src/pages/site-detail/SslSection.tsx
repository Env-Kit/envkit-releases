import { useEffect, useState } from 'react';
import { PasswordInput } from '@/components/ui/PasswordInput';
import { useTranslation } from 'react-i18next';
import { Badge, Button, Field, Hint, Input, StatusPill, Toggle } from '@/components/ui/primitives';
import { Dropdown } from '@/components/ui/Dropdown';
import { Icon } from '@/components/Icon';
import { useNavigate } from 'react-router-dom';
import { useAction } from '@/lib/action';
import { useStore } from '@/lib/store';
import { rememberSettingsTab } from '@/lib/settings-tab';
import { prettifyError } from '@/lib/pretty-error';
import { envkit } from '@/lib/envkit';
import type { SiteDetail } from '@/lib/types';

/** A hostname is "local" when it's a .test / .localhost dev host (no real cert). */
function isLocalHost(hostname: string): boolean {
  return /\.(test|localhost)$/i.test(hostname) || hostname === 'localhost';
}

/** Suffixes no public CA issues for (acme.rs NON_PUBLIC_SUFFIXES). */
const NON_PUBLIC = ['test', 'localhost', 'local', 'internal', 'lan', 'home.arpa', 'invalid'];

/**
 * A name Let's Encrypt can certify (acme.rs `is_public_name`): has a dot, not under a local-only
 * suffix nor the primary's own local TLD. A `*.` wildcard is judged by its base.
 */
export function isPublicName(name: string, localTld: string): boolean {
  const n = name.trim().toLowerCase().replace(/^\*\./, '');
  if (!n.includes('.') || n.startsWith('.') || n.endsWith('.')) return false;
  return ![...NON_PUBLIC, localTld.toLowerCase()].some((s) => n.endsWith(`.${s}`));
}

/**
 * Production domain + HTTPS for a site. Local .test sites use EnvKit's trusted
 * self-signed cert; to go live on a real domain the user sets it here and then
 * issues a free Let's Encrypt certificate (HTTP-01 or DNS-01). Self-contained so
 * the whole "set a real domain → get SSL" flow lives in one place.
 */
export function SslSection({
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
  const primaryLocal = isLocalHost(detail.hostname);
  // A local primary (shop.test) can still get a certificate for its real-domain aliases: they get
  // their own server block on it, the local names keep EnvKit's certificate.
  const primaryTld = detail.hostname.includes('.') ? detail.hostname.slice(detail.hostname.lastIndexOf('.') + 1) : '';
  const realAliases = primaryLocal
    ? (detail.aliases ?? []).filter((a) => isPublicName(a, primaryTld))
    : [];
  const local = primaryLocal && realAliases.length === 0;
  const navigate = useNavigate();
  const { status: appStatus } = useStore();
  // The badge says what is true: the site's own TLD, and whether this machine trusts EnvKit's CA
  // (the same reading as the Dashboard's "HTTPS is not trusted yet" warning). Unknown = no word.
  const tld = detail.hostname.includes('.') ? detail.hostname.slice(detail.hostname.lastIndexOf('.') + 1) : detail.hostname;
  const caTrusted = appStatus?.ssl ? appStatus.ssl.trusted : null;
  const useLe = detail.ssl?.mode === 'letsencrypt';

  const [email, setEmail] = useState(detail.ssl?.email ?? '');
  const [challenge, setChallenge] = useState<'http-01' | 'dns-01'>(
    detail.ssl?.challenge ?? 'http-01',
  );
  const [provider, setProvider] = useState<'cloudflare' | 'manual'>(
    (detail.ssl?.dns_provider as 'cloudflare' | 'manual') ?? 'manual',
  );
  const [token, setToken] = useState('');
  const [staging, setStaging] = useState(false);
  const [log, setLog] = useState<string[]>([]);

  useEffect(() => {
    const off = envkit.sitesActions.onLeProgress(({ name: n, message }) => {
      if (n === name) setLog((prev) => [...prev, message]);
    });
    return off;
  }, [name]);

  const status = detail.ssl?.status;
  const expires = detail.ssl?.expires_at
    ? new Date(detail.ssl.expires_at).toLocaleDateString()
    : null;

  const setMode = (le: boolean) =>
    runAction({
      key: `ssl-mode-${name}`,
      label: t('siteDetail.ssl.title'),
      // The toggle shows the outcome; "Production domain & HTTPS completed" read as if a
      // certificate had been issued (envkit-releases#256). Errors still name the section.
      startToast: false,
      successToast: false,
      run: async () => {
        await envkit.sitesActions.setSsl(name, { mode: le ? 'letsencrypt' : 'local' });
        await onSaved();
      },
    });

  const issue = () =>
    runAction({
      key: `ssl-issue-${name}`,
      label: t('siteDetail.ssl.issue'),
      run: async () => {
        setLog([]);
        await envkit.sitesActions.issueLetsEncrypt(name, {
          challenge,
          email: email.trim() || undefined,
          dnsProvider: challenge === 'dns-01' ? provider : undefined,
          cloudflareToken: provider === 'cloudflare' ? token.trim() || undefined : undefined,
          staging,
        });
        await onSaved();
      },
    });

  return (
    <div className="flex flex-col gap-3 border-t border-border/60 pt-4">
      <div className="flex items-center gap-2">
        <Icon name="shield" size={15} />
        <h3 className="text-sm font-semibold text-foreground">{t('siteDetail.ssl.title')}</h3>
        {local ? (
          <>
            <Badge tone="muted">
              <bdi dir="ltr">{t('siteDetail.ssl.localBadge', { tld })}</bdi>
            </Badge>
            {caTrusted === true && <Badge tone="primary">{t('siteDetail.ssl.caTrusted')}</Badge>}
            {caTrusted === false && <Badge tone="warning">{t('siteDetail.ssl.caNotTrusted')}</Badge>}
          </>
        ) : status === 'issued' ? (
          <StatusPill state="running">{t('siteDetail.ssl.issued')}</StatusPill>
        ) : status === 'pending' ? (
          <StatusPill state="starting">{t('siteDetail.ssl.pending')}</StatusPill>
        ) : status === 'error' ? (
          <StatusPill state="error">{t('siteDetail.ssl.error')}</StatusPill>
        ) : (
          <Badge tone="muted">{t('siteDetail.ssl.realBadge')}</Badge>
        )}
      </div>

      {local ? (
        <>
          <Hint>{t('siteDetail.ssl.localOnly', { tld })}</Hint>
          {caTrusted === false && (
            <div>
              <Button
                size="sm"
                variant="outline"
                onClick={() => {
                  rememberSettingsTab('https');
                  navigate('/settings');
                }}
              >
                {t('siteDetail.ssl.openHttpsSettings')}
              </Button>
            </div>
          )}
        </>
      ) : (
        <>
          {realAliases.length > 0 && (
            <Hint>
              <bdi dir="ltr">
                {t('siteDetail.ssl.aliasCovers', {
                  names: realAliases.join(', '),
                  host: detail.hostname,
                })}
              </bdi>
            </Hint>
          )}
          <Toggle
            label={t('siteDetail.ssl.useLetsEncrypt')}
            checked={useLe}
            onChange={(v) => void setMode(v)}
          />
          {useLe && (
            <div className="flex flex-col gap-2">
              <Field label={t('siteDetail.ssl.email')}>
                <Input
                  value={email}
                  placeholder="you@example.com"
                  onChange={(e) => setEmail(e.target.value)}
                />
              </Field>
              <Field label={t('siteDetail.ssl.challenge')}>
                <Dropdown
                  value={challenge}
                  options={[
                    { value: 'http-01', label: t('siteDetail.ssl.http01') },
                    { value: 'dns-01', label: t('siteDetail.ssl.dns01') },
                  ]}
                  onChange={(v) => setChallenge(v as 'http-01' | 'dns-01')}
                />
              </Field>
              {challenge === 'dns-01' && (
                <>
                  <Field label={t('siteDetail.ssl.dnsProvider')}>
                    <Dropdown
                      value={provider}
                      options={[
                        { value: 'manual', label: t('siteDetail.ssl.manual') },
                        { value: 'cloudflare', label: 'Cloudflare' },
                      ]}
                      onChange={(v) => setProvider(v as 'cloudflare' | 'manual')}
                    />
                  </Field>
                  {provider === 'cloudflare' && (
                    <Field label={t('siteDetail.ssl.cfToken')}>
                      <PasswordInput
                        value={token}
                        onChange={(e) => setToken(e.target.value)}
                      />
                    </Field>
                  )}
                </>
              )}
              <Toggle
                label={t('siteDetail.ssl.staging')}
                checked={staging}
                onChange={setStaging}
              />
              <div>
                <Button variant="primary" size="sm" onClick={() => void issue()}>
                  <Icon name="shield" size={14} />
                  <span>{t('siteDetail.ssl.issue')}</span>
                </Button>
              </div>
              {detail.ssl?.last_error && (
                <p className="text-xs text-danger" title={detail.ssl.last_error}>
                  {prettifyError(detail.ssl.last_error)}
                </p>
              )}
              {expires && (
                <p className="text-xs text-text-muted">
                  {t('siteDetail.ssl.expires', { date: expires })}
                </p>
              )}
              {log.length > 0 && (
                <pre className="selectable max-h-40 overflow-auto rounded border border-border/60 bg-background/60 p-2 text-xs whitespace-pre-wrap">
                  {log.join('\n')}
                </pre>
              )}
              <Hint>{t('siteDetail.ssl.note')}</Hint>
            </div>
          )}
        </>
      )}
    </div>
  );
}
