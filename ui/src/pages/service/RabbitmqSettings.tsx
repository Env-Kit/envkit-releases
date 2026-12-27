import { useEffect, useState } from 'react';
import { Trans, useTranslation } from 'react-i18next';
import type { RabbitmqSettingsSnapshot } from '@shared/ipc';
import { Icon } from '@/components/Icon';
import { Button, Empty, Field, Hint, Input } from '@/components/ui/primitives';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { useSavedForm } from '@/lib/saved-form';
import { useStore } from '@/lib/store';
import { useToast } from '@/lib/toast';
import { ConnectSection } from '@/pages/service/ConnectCard';

function parsePort(raw: string, max = 65535): number | null {
  const n = Number(raw);
  return Number.isInteger(n) && n >= 1 && n <= max ? n : null;
}

/**
 * RabbitMQ (Windows, #106): the connection values for an app's .env, the
 * management UI link, and the AMQP + management ports.
 */
export function RabbitmqSettings() {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const { refresh } = useStore();
  const toast = useToast();
  const [data, setData] = useState<RabbitmqSettingsSnapshot | null>(null);
  const { form, dirty, set, stored } = useSavedForm(
    data && { port: String(data.port), managementPort: String(data.managementPort) },
    data,
  );

  useEffect(() => {
    void envkit.rabbitmq.getSettings().then(setData);
  }, []);
  if (!data) return <Empty>{t('svcForms.rabbitmq.loading')}</Empty>;

  const save = () => {
    // RabbitMQ also takes the AMQP port + 20000 (its inter-node port).
    const p = parsePort(form.port, 45535);
    const m = parsePort(form.managementPort);
    if (p === null || m === null) {
      toast.error(t('svcForms.rabbitmq.invalidPort'), { reported: false });
      return;
    }
    if (p === m) {
      toast.error(t('svcForms.rabbitmq.samePorts'), { reported: false });
      return;
    }
    void runAction({
      key: 'rabbitmq-save',
      label: t('svcForms.rabbitmq.saveLabel'),
      global: true,
      successToast: false,
      run: async () => {
        const next = await envkit.rabbitmq.saveSettings({ port: p, managementPort: m });
        stored();
        setData(next);
        await refresh();
        toast.success(t('svcForms.rabbitmq.saved'));
      },
    });
  };

  const openUi = () =>
    runAction({
      key: 'open-rabbitmq-ui',
      successToast: false,
      run: () => envkit.shell.openExternal(data.managementUrl),
    });

  return (
    <div className="flex flex-col gap-6">
      <ConnectSection
        fields={[
          { label: 'RABBITMQ_HOST', value: '127.0.0.1' },
          { label: 'RABBITMQ_PORT', value: String(data.port) },
          { label: 'RABBITMQ_USER', value: data.user },
          { label: 'RABBITMQ_PASSWORD', value: data.password, secret: true },
          { label: 'RABBITMQ_VHOST', value: data.vhost },
        ]}
        env={data.env}
      />
      <div>
        <Button size="sm" variant="ghost" onClick={() => void openUi()}>
          <Icon name="external" size={14} />
          {t('svcForms.rabbitmq.openUi')}
        </Button>
      </div>

      <div className="flex flex-col gap-3 border-t border-border/60 pt-5">
        <h3 className="text-sm font-semibold text-foreground">{t('serviceDetail.configuration')}</h3>
        <Field label={t('svcForms.rabbitmq.port')}>
          <Input className="max-w-40" value={form.port} onChange={(e) => set('port', e.target.value)} inputMode="numeric" />
        </Field>
        <Field label={t('svcForms.rabbitmq.managementPort')}>
          <Input
            className="max-w-40"
            value={form.managementPort}
            onChange={(e) => set('managementPort', e.target.value)}
            inputMode="numeric"
          />
        </Field>
        <Button variant="primary" size="sm" className="w-fit" onClick={save} disabled={!dirty}>
          {t('svcForms.rabbitmq.save')}
        </Button>
      </div>
      <Hint>
        <Trans i18nKey="svcForms.rabbitmq.footnote" components={{ code: <code /> }} />
      </Hint>
    </div>
  );
}
