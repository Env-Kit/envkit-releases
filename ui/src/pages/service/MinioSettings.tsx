import { useEffect, useState, type ReactNode } from 'react';
import { Trans, useTranslation } from 'react-i18next';
import { Button, Empty, Field, Hint, IconButton, Input } from '@/components/ui/primitives';
import { Icon } from '@/components/Icon';
import { useAction } from '@/lib/action';
import { useDirtyFlag } from '@/lib/dirty-guard';
import { envkit } from '@/lib/envkit';
import { loadSiloSettings } from '@/lib/silo';
import { useToast } from '@/lib/toast';
import { useConfirm } from '@/lib/use-confirm';
import { useStore } from '@/lib/store';
import type { S3SwitchOutcome, SiloInfo } from '@shared/ipc';
import { copyText } from '@/lib/clipboard';
import { BROWSE_BUCKETS_FEATURE_ID, canBrowseBuckets, useBrowseBuckets } from '@/lib/browse-buckets';
import { useSeenFeature } from '@/lib/seen-feature';

type MinioData = Awaited<ReturnType<typeof envkit.minio.getSettings>>;
type S3Server = 'minio' | 'silo';

function CredRow({
  label,
  value,
  secret,
  revealed,
  onCopy,
  copyAria,
  extra,
}: {
  label: string;
  value: string;
  secret?: boolean;
  revealed?: boolean;
  onCopy: () => void;
  copyAria: string;
  extra?: ReactNode;
}) {
  const shown = secret && !revealed ? '••••••••••' : value;
  return (
    <div className="flex items-center justify-between gap-3 py-1.5">
      <span className="shrink-0 text-xs text-text-muted">{label}</span>
      <div className="flex min-w-0 items-center gap-1">
        <span className="truncate font-mono text-sm" dir="ltr">
          {shown}
        </span>
        {extra}
        <IconButton className="size-7" aria-label={copyAria} onClick={onCopy}>
          <Icon name="copy" />
        </IconButton>
      </div>
    </div>
  );
}

/**
 * Endpoint, credentials and public buckets for MinIO or SILO (same S3 API, same
 * root credentials, same bucket-policy call). `server="silo"` also carries the
 * "Switch back to MinIO" action; MinIO's page carries a quiet "Switch to SILO"
 * section at the bottom, shown only where SILO can run.
 */
