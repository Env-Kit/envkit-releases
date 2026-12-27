import { useEffect, useState } from 'react';
import { Trans, useTranslation } from 'react-i18next';
import type { ValkeySettingsSnapshot } from '@shared/ipc';
import { Button, Empty, Field, Hint, Input } from '@/components/ui/primitives';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { useSavedForm } from '@/lib/saved-form';
import { useStore } from '@/lib/store';
import { useToast } from '@/lib/toast';
import { ConnectSection } from '@/pages/service/ConnectCard';

/** Valkey: how to connect (Laravel's redis connection) + its port. */
export function ValkeySettings() {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const { refresh } = useStore();
  const toast = useToast();
  const [data, setData] = useState<ValkeySettingsSnapshot | null>(null);
  const { form, set, stored } = useSavedForm(data && { port: String(data.port) }, data);

  useEffect(() => {
    void envkit.valkey.getSettings().then(setData);
  }, []);
  if (!data) return <Empty>{t('svcForms.valkey.loading')}</Empty>;

  const env = `REDIS_CLIENT=phpredis\nREDIS_HOST=${data.host}\nREDIS_PORT=${data.port}\nREDIS_PASSWORD=null`;
  return (
    <div className="flex flex-col gap-6">
      <ConnectSection
        fields={[
          { label: t('dbEnv.host'), value: data.host },
          { label: t('serviceDetail.connect.port'), value: String(data.port) },
        ]}
        env={env}
      />
      <div className="flex flex-col gap-3">
        <Field label={t('svcForms.valkey.port')}>
          <Input className="max-w-40" value={form.port} onChange={(e) => set('port', e.target.value)} inputMode="numeric" />
        </Field>
        <Button
          busy={isBusy('valkey-save')}
          variant="primary"
          size="sm"
          className="w-fit"
          onClick={() =>
            runAction({
              key: 'valkey-save',
              label: t('svcForms.valkey.saveLabel'),
              global: true,
              successToast: false,
              run: async () => {
                const next = await envkit.valkey.saveSettings({ port: Number(form.port) || data.port });
                stored();
                setData(next);
                await refresh();
                toast.success(t('svcForms.valkey.saved'));
              },
            })
          }
        >
          {t('svcForms.valkey.save')}
        </Button>
      </div>
      <Hint>
        <Trans i18nKey="svcForms.valkey.footnote" components={{ code: <code /> }} />
      </Hint>
    </div>
  );
}
