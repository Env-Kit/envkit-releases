import { useEffect, useState } from 'react';
import { Trans, useTranslation } from 'react-i18next';
import type { OpensearchSettingsSnapshot } from '@shared/ipc';
import { Icon } from '@/components/Icon';
import { Button, Empty, Field, Hint, Input, Toggle } from '@/components/ui/primitives';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { useSavedForm } from '@/lib/saved-form';
import { useStore } from '@/lib/store';
import { useToast } from '@/lib/toast';
import { ConnectSection } from '@/pages/service/ConnectCard';

function parsePort(raw: string): number | null {
  const n = Number(raw);
  return Number.isInteger(n) && n >= 1 && n <= 65535 ? n : null;
}

/**
 * OpenSearch (Windows, #106): the URL and .env values for an app, the two ports,
 * the JVM heap, and the "reachable from other devices" switch (off by default:
 * this local OpenSearch has no password).
 */
export function OpensearchSettings() {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const { refresh } = useStore();
  const toast = useToast();
  const [data, setData] = useState<OpensearchSettingsSnapshot | null>(null);
  const { form, dirty, set, stored } = useSavedForm(
    data && { port: String(data.port), transportPort: String(data.transportPort), heap: String(data.heapMb), lan: data.lan },
    data,
  );

  useEffect(() => {
    void envkit.opensearch.getSettings().then(setData);
  }, []);
  if (!data) return <Empty>{t('svcForms.opensearch.loading')}</Empty>;

  const save = () => {
    const p = parsePort(form.port);
    const tp = parsePort(form.transportPort);
    if (p === null || tp === null) {
      toast.error(t('svcForms.opensearch.invalidPort'), { reported: false });
      return;
    }
    if (p === tp) {
      toast.error(t('svcForms.opensearch.samePorts'), { reported: false });
      return;
    }
    const h = Number(form.heap);
    if (!Number.isInteger(h) || h < 256 || h > 16384) {
      toast.error(t('svcForms.opensearch.invalidHeap'), { reported: false });
      return;
    }
    void runAction({
      key: 'opensearch-save',
      label: t('svcForms.opensearch.saveLabel'),
      global: true,
      successToast: false,
      run: async () => {
        const next = await envkit.opensearch.saveSettings({ port: p, transportPort: tp, heapMb: h, lan: form.lan });
        stored();
        setData(next);
        await refresh();
        toast.success(t('svcForms.opensearch.saved'));
      },
    });
  };

  const open = () =>
    runAction({
      key: 'open-opensearch',
      successToast: false,
      run: () => envkit.shell.openExternal(data.url),
    });

  return (
    <div className="flex flex-col gap-6">
      <ConnectSection
        fields={[
          { label: 'URL', value: data.url },
          { label: 'OPENSEARCH_HOST', value: '127.0.0.1' },
          { label: 'OPENSEARCH_PORT', value: String(data.port) },
        ]}
        env={data.env}
      />
      <div>
        <Button size="sm" variant="ghost" onClick={() => void open()}>
          <Icon name="external" size={14} />
          {t('svcForms.opensearch.open')}
        </Button>
      </div>

      <div className="flex flex-col gap-3 border-t border-border/60 pt-5">
        <h3 className="text-sm font-semibold text-foreground">{t('serviceDetail.configuration')}</h3>
        <Field label={t('svcForms.opensearch.port')}>
          <Input className="max-w-40" value={form.port} onChange={(e) => set('port', e.target.value)} inputMode="numeric" />
        </Field>
        <Field label={t('svcForms.opensearch.transportPort')}>
          <Input
            className="max-w-40"
            value={form.transportPort}
            onChange={(e) => set('transportPort', e.target.value)}
            inputMode="numeric"
          />
        </Field>
        <Field label={t('svcForms.opensearch.heap')}>
          <Input className="max-w-40" value={form.heap} onChange={(e) => set('heap', e.target.value)} inputMode="numeric" />
        </Field>
        <Toggle label={t('svcForms.opensearch.lan')} checked={form.lan} onChange={(on) => set('lan', on)} />
        <Hint>
          {data.lanAccess ? t('svcForms.opensearch.lanHint') : t('svcForms.opensearch.lanOffHint')}
        </Hint>
        <Button variant="primary" size="sm" className="w-fit" onClick={save} disabled={!dirty}>
          {t('svcForms.opensearch.save')}
        </Button>
      </div>
      <Hint>
        <Trans i18nKey="svcForms.opensearch.footnote" components={{ code: <code /> }} />
      </Hint>
    </div>
  );
}