export function MinioSettings({ server = 'minio' }: { server?: S3Server }) {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const toast = useToast();
  const { refresh } = useStore();
  const { confirm, dialog } = useConfirm();
  const [data, setData] = useState<MinioData | null>(null);
  const [silo, setSilo] = useState<SiloInfo | null>(null);
  // SILO's page can open while only a version folder is on disk (no manifest
  // record / binary yet, so services.silo doesn't exist and its settings read
  // throws). Show that state instead of asking for settings that aren't there.
  const [siloMissing, setSiloMissing] = useState(false);
  const [newBucket, setNewBucket] = useState('');
  useDirtyFlag(newBucket.trim() !== '', () => setNewBucket(''));
  const [showSecret, setShowSecret] = useState(false);
  const browseBuckets = useBrowseBuckets();
  const bucketsFeature = useSeenFeature(BROWSE_BUCKETS_FEATURE_ID);
  const api = server === 'silo' ? envkit.silo : envkit.minio;
  const ns = server === 'silo' ? 'svcForms.silo' : 'svcForms.minio';

  const load = async () => {
    if (server === 'silo') {
      const { info, settings } = await loadSiloSettings(envkit.silo);
      setSilo(info);
      setSiloMissing(settings === null);
      if (settings) setData(settings);
      return;
    }
    const [settings, info] = await Promise.all([api.getSettings(), envkit.silo.info().catch(() => null)]);
    setData(settings);
    setSilo(info);
  };

  useEffect(() => {
    void load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [server]);

  if (server === 'silo' && siloMissing) return <Empty>{t('svcForms.silo.notInstalled')}</Empty>;
  if (!data) return <Empty>{t(`${ns}.loading`)}</Empty>;

  const buckets = data.publicBuckets;
  const apiUrl = `http://127.0.0.1:${data.port}`;
  const consoleUrl = `http://127.0.0.1:${data.consolePort}`;

  const copy = (value: string) =>
    runAction({
      key: 'minio-copy',
      successToast: false,
      run: async () => {
        if (await copyText(value)) {
          toast.success(t('svcForms.minio.copied'));
        } else {
          toast.error(t('dbEnv.copyFailed'), { reported: false });
        }
      },
    });

  const openConsole = () =>
    runAction({
      key: 'open-minio-console',
      successToast: false,
      run: () => envkit.shell.openExternal(consoleUrl),
    });

  const save = (next: string[]) =>
    runAction({
      key: 'minio-save-buckets',
      label: t('svcForms.minio.saveLabel'),
      global: true,
      run: async () => {
        const result = await api.saveSettings({ publicBuckets: next });
        setData((prev) => (prev ? { ...prev, publicBuckets: result.publicBuckets } : prev));
        const failed = result.applied.filter((r) => r.outcome === 'failed');
        if (failed.length > 0) {
          toast.error(t(`${ns}.applyFailed`, { buckets: failed.map((f) => f.bucket).join(', ') }));
        } else {
          toast.success(t('svcForms.minio.saved'));
        }
      },
    });

  const addBucket = () => {
    const name = newBucket.trim();
    if (!name) return;
    // Same charset the engine persists — S3 names are 3–63 chars, lowercase.
    if (!/^[a-z0-9][a-z0-9.-]{1,61}[a-z0-9]$/.test(name)) {
      toast.error(t('svcForms.minio.invalidName'), { reported: false });
      return;
    }
    if (buckets.includes(name)) {
      setNewBucket('');
      return;
    }
    setNewBucket('');
    void save([...buckets, name]);
  };

  const removeBucket = (name: string) => {
    void save(buckets.filter((b) => b !== name));
  };

  const reportSwitch = (r: S3SwitchOutcome, okKey: string, stayedKey: string) => {
    if (r.ok) {
      toast.success(t(okKey));
    } else if (r.rolledBack === false) {
      toast.error(
        t('svcForms.silo.rollbackFailed', {
          error: r.error ?? '',
          name: r.from === 'minio' ? 'MinIO' : 'SILO',
          rollback: r.rollbackError ?? '',
        }),
      );
    } else {
      toast.error(t(stayedKey, { error: r.error ?? '' }));
    }
  };

  const switchServer = async (to: S3Server) => {
    const toSilo = to === 'silo';
    const ok = await confirm({
      title: t(toSilo ? 'svcForms.minio.switchTitle' : 'svcForms.silo.switchBackTitle'),
      message: t(toSilo ? 'svcForms.minio.switchConfirm' : 'svcForms.silo.switchBackConfirm'),
      confirmLabel: t('svcForms.minio.switchConfirmLabel'),
    });
    if (!ok) return;
    await runAction({
      key: toSilo ? 'minio-switch-to-silo' : 'silo-switch-to-minio',
      label: t(toSilo ? 'svcForms.minio.switching' : 'svcForms.silo.switchingBack'),
      global: true,
      successToast: false,
      run: async () => {
        const r = toSilo ? await envkit.silo.switchToSilo() : await envkit.silo.switchToMinio();
        reportSwitch(
          r,
          toSilo ? 'svcForms.minio.switched' : 'svcForms.silo.switchedBack',
          toSilo ? 'svcForms.minio.switchFailed' : 'svcForms.silo.switchBackFailed',
        );
        await refresh();
        await load();
      },
    });
  };

  // MinIO's page: the quiet way in. Never shown where SILO can't run (macOS < 13).
  const offerSwitchToSilo = server === 'minio' && silo?.supported && silo.minioInstalled && !silo.replacesMinio;
  const minioReplaced = server === 'minio' && silo?.replacesMinio;
  const offerSwitchBack = server === 'silo' && silo?.replacesMinio;

  return (
    <div className="flex flex-col gap-5">
      <div className="flex flex-col gap-2">
        <div className="flex items-center justify-between gap-2">
          <h3 className="text-sm font-semibold text-foreground">
            {t('svcForms.minio.credentials')}
          </h3>
          <div className="flex flex-wrap items-center gap-2">
            {canBrowseBuckets(server) && (
              <Button
                size="sm"
                onClick={() => {
                  bucketsFeature.markSeen();
                  void browseBuckets(server);
                }}
              >
                <Icon name="box" />
                {t('files.store.browseBuckets')}
              </Button>
            )}
            <Button size="sm" variant="primary" onClick={openConsole}>
              <Icon name="external" />
              {t('svcForms.minio.openConsole')}
            </Button>
          </div>
        </div>
        <div className="rounded-md border border-border bg-surface/40 px-3 py-1">
          <CredRow
            label={t('svcForms.minio.apiEndpoint')}
            value={apiUrl}
            onCopy={() => copy(apiUrl)}
            copyAria={t('svcForms.minio.copyValue', { label: t('svcForms.minio.apiEndpoint') })}
          />
          <CredRow
            label={t('svcForms.minio.consoleUrl')}
            value={consoleUrl}
            onCopy={() => copy(consoleUrl)}
            copyAria={t('svcForms.minio.copyValue', { label: t('svcForms.minio.consoleUrl') })}
          />
          <CredRow
            label={t('svcForms.minio.user')}
            value={data.accessKey}
            onCopy={() => copy(data.accessKey)}
            copyAria={t('svcForms.minio.copyValue', { label: t('svcForms.minio.user') })}
          />
          <CredRow
            label={t('svcForms.minio.password')}
            value={data.secretKey}
            secret
            revealed={showSecret}
            onCopy={() => copy(data.secretKey)}
            copyAria={t('svcForms.minio.copyValue', { label: t('svcForms.minio.password') })}
            extra={
              <Button size="sm" onClick={() => setShowSecret((v) => !v)}>
                {showSecret ? t('svcForms.common.hide') : t('svcForms.common.show')}
              </Button>
            }
          />
        </div>
      </div>

      <Field label={t('svcForms.minio.addBucket')}>
        <div className="flex max-w-md items-center gap-2">
          <Input
            controlSize="sm"
            className="min-w-0 flex-1"
            value={newBucket}
            onChange={(e) => setNewBucket(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter') {
                e.preventDefault();
                addBucket();
              }
            }}
            placeholder={t('svcForms.minio.bucketPlaceholder')}
            autoComplete="off"
          />
          <Button size="sm" variant="primary" className="shrink-0" onClick={addBucket}>
            {t('svcForms.minio.makePublic')}
          </Button>
        </div>
      </Field>

      {buckets.length === 0 ? (
        <Empty>{t('svcForms.minio.empty')}</Empty>
      ) : (
        <div className="flex flex-col gap-2">
          {buckets.map((bucket) => (
            <div
              key={bucket}
              className="flex items-center justify-between gap-2 rounded-md border border-border bg-surface/40 px-3 py-2"
            >
              <span className="font-mono text-sm">{bucket}</span>
              <IconButton
                tone="danger"
                label={t('svcForms.minio.removeAria', { bucket })}
                onClick={() => removeBucket(bucket)}
              >
                <Icon name="dismiss" />
              </IconButton>
            </div>
          ))}
        </div>
      )}

      <Hint>
        <Trans i18nKey="svcForms.minio.footnote" components={{ code: <code /> }} />
      </Hint>

      {minioReplaced && <Hint>{t('svcForms.minio.replacedBySilo')}</Hint>}

      {offerSwitchBack && (
        <div className="flex flex-col gap-2 border-t border-border/60 pt-4">
          <Hint>{t('svcForms.silo.replacesMinio')}</Hint>
          <div>
            <Button size="sm" variant="ghost" onClick={() => void switchServer('minio')}>
              {t('svcForms.silo.switchBack')}
            </Button>
          </div>
        </div>
      )}

      {offerSwitchToSilo && (
        <div className="flex flex-col gap-2 border-t border-border/60 pt-4">
          <h3 className="text-sm font-semibold text-foreground">{t('svcForms.minio.siloTitle')}</h3>
          <Hint>{t('svcForms.minio.siloHint')}</Hint>
          <div>
            <Button size="sm" variant="ghost" onClick={() => void switchServer('silo')}>
              {t('svcForms.minio.switchToSilo')}
            </Button>
          </div>
        </div>
      )}
      {dialog}
    </div>
  );
}
