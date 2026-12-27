/**
 * Files → "+" → FTP / FTPS or S3-compatible storage: add or change a storage connection. The
 * password (S3: the secret key) goes to the system keyring (files.storage.save), never to a file;
 * left empty it is asked when connecting. Plain FTP and plain HTTP are allowed but say plainly
 * that nothing is encrypted.
 *
 * Both forms run in the order one fills them: where, how it is protected, the sign-in, then the
 * name and start folder; what few people need sits under Advanced. A field's problem is said under
 * that field, what envkitd refused above the buttons.
 */
import { useEffect, useRef, useState, type FormEvent } from 'react';
import { useTranslation } from 'react-i18next';
import type { FtpTls, StorageConn, StorageKind } from '@shared/files';
import { Modal } from '@/components/ui/Modal';
import { PasswordInput } from '@/components/ui/PasswordInput';
import { Combobox } from '@/components/ui/Combobox';
import { ChoiceList, FormAdvanced, FormFooter, FormSection } from '@/components/ui/form';
import { Button, Callout, Field, Input, Toggle } from '@/components/ui/primitives';
import { envkit } from '@/lib/envkit';
import { loadSiloSettings } from '@/lib/silo';
import { ProviderPicker } from './ProviderPicker';
import { cleanS3Host, isLoopback, localS3Port, presetInfo, r2Account, type S3Preset } from './s3-presets';
import { hostError, onlyErrors, portError, validHost, type StorageErrors, type StorageField } from './storage-form';

/** EnvKit's MinIO / SILO API port from config (null: neither is set up). */
async function ownS3Port(): Promise<number | null> {
  const [minio, silo] = await Promise.all([envkit.minio.getSettings().catch(() => null), loadSiloSettings(envkit.silo).catch(() => ({ info: null, settings: null }))]);
  return localS3Port(silo.info, minio, silo.settings)?.port ?? null;
}

const errText = (e: unknown) => (e instanceof Error ? e.message : e && typeof e === 'object' && 'message' in e ? String((e as { message?: unknown }).message ?? '') : String(e));

/** The port a connection uses when none is typed. */
export function defaultPort(kind: StorageKind, tls: FtpTls, http = false): number {
  if (kind === 's3') return http ? 80 : 443;
  return tls === 'implicit' ? 990 : 21;
}

