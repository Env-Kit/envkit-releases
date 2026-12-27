import { Trans, useTranslation } from 'react-i18next';
import { Button, Hint } from '@/components/ui/primitives';
import { QuickSettingsForm } from '@/pages/service/QuickSettingsForm';
import { NGINX_QUICK_FIELDS } from '@/lib/constants';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { useStore } from '@/lib/store';
import { useToast } from '@/lib/toast';

interface NginxData {
  port: number;
  ssl_port: number;
  settings: Record<string, unknown>;
  configPath: string;
  httpConfPath: string;
}

export function NginxSettings({ version }: { version: string }) {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const { refresh } = useStore();
  const toast = useToast();

  const toolbar = (
    <div className="flex items-center gap-2">
      <Button
        busy={isBusy('open-nginx-conf')}
        size="sm"
        onClick={() =>
          runAction({
            key: 'open-nginx-conf',
            label: t('svcForms.nginx.openConf'),
            successToast: false,
            run: async () => {
              await envkit.nginx.openConf(version || undefined);
              toast.success(t('svcForms.nginx.confOpened'));
            },
          })
        }
      >
        {t('svcForms.nginx.openConf')}
      </Button>
      <Button
        busy={isBusy('open-nginx-http-conf')}
        size="sm"
        onClick={() =>
          runAction({
            key: 'open-nginx-http-conf',
            label: t('svcForms.nginx.openHttpTuning'),
            successToast: false,
            run: async () => {
              const data = (await envkit.nginx.getSettings(version || undefined)) as NginxData | null;
              if (!data?.httpConfPath) throw new Error(t('svcForms.nginx.httpConfNotFound'));
              await envkit.settings.openPath(data.httpConfPath);
              toast.success(t('svcForms.nginx.httpConfOpened'));
            },
          })
        }
      >
        {t('svcForms.nginx.openHttpConf')}
      </Button>
      <Button
        busy={isBusy('nginx-restart')}
        size="sm"
        onClick={() =>
          runAction({
            key: 'nginx-restart',
            label: t('svcForms.nginx.restart'),
            run: async () => {
              await envkit.nginx.restart();
              await refresh();
            },
          })
        }
      >
        {t('svcForms.nginx.restart')}
      </Button>
    </div>
  );

  return (
    <QuickSettingsForm
      version={version}
      fields={NGINX_QUICK_FIELDS}
      actionKey="nginx-save-settings"
      saveLabel={t('svcForms.nginx.saveLabel')}
      emptyText={t('svcForms.nginx.confNotFound')}
      toolbar={toolbar}
      footnote={
        <Hint>
          <Trans
            i18nKey="svcForms.nginx.footnote"
            components={{ code: <code />, strong: <strong /> }}
          />
        </Hint>
      }
      load={async (v) => {
        const data = (await envkit.nginx.getSettings(v)) as NginxData | null;
        if (!data) return null;
        return { port: data.port, ssl_port: data.ssl_port, ...data.settings };
      }}
      save={async (patch, v) => {
        await envkit.nginx.saveSettings(patch, v);
        toast.info(t('svcForms.nginx.uploadLimitsHint'));
      }}
    />
  );
}
