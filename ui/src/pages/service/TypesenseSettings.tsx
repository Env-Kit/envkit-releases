import { useEffect, useState } from 'react';
import { Trans, useTranslation } from 'react-i18next';
import type { TypesenseSettingsSnapshot } from '@shared/ipc';
import { Button, Empty, Field, Hint, Input } from '@/components/ui/primitives';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { useSavedForm } from '@/lib/saved-form';
import { useConfirm } from '@/lib/use-confirm';
import { useStore } from '@/lib/store';
import { useToast } from '@/lib/toast';
import { ConnectSection } from '@/pages/service/ConnectCard';

/**
 * Typesense: the local admin API key (copyable, for TYPESENSE_API_KEY), the
 * Laravel Scout .env block, and the two ports it binds.
 */
export function TypesenseSettings() {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const { refresh } = useStore();
  const toast = useToast();
  const { confirm, dialog } = useConfirm();
  const [data, setData] = useState<TypesenseSettingsSnapshot | null>(null);
  const { form, set, stored } = useSavedForm(
    data && { port: String(data.port), peeringPort: String(data.peeringPort) },
    data,
  );

  useEffect(() => {
    void envkit.typesense.getSettings().then(setData);
  }, []);
  if (!data) return <Empty>{t('svcForms.typesense.loading')}</Empty>;

  const env =
    `SCOUT_DRIVER=typesense\nTYPESENSE_API_KEY=${data.apiKey}\n` +
    `TYPESENSE_HOST=${data.host}\nTYPESENSE_PORT=${data.port}\nTYPESENSE_PROTOCOL=http`;

  const regenerate = async () => {
    const ok = await confirm({
      title: t('svcForms.typesense.regenerateTitle'),
      message: t('svcForms.typesense.regenerateMessage'),
      confirmLabel: t('svcForms.typesense.regenerateConfirm'),
      variant: 'danger',
    });
    if (!ok) return;
    await runAction({
      key: 'typesense-regenerate-key',
      label: t('svcForms.typesense.regenerate'),
      global: true,
      successToast: false,
      run: async () => {
        setData(await envkit.typesense.saveSettings({ regenerateApiKey: true }));
        await refresh();
        toast.success(t('svcForms.typesense.regenerated'));
      },
    });
  };

  return (
    <div className="flex flex-col gap-6">
      {dialog}
      <ConnectSection
        fields={[
          { label: t('dbEnv.host'), value: data.host },
          { label: t('serviceDetail.connect.port'), value: String(data.port) },
          { label: t('serviceDetail.connect.apiKey'), value: data.apiKey, secret: true },
        ]}
        env={env}
      />
      <div className="flex flex-col gap-3">
        <Field label={t('svcForms.typesense.port')}>
          <Input className="max-w-40" value={form.port} onChange={(e) => set('port', e.target.value)} inputMode="numeric" />
        </Field>
        <Field label={t('svcForms.typesense.peeringPort')}>
          <Input
            className="max-w-40"
            value={form.peeringPort}
            onChange={(e) => set('peeringPort', e.target.value)}
            inputMode="numeric"
          />
        </Field>
        <div className="flex flex-wrap gap-2">
          <Button
            busy={isBusy('typesense-save')}
            variant="primary"
            size="sm"
            onClick={() =>
              runAction({
                key: 'typesense-save',
                label: t('svcForms.typesense.saveLabel'),
                global: true,
                successToast: false,
                run: async () => {
                  const next = await envkit.typesense.saveSettings({
                    port: Number(form.port) || data.port,
                    peeringPort: Number(form.peeringPort) || data.peeringPort,
                  });
                  stored();
                  setData(next);
                  await refresh();
                  toast.success(t('svcForms.typesense.saved'));
                },
              })
            }
          >
            {t('svcForms.typesense.save')}
          </Button>
          <Button size="sm" variant="ghost" onClick={() => void regenerate()}>
            {t('svcForms.typesense.regenerate')}
          </Button>
        </div>
      </div>
      <Hint>
        <Trans i18nKey="svcForms.typesense.footnote" components={{ code: <code /> }} />
      </Hint>
    </div>
  );
}
