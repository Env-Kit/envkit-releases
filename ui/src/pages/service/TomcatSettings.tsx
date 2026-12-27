import { useEffect, useState } from 'react';
import { Trans, useTranslation } from 'react-i18next';
import type { TomcatSettingsSnapshot } from '@shared/ipc';
import { Icon } from '@/components/Icon';
import { Button, Callout, Empty, Field, Hint, Input, SegmentedControl } from '@/components/ui/primitives';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { useSavedForm } from '@/lib/saved-form';
import { useSeenFeature } from '@/lib/seen-feature';
import { runtimeStatus, useStore } from '@/lib/store';
import { useToast } from '@/lib/toast';
import { ConnectSection } from '@/pages/service/ConnectCard';

/** Same id as the Services card's dot (Services.tsx NEW_SERVICE_FEATURES). */
const TOMCAT_FEATURE_ID = 'feat-services-tomcat';

function parsePort(raw: string): number | null {
  const n = Number(raw);
  return Number.isInteger(n) && n >= 1 && n <= 65535 ? n : null;
}

/**
 * Tomcat (one shared instance on EnvKit's Java): its URL, the webapps folder a
 * WAR is dropped into, the HTTP port (127.0.0.1 only), the JVM heap and which
 * installed Java it runs on ('' = the active one).
 */
export function TomcatSettings() {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const { refresh, status } = useStore();
  const live = runtimeStatus(status, 'tomcat');
  const liveKey = `${live.state}|${live.port ?? ''}`;
  const toast = useToast();
  const { markSeen } = useSeenFeature(TOMCAT_FEATURE_ID);
  const [data, setData] = useState<TomcatSettingsSnapshot | null>(null);
  const { form, dirty, set, stored } = useSavedForm(
    data && { port: String(data.port), heap: String(data.heapMb), java: data.java },
    data,
  );

  useEffect(() => {
    markSeen();
    void envkit.tomcat.getSettings().then(setData);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  // Started, stopped or on another port: the live port and URL follow (the form keeps its edits).
  useEffect(() => {
    void envkit.tomcat
      .getSettings()
      .then((next) => setData((d) => (d ? { ...d, runningPort: next.runningPort, url: next.url } : d)))
      .catch(() => {});
  }, [liveKey]);
  if (!data) return <Empty>{t('svcForms.tomcat.loading')}</Empty>;

  const save = () => {
    const p = parsePort(form.port);
    if (p === null) {
      toast.error(t('svcForms.tomcat.invalidPort'), { reported: false });
      return;
    }
    const h = Number(form.heap);
    if (!Number.isInteger(h) || h < 128 || h > 16384) {
      toast.error(t('svcForms.tomcat.invalidHeap'), { reported: false });
      return;
    }
    void runAction({
      key: 'tomcat-save',
      label: t('svcForms.tomcat.saveLabel'),
      global: true,
      successToast: false,
      run: async () => {
        const next = await envkit.tomcat.saveSettings({ port: p, heapMb: h, java: form.java });
        stored();
        setData(next);
        await refresh();
        toast.success(t('svcForms.tomcat.saved'));
      },
    });
  };

  const open = () =>
    runAction({ key: 'open-tomcat', successToast: false, run: () => envkit.shell.openExternal(data.url) });
  const openWebapps = () =>
    runAction({ key: 'open-tomcat-webapps', successToast: false, run: () => envkit.settings.openPath(data.webapps) });

  const javaOptions = [
    {
      value: '',
      label: data.javaActive ? t('svcForms.tomcat.javaActive', { version: data.javaActive }) : t('svcForms.tomcat.javaActiveNone'),
    },
    ...data.javaVersions.map((v) => ({ value: v, label: `Java ${v}` })),
  ];

  return (
    <div className="flex flex-col gap-6">
      {!data.javaRunsOn && (
        <Callout tone="warning" role="status">
          {t('svcForms.tomcat.noJava')}
        </Callout>
      )}
      {data.runningPort !== null && data.runningPort !== data.port && (
        <Callout tone="info" role="status">
          {t('svcForms.tomcat.runningOn', { port: data.port, actual: data.runningPort })}
        </Callout>
      )}
      <ConnectSection fields={[{ label: 'URL', value: data.url }, { label: 'webapps', value: data.webapps }]} env={data.env} />
      <div className="flex flex-wrap gap-2">
        <Button size="sm" variant="ghost" onClick={() => void open()}>
          <Icon name="external" size={14} />
          {t('svcForms.tomcat.open')}
        </Button>
        <Button size="sm" variant="ghost" onClick={() => void openWebapps()}>
          <Icon name="folder" size={14} />
          {t('svcForms.tomcat.openWebapps')}
        </Button>
      </div>

      <div className="flex flex-col gap-3 border-t border-border/60 pt-5">
        <h3 className="text-sm font-semibold text-foreground">{t('serviceDetail.configuration')}</h3>
        <Field label={t('svcForms.tomcat.port')}>
          <Input className="max-w-40" value={form.port} onChange={(e) => set('port', e.target.value)} inputMode="numeric" />
        </Field>
        <Field label={t('svcForms.tomcat.heap')}>
          <Input className="max-w-40" value={form.heap} onChange={(e) => set('heap', e.target.value)} inputMode="numeric" />
        </Field>
        {data.javaVersions.length > 0 && (
          <Field label={t('svcForms.tomcat.java')}>
            <SegmentedControl
              aria-label={t('svcForms.tomcat.java')}
              className="w-fit"
              options={javaOptions}
              value={form.java}
              onChange={(v) => set('java', v)}
            />
          </Field>
        )}
        <Button variant="primary" size="sm" className="w-fit" onClick={save} disabled={!dirty}>
          {t('svcForms.tomcat.save')}
        </Button>
      </div>
      <Hint>
        <Trans i18nKey="svcForms.tomcat.footnote" components={{ code: <code /> }} />
      </Hint>
    </div>
  );
}