/** A host as typed: ftp:// and a trailing slash dropped. */
export function cleanHost(h: string): string {
  return h
    .trim()
    .replace(/^ftps?:\/\//i, '')
    .replace(/\/+$/, '');
}

export interface StorageEditorProps {
  /** null: a new connection. */
  conn: StorageConn | null;
  kind: StorageKind;
  onClose: () => void;
  onSaved: (c: StorageConn) => void;
}

export function StorageEditor(p: StorageEditorProps) {
  return p.kind === 's3' ? <S3Editor {...p} /> : <FtpEditor {...p} />;
}

/** The problems next to the fields: shown on Save, each gone once its field changes. */
function useFieldErrors() {
  const { t } = useTranslation();
  const [errors, setErrors] = useState<StorageErrors>({});
  const formRef = useRef<HTMLFormElement>(null);
  return {
    formRef,
    /** The message for a `Field` (null: fine). */
    of: (f: StorageField) => (errors[f] ? t(`files.store.err.${errors[f]}`) : null),
    clear: (f: StorageField) => setErrors((e) => (e[f] ? { ...e, [f]: undefined } : e)),
    /** Shows them and puts the caret in the first one; true when there are none. */
    check: (e: StorageErrors) => {
      const found = onlyErrors(e);
      setErrors(found);
      if (Object.keys(found).length === 0) return true;
      window.setTimeout(() => formRef.current?.querySelector<HTMLElement>('[aria-invalid="true"]')?.focus(), 0);
      return false;
    },
  };
}

const digits = (v: string) => v.replace(/\D/g, '').slice(0, 5);

function FtpEditor({ conn, kind, onClose, onSaved }: StorageEditorProps) {
  const { t } = useTranslation();
  const [name, setName] = useState(conn?.name ?? '');
  const [host, setHost] = useState(conn?.host ?? '');
  const [port, setPort] = useState(conn?.port ? String(conn.port) : '');
  const [user, setUser] = useState(conn?.user ?? '');
  const [root, setRoot] = useState(conn?.root ?? '');
  const [tls, setTls] = useState<FtpTls>(conn?.tls ?? 'explicit');
  const [passive, setPassive] = useState(conn?.passive ?? true);
  const [password, setPassword] = useState('');
  const [forget, setForget] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const errs = useFieldErrors();
  const saved = !!conn?.hasSecret;

  // Something a stray click outside would lose. In a new connection the choices alone are not.
  const typed =
    name !== (conn?.name ?? '') || host !== (conn?.host ?? '') || port !== (conn?.port ? String(conn.port) : '') || user !== (conn?.user ?? '') || root !== (conn?.root ?? '') || password !== '';
  const changed = typed || (!!conn && (tls !== conn.tls || passive !== conn.passive || forget));

  const save = async () => {
    const h = cleanHost(host);
    if (!errs.check({ host: hostError(h), port: portError(port) })) return;
    setBusy(true);
    setError(null);
    try {
      const c = await envkit.files!.storage.save(
        { ...(conn ?? {}), id: conn?.id ?? '', kind, name: name.trim() || h, host: h, port: Number(port) || 0, user: user.trim(), root: root.trim(), tls, passive },
        { password: forget ? undefined : password, forgetPassword: forget },
      );
      onSaved(c);
    } catch (e) {
      setError(errText(e));
    } finally {
      setBusy(false);
    }
  };
  const onSubmit = (e: FormEvent) => {
    e.preventDefault();
    if (!busy) void save();
  };

  return (
    <Modal open onClose={onClose} title={conn ? t('files.store.editTitle', { name: conn.name }) : t('files.store.newFtp')} changed={changed} side>
      <form ref={errs.formRef} noValidate className="flex min-h-full flex-col gap-6" onSubmit={onSubmit}>
        <FormSection title={t('files.store.server')}>
          <div className="grid grid-cols-[minmax(0,1fr)_6.5rem] items-start gap-3">
            <Field label={t('files.store.host')} error={errs.of('host')}>
              <Input
                dir="ltr"
                value={host}
                onChange={(e) => {
                  setHost(e.target.value);
                  errs.clear('host');
                }}
                placeholder="ftp.example.com"
                aria-required
                autoFocus={!conn}
                spellCheck={false}
              />
            </Field>
            <Field label={t('files.store.port')} error={errs.of('port')}>
              <Input
                dir="ltr"
                inputMode="numeric"
                value={port}
                placeholder={String(defaultPort(kind, tls))}
                onChange={(e) => {
                  setPort(digits(e.target.value));
                  errs.clear('port');
                }}
              />
            </Field>
          </div>
        </FormSection>
        <FormSection title={t('files.store.security')}>
          <ChoiceList<FtpTls>
            label={t('files.store.security')}
            value={tls}
            onChange={setTls}
            options={(['explicit', 'implicit', 'none'] as const).map((v) => ({ value: v, label: t(`files.store.tls.${v}`), hint: t(`files.store.tlsHint.${v}`) }))}
          />
          {tls === 'none' && (
            <Callout tone="warning" title={t('files.store.plainTitle')}>
              {t('files.store.plainBody')}
            </Callout>
          )}
        </FormSection>
        <FormSection title={t('files.store.signIn')}>
          <div className="grid items-start gap-3 sm:grid-cols-2">
            <Field label={t('files.store.user')}>
              <Input dir="ltr" value={user} onChange={(e) => setUser(e.target.value)} placeholder={t('files.store.anonymous')} spellCheck={false} autoComplete="off" />
            </Field>
            <Field label={saved ? t('files.store.passwordSaved') : t('files.store.password')}>
              <PasswordInput value={password} onChange={(e) => setPassword(e.target.value)} autoComplete="off" disabled={forget} placeholder={saved ? '••••••••' : t('files.store.passwordAsk')} />
            </Field>
          </div>
          {saved && <Toggle label={t('files.store.forget')} checked={forget} onChange={setForget} />}
        </FormSection>
        <FormSection title={t('files.store.nameFolder')}>
          <div className="grid items-start gap-3 sm:grid-cols-2">
            <Field label={t('files.store.name')}>
              <Input value={name} onChange={(e) => setName(e.target.value)} placeholder={cleanHost(host) || 'files.example.com'} maxLength={80} />
            </Field>
            <Field label={t('files.store.root')}>
              <Input dir={root ? 'ltr' : undefined} value={root} onChange={(e) => setRoot(e.target.value)} placeholder={t('files.store.rootHint')} spellCheck={false} />
            </Field>
          </div>
        </FormSection>
        <FormAdvanced title={t('files.store.advanced')} open={!passive}>
          <Toggle label={t('files.store.passive')} checked={passive} onChange={setPassive} />
          <p className="m-0 text-xs text-text-muted">{t('files.store.passiveHint')}</p>
        </FormAdvanced>
        <FormFooter error={error}>
          <Button type="button" onClick={onClose}>
            {t('ssh.cancel')}
          </Button>
          <Button type="submit" variant="primary" busy={busy}>
            {conn ? t('ssh.save') : t('files.store.saveOpen')}
          </Button>
        </FormFooter>
      </form>
    </Modal>
  );
}

function S3Editor({ conn, onClose, onSaved }: StorageEditorProps) {
  const { t } = useTranslation();
  const first = presetInfo(conn?.preset || (conn ? 'custom' : 'aws'));
  const [preset, setPreset] = useState<S3Preset>(first.id);
  const info = presetInfo(preset);
  const [name, setName] = useState(conn?.name ?? '');
  const [region, setRegion] = useState(conn?.region || first.defaultRegion);
  const [account, setAccount] = useState(() => r2Account(conn?.host ?? ''));
  const [host, setHost] = useState(conn && !first.endpoint ? conn.host : first.local ? '127.0.0.1' : '');
  const [port, setPort] = useState(conn?.port ? String(conn.port) : '');
  // The MinIO / SILO preset fills EnvKit's own port (9500, 9510, ...), read from config.
  const [ownPort, setOwnPort] = useState<number | null>(null);
  useEffect(() => {
    let live = true;
    void ownS3Port().then((n) => {
      if (!live) return;
      setOwnPort(n);
      if (n && !conn?.port && first.local) setPort((p) => p || String(n));
    });
    return () => {
      live = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const [http, setHttp] = useState(conn?.insecureHttp ?? !!first.local);
  const [pathStyle, setPathStyle] = useState(conn?.pathStyle ?? first.pathStyle);
  const [user, setUser] = useState(conn?.user ?? '');
  const [root, setRoot] = useState(conn?.root ?? '');
  const [password, setPassword] = useState('');
  const [forget, setForget] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const errs = useFieldErrors();
  const saved = !!conn?.hasSecret;

  const pick = (id: S3Preset) => {
    if (id === preset) return;
    const n = presetInfo(id);
    errs.check({});
    setPreset(id);
    setRegion(n.defaultRegion);
    setPathStyle(n.pathStyle);
    setHttp(!!n.local);
    if (n.local) {
      setHost('127.0.0.1');
      setPort(ownPort ? String(ownPort) : '');
    } else if (n.endpoint) {
      setPort('');
    } else if (info.local) {
      // From MinIO / SILO to Other: this computer was filled in, not typed.
      setHost((h) => (h === '127.0.0.1' ? '' : h));
      setPort((p) => (p === String(ownPort) ? '' : p));
    }
  };
  const typed = cleanS3Host(host);
  const endpoint = info.endpoint ? info.endpoint(region.trim() || info.defaultRegion, account.trim().toLowerCase()) : typed.host;
  const plain = http && !isLoopback(endpoint);

  // Something a stray click outside would lose. In a new connection the provider and what it
  // fills in are not: picking it again costs one click.
  const typedAny =
    name !== (conn?.name ?? '') ||
    user !== (conn?.user ?? '') ||
    root !== (conn?.root ?? '') ||
    password !== '' ||
    account !== r2Account(conn?.host ?? '') ||
    region !== (conn && preset === first.id ? conn.region || first.defaultRegion : info.defaultRegion) ||
    (!info.endpoint && host !== (conn && preset === first.id ? conn.host : info.local ? '127.0.0.1' : '')) ||
    (!info.endpoint && port !== (conn?.port && preset === first.id ? String(conn.port) : info.local && ownPort ? String(ownPort) : ''));
  const changed = typedAny || (!!conn && (preset !== first.id || pathStyle !== (conn.pathStyle ?? first.pathStyle) || http !== (conn.insecureHttp ?? !!first.local) || forget));

  const save = async () => {
    const ok = errs.check({
      account: info.account && !validHost(account.trim()) ? 'account' : undefined,
      host: info.endpoint ? undefined : hostError(endpoint),
      port: info.endpoint ? undefined : portError(port),
      user: user.trim() ? undefined : 'accessKey',
    });
    if (!ok) return;
    setBusy(true);
    setError(null);
    try {
      const c = await envkit.files!.storage.save(
        {
          ...(conn ?? {}),
          id: conn?.id ?? '',
          kind: 's3',
          name: name.trim() || (info.label ? `${info.label}${root.trim() ? ` ${root.trim().replace(/^\/+/, '')}` : ''}` : endpoint),
          host: endpoint,
          port: info.endpoint ? 0 : Number(port) || 0,
          user: user.trim(),
          root: root.trim(),
          preset: conn?.preset?.startsWith('local-') && preset === 'minio' ? conn.preset : preset,
          region: region.trim(),
          pathStyle,
          insecureHttp: info.endpoint ? false : typed.http ?? http,
          tls: 'explicit',
          passive: true,
        },
        { password: forget ? undefined : password, forgetPassword: forget },
      );
      onSaved(c);
    } catch (e) {
      setError(errText(e));
    } finally {
      setBusy(false);
    }
  };

  const onSubmit = (e: FormEvent) => {
    e.preventDefault();
    if (!busy) void save();
  };
  const regions = info.regions.map((r) => ({ value: r }));
  // Where the choices above lead, under the last of them (Other: the endpoint is typed right there).
  const connectsTo =
    info.endpoint && endpoint ? (
      <>
        {t('files.store.s3.endpointIs')}{' '}
        <span className="font-mono" dir="ltr">
          {endpoint}
        </span>
      </>
    ) : null;

  return (
    <Modal open onClose={onClose} title={conn ? t('files.store.editTitle', { name: conn.name }) : t('files.store.newS3')} changed={changed} side>
      <form ref={errs.formRef} noValidate className="flex min-h-full flex-col gap-6" onSubmit={onSubmit}>
        <FormSection title={t('files.store.s3.provider')}>
          <ProviderPicker value={preset} onChange={pick} autoFocus={!conn} />
          {info.account && (
            <Field label={t('files.store.s3.account')} hint={connectsTo} error={errs.of('account')}>
              <Input
                dir="ltr"
                value={account}
                onChange={(e) => {
                  setAccount(e.target.value.trim());
                  errs.clear('account');
                }}
                placeholder="0123456789abcdef0123456789abcdef"
                aria-required
                spellCheck={false}
              />
            </Field>
          )}
          {!info.endpoint && (
            <div className="grid grid-cols-[minmax(0,1fr)_6.5rem] items-start gap-3">
              <Field label={t('files.store.s3.endpoint')} error={errs.of('host')}>
                <Input
                  dir="ltr"
                  value={host}
                  onChange={(e) => {
                    setHost(e.target.value);
                    errs.clear('host');
                  }}
                  placeholder="s3.example.com"
                  aria-required
                  spellCheck={false}
                />
              </Field>
              <Field label={t('files.store.port')} error={errs.of('port')}>
                <Input
                  dir="ltr"
                  inputMode="numeric"
                  value={port}
                  placeholder={String(defaultPort('s3', 'explicit', typed.http ?? http))}
                  onChange={(e) => {
                    setPort(digits(e.target.value));
                    errs.clear('port');
                  }}
                />
              </Field>
            </div>
          )}
          {(!info.endpoint || info.regions.length > 1) && (
            <Field label={t('files.store.s3.region')} hint={connectsTo}>
              <Combobox dir="ltr" value={region} onChange={setRegion} options={regions} placeholder={info.defaultRegion} spellCheck={false} />
            </Field>
          )}
          {!info.endpoint && <Toggle label={t('files.store.s3.http')} checked={typed.http ?? http} onChange={setHttp} disabled={typed.http !== null} />}
          {plain && (
            <Callout tone="warning" title={t('files.store.s3.plainTitle')}>
              {t('files.store.s3.plainBody')}
            </Callout>
          )}
        </FormSection>
        <FormSection title={t('files.store.s3.keys')}>
          {info.keysHint && <p className="m-0 text-xs text-text-muted">{t(info.keysHint)}</p>}
          <Field label={t('files.store.s3.accessKey')} error={errs.of('user')}>
            <Input
              dir="ltr"
              value={user}
              onChange={(e) => {
                setUser(e.target.value);
                errs.clear('user');
              }}
              aria-required
              spellCheck={false}
              autoComplete="off"
            />
          </Field>
          <Field label={saved ? t('files.store.s3.secretSaved') : t('files.store.s3.secret')}>
            <PasswordInput value={password} onChange={(e) => setPassword(e.target.value)} autoComplete="off" disabled={forget} placeholder={saved ? '••••••••' : t('files.store.passwordAsk')} />
          </Field>
          {saved && <Toggle label={t('files.store.forget')} checked={forget} onChange={setForget} />}
        </FormSection>
        <FormSection title={t('files.store.s3.nameBucket')}>
          <div className="grid items-start gap-3 sm:grid-cols-2">
            <Field label={t('files.store.name')}>
              <Input value={name} onChange={(e) => setName(e.target.value)} placeholder={info.label || endpoint || 's3.example.com'} maxLength={80} />
            </Field>
            <Field label={t('files.store.s3.bucket')}>
              <Input dir={root ? 'ltr' : undefined} value={root} onChange={(e) => setRoot(e.target.value)} placeholder={t('files.store.s3.bucketHint')} spellCheck={false} />
            </Field>
          </div>
        </FormSection>
        <FormAdvanced title={t('files.store.advanced')} open={pathStyle !== info.pathStyle}>
          <Toggle label={t('files.store.s3.pathStyle')} checked={pathStyle} onChange={setPathStyle} />
          <p className="m-0 text-xs text-text-muted">{t('files.store.s3.pathStyleHint')}</p>
        </FormAdvanced>
        <FormFooter error={error}>
          <Button type="button" onClick={onClose}>
            {t('ssh.cancel')}
          </Button>
          <Button type="submit" variant="primary" busy={busy}>
            {conn ? t('ssh.save') : t('files.store.saveOpen')}
          </Button>
        </FormFooter>
      </form>
    </Modal>
  );
}
