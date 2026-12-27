import { useEffect, useState } from 'react';
import { Trans, useTranslation } from 'react-i18next';
import type { RustfsSettingsSnapshot } from '@shared/ipc';
import { Icon } from '@/components/Icon';
import { Button, Empty, Field, Hint, Input } from '@/components/ui/primitives';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { useSavedForm } from '@/lib/saved-form';
import { useStore } from '@/lib/store';
import { useToast } from '@/lib/toast';
import { ConnectSection } from '@/pages/service/ConnectCard';

const BUCKET_RE = /^[a-z0-9][a-z0-9.-]{1,61}[a-z0-9]$/;

function parsePort(raw: string): number | null {
  const n = Number(raw);
  return Number.isInteger(n) && n >= 1 && n <= 65535 ? n : null;
}

/**
 * RustFS: the Laravel s3-disk values (endpoint, generated access/secret key,
 * bucket) copyable one by one or as a .env block, the console link, and the two
 * ports + the bucket EnvKit creates on start.
 */
export function RustfsSettings() {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const { refresh } = useStore();
  const toast = useToast();
  const [data, setData] = useState<RustfsSettingsSnapshot | null>(null);
  const { form, dirty, set, stored } = useSavedForm(
    data && { port: String(data.port), consolePort: String(data.consolePort), bucket: data.bucket },
    data,
  );

  useEffect(() => {
    void envkit.rustfs.getSettings().then(setData);
  }, []);
  if (!data) return <Empty>{t('svcForms.rustfs.loading')}</Empty>;

  const save = () => {
    const p = parsePort(form.port);
    const c = parsePort(form.consolePort);
    if (p === null || c === null) {
      toast.error(t('svcForms.rustfs.invalidPort'), { reported: false });
      return;
    }
    if (p === c) {
      toast.error(t('svcForms.rustfs.samePorts'), { reported: false });
      return;
    }
    const b = form.bucket.trim();
    if (!BUCKET_RE.test(b)) {
      toast.error(t('svcForms.rustfs.invalidBucket'), { reported: false });
      return;
    }
    void runAction({
      key: 'rustfs-save',
      label: t('svcForms.rustfs.saveLabel'),
      global: true,
      successToast: false,
      run: async () => {
        const next = await envkit.rustfs.saveSettings({ port: p, consolePort: c, bucket: b });
        stored();
        setData(next);
        await refresh();
        toast.success(t('svcForms.rustfs.saved'));
      },
    });
  };

  const openConsole = () =>
    runAction({
      key: 'open-rustfs-console',
      successToast: false,
      run: () => envkit.shell.openExternal(data.consoleUrl),
    });

  return (
    <div className="flex flex-col gap-6">
      <ConnectSection
        fields={[
          { label: 'AWS_ENDPOINT', value: data.endpoint },
          { label: 'AWS_ACCESS_KEY_ID', value: data.accessKey },
          { label: 'AWS_SECRET_ACCESS_KEY', value: data.secretKey, secret: true },
          { label: 'AWS_BUCKET', value: data.bucket },
        ]}
        env={data.env}
      />
      <div>
        <Button size="sm" variant="ghost" onClick={() => void openConsole()}>
          <Icon name="external" size={14} />
          {t('svcForms.rustfs.openConsole')}
        </Button>
      </div>

      <div className="flex flex-col gap-3 border-t border-border/60 pt-5">
        <h3 className="text-sm font-semibold text-foreground">{t('serviceDetail.configuration')}</h3>
        <Field label={t('svcForms.rustfs.port')}>
          <Input className="max-w-40" value={form.port} onChange={(e) => set('port', e.target.value)} inputMode="numeric" />
        </Field>
        <Field label={t('svcForms.rustfs.consolePort')}>
          <Input
            className="max-w-40"
            value={form.consolePort}
            onChange={(e) => set('consolePort', e.target.value)}
            inputMode="numeric"
          />
        </Field>
        <Field label={t('svcForms.rustfs.bucket')}>
          <Input
            className="max-w-64"
            dir="ltr"
            value={form.bucket}
            onChange={(e) => set('bucket', e.target.value)}
            autoComplete="off"
          />
        </Field>
        <Button variant="primary" size="sm" className="w-fit" onClick={save} disabled={!dirty}>
          {t('svcForms.rustfs.save')}
        </Button>
      </div>
      <Hint>
        <Trans i18nKey="svcForms.rustfs.footnote" components={{ code: <code /> }} />
      </Hint>
    </div>
  );
}
