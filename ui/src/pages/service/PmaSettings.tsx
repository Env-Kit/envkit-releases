import { useEffect, useState } from 'react';
import { Trans, useTranslation } from 'react-i18next';
import { Button, Hint } from '@/components/ui/primitives';
import { QuickSettingsForm } from '@/pages/service/QuickSettingsForm';
import { PMA_QUICK_FIELDS } from '@/lib/constants';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { useToast } from '@/lib/toast';

interface PmaData {
  hostname: string;
  url: string;
  settings: Record<string, unknown>;
  configPath: string;
}

export function PmaSettings({ version }: { version: string }) {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const toast = useToast();
  const [url, setUrl] = useState('');

  useEffect(() => {
    let alive = true;
    void (async () => {
      const data = (await envkit.phpmyadmin.getSettings(version)) as PmaData | null;
      if (alive) setUrl(data?.url ?? '');
    })();
    return () => {
      alive = false;
    };
  }, [version]);

  const toolbar = (
    <div className="flex items-center gap-2">
      <Button
        busy={isBusy('open-pma-config')}
        size="sm"
        onClick={() =>
          runAction({
            key: 'open-pma-config',
            label: t('svcForms.pma.openConfig'),
            successToast: false,
            run: async () => {
              await envkit.phpmyadmin.openConfig(version || undefined);
              toast.success(t('svcForms.pma.configOpened'));
            },
          })
        }
      >
        {t('svcForms.pma.openConfig')}
      </Button>
    </div>
  );

  return (
    <QuickSettingsForm
      version={version}
      fields={PMA_QUICK_FIELDS}
      actionKey="pma-save-settings"
      saveLabel={t('svcForms.pma.saveLabel')}
      emptyText={t('svcForms.pma.configNotFound')}
      toolbar={toolbar}
      footnote={
        <>
          {url && (
            <Hint>
              {t('svcForms.pma.siteUrl')}{' '}
              <Button variant="link" dir="ltr" className="font-mono" onClick={() => envkit.shell.openExternal(url)}>
                {url}
              </Button>
            </Hint>
          )}
          <Hint>
            <Trans
              i18nKey="svcForms.pma.footnote"
              components={{ code: <code />, strong: <strong /> }}
            />
          </Hint>
        </>
      }
      load={async (v) => {
        const data = (await envkit.phpmyadmin.getSettings(v)) as PmaData | null;
        if (!data) return null;
        return { hostname: data.hostname, ...data.settings };
      }}
      save={async (patch, v) => {
        await envkit.phpmyadmin.saveSettings(patch, v);
      }}
    />
  );
}
