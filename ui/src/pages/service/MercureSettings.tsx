import { useEffect, useState } from 'react';
import { Trans, useTranslation } from 'react-i18next';
import type { MercureSettingsSnapshot } from '@shared/ipc';
import { Icon } from '@/components/Icon';
import { Button, Empty, Field, Hint, IconButton, Input } from '@/components/ui/primitives';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { useSavedForm } from '@/lib/saved-form';
import { useStore } from '@/lib/store';
import { useToast } from '@/lib/toast';
import { useConfirm } from '@/lib/use-confirm';
import { copyText } from '@/lib/clipboard';

interface CopyValue {
  /** The .env key the value goes into — also the field's label. */
  envKey: string;
  value: string;
  secret?: boolean;
}

function CopyField({ field }: { field: CopyValue }) {
  const { t } = useTranslation();
  const toast = useToast();
  const [shown, setShown] = useState(!field.secret);
  const copy = async () => {
    if (await copyText(field.value)) {
      toast.success(t('serviceDetail.connect.copiedField', { field: field.envKey }));
    } else {
      toast.error(t('dbEnv.copyFailed'), { reported: false });
    }
  };
  return (
    <div className="flex min-w-0 flex-col gap-1 rounded-lg bg-background/50 px-3 py-2 ring-1 ring-inset ring-border">
      <span dir="ltr" className="font-mono text-xs text-text-muted">
        {field.envKey}
      </span>
      <div className="flex min-w-0 items-center gap-1">
        <span dir="ltr" className="min-w-0 flex-1 truncate font-mono text-sm text-foreground select-text">
          {shown ? field.value : '••••••••'}
        </span>
        {field.secret && (
          <IconButton
            size="sm"
            className="size-7"
            label={shown ? t('serviceDetail.connect.hide') : t('serviceDetail.connect.show')}
            onClick={() => setShown((v) => !v)}
          >
            <Icon name={shown ? 'eyeOff' : 'eye'} size={13} />
          </IconButton>
        )}
        <IconButton
          size="sm"
          className="size-7"
          label={t('serviceDetail.connect.copy', { field: field.envKey })}
          onClick={() => void copy()}
        >
          <Icon name="copy" size={13} />
        </IconButton>
      </div>
    </div>
  );
}

/**
 * Services → Mercure: the three values a Laravel/Symfony app needs, copyable
 * one by one or as .env lines, plus the hub port and a secret rotation.
 */
export function MercureSettings() {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const { refresh } = useStore();
  const toast = useToast();
  const { confirm, dialog: confirmDialog } = useConfirm();
  const [data, setData] = useState<MercureSettingsSnapshot | null>(null);
  const { form, dirty, set, stored } = useSavedForm(data && { port: String(data.port) }, data);

  const load = async () => setData(await envkit.mercure.getSettings());

  useEffect(() => {
    void load();
  }, []);

  if (!data) return <Empty>{t('svcForms.mercure.loading')}</Empty>;

  const fields: CopyValue[] = [
    { envKey: 'MERCURE_URL', value: data.url },
    { envKey: 'MERCURE_PUBLIC_URL', value: data.publicUrl },
    { envKey: 'MERCURE_JWT_SECRET', value: data.jwtSecret, secret: true },
  ];
  const env = fields.map((f) => `${f.envKey}="${f.value}"`).join('\n');

  const copyEnv = async () => {
    if (await copyText(env)) {
      toast.success(t('dbEnv.copied'));
    } else {
      toast.error(t('dbEnv.copyFailed'), { reported: false });
    }
  };

  const openDebugger = () =>
    runAction({
      key: 'open-mercure-debugger',
      successToast: false,
      run: () => envkit.shell.openExternal(data.debuggerUrl),
    });

  const savePort = () => {
    const n = Number(form.port);
    if (!Number.isInteger(n) || n < 1 || n > 65535) {
      toast.error(t('svcForms.mercure.invalidPort'), { reported: false });
      return;
    }
    void runAction({
      key: 'mercure-save',
      label: t('svcForms.mercure.saveLabel'),
      global: true,
      successToast: false,
      run: async () => {
        const next = await envkit.mercure.saveSettings({ port: n });
        stored();
        setData(next);
        await refresh();
        toast.success(t('svcForms.mercure.saved'));
      },
    });
  };

  const regenerate = async () => {
    const ok = await confirm({
      title: t('svcForms.mercure.regenerateTitle'),
      message: t('svcForms.mercure.regenerateConfirm'),
      confirmLabel: t('svcForms.mercure.regenerate'),
      variant: 'danger',
    });
    if (!ok) return;
    void runAction({
      key: 'mercure-regenerate',
      label: t('svcForms.mercure.regenerateTitle'),
      global: true,
      successToast: false,
      run: async () => {
        setData(await envkit.mercure.saveSettings({ regenerateSecret: true }));
        toast.success(t('svcForms.mercure.regenerated'));
      },
    });
  };

  return (
    <div className="flex flex-col gap-6">
      {confirmDialog}
      <section className="flex flex-col gap-3">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <h3 className="text-sm font-semibold text-foreground">{t('serviceDetail.connect.title')}</h3>
          <div className="flex items-center gap-2">
            <Button size="sm" variant="ghost" onClick={openDebugger}>
              <Icon name="external" size={14} />
              {t('svcForms.mercure.openDebugger')}
            </Button>
            <Button size="sm" variant="ghost" onClick={() => void copyEnv()}>
              <Icon name="copy" size={14} />
              {t('dbEnv.copyEnv')}
            </Button>
          </div>
        </div>
        <div className="grid gap-2 sm:grid-cols-2 xl:grid-cols-3">
          {fields.map((f) => (
            <CopyField key={f.envKey} field={f} />
          ))}
        </div>
        <Hint>
          {data.hostname ? (
            <Trans
              i18nKey="svcForms.mercure.proxyOn"
              values={{ host: data.hostname, port: data.port }}
              components={{ code: <code /> }}
            />
          ) : (
            <Trans
              i18nKey="svcForms.mercure.proxyOff"
              values={{ host: data.defaultHostname }}
              components={{ code: <code /> }}
            />
          )}
        </Hint>
      </section>

      <div className="flex flex-col gap-3 border-t border-border/60 pt-5">
        <h3 className="text-sm font-semibold text-foreground">{t('serviceDetail.configuration')}</h3>
        <Field label={t('svcForms.mercure.port')}>
          <div className="flex items-center gap-2">
            <Input
              className="max-w-32"
              inputMode="numeric"
              value={form.port}
              onChange={(e) => set('port', e.target.value)}
              onKeyDown={(e) => {
                if (e.key === 'Enter') {
                  e.preventDefault();
                  savePort();
                }
              }}
            />
            <Button size="sm" variant="primary" onClick={savePort} disabled={!dirty}>
              {t('svcForms.mercure.saveAndRestart')}
            </Button>
          </div>
        </Field>
        <Field label={t('svcForms.mercure.secret')}>
          <div className="flex flex-wrap items-center gap-2">
            <Button size="sm" variant="danger" onClick={() => void regenerate()}>
              <Icon name="refresh" size={14} />
              {t('svcForms.mercure.regenerate')}
            </Button>
          </div>
        </Field>
        <Hint>
          <Trans
            i18nKey="svcForms.mercure.footnote"
            values={{ issuer: data.issuer }}
            components={{ code: <code /> }}
          />
        </Hint>
      </div>
    </div>
  );
}
