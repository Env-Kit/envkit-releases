import { Trans, useTranslation } from 'react-i18next';
import { Button, Hint } from '@/components/ui/primitives';
import { QuickSettingsForm } from '@/pages/service/QuickSettingsForm';
import { MYSQL_QUICK_FIELDS } from '@/lib/constants';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { mysqlEngineName } from '@/lib/mysql-engine';
import { useStore } from '@/lib/store';
import { useToast } from '@/lib/toast';
import { MysqlRootPasswordForm } from '@/pages/databases/MysqlRootPasswordForm';

interface MysqlData {
  port: number;
  settings: Record<string, unknown>;
  iniPath: string;
}

export function MysqlSettings({ version, active = true }: { version: string; active?: boolean }) {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const { refresh } = useStore();
  const toast = useToast();
  // MariaDB or MySQL, by the version shown: the service has one id for both.
  const name = mysqlEngineName(version || undefined);

  const toolbar = (
    <div className="flex items-center gap-2">
      <Button
        busy={isBusy('open-mysql-ini')}
        size="sm"
        onClick={() =>
          runAction({
            key: 'open-mysql-ini',
            label: t('svcForms.mysql.openIni'),
            successToast: false,
            run: async () => {
              await envkit.mysql.openIni(version || undefined);
              toast.success(t('svcForms.mysql.iniOpened'));
            },
          })
        }
      >
        {t('svcForms.mysql.openIni')}
      </Button>
      <Button
        busy={isBusy('mysql-restart')}
        size="sm"
        onClick={() =>
          runAction({
            key: 'mysql-restart',
            label: t('svcForms.mysql.restart', { name }),
            run: async () => {
              // A version running as an extra instance (#105) restarts itself,
              // not the main server.
              await envkit.mysql.restart(version || undefined);
              await refresh();
            },
          })
        }
      >
        {t('svcForms.mysql.restart', { name })}
      </Button>
    </div>
  );

  return (
    <>
      <QuickSettingsForm
        version={version}
        fields={MYSQL_QUICK_FIELDS}
        actionKey="mysql-save-settings"
        saveLabel={t('svcForms.mysql.saveLabel', { name })}
        emptyText={t('svcForms.mysql.iniNotFound', { name })}
        toolbar={toolbar}
        footnote={
          <Hint>
            <Trans i18nKey="svcForms.mysql.footnote" values={{ name }} components={{ code: <code /> }} />
          </Hint>
        }
        load={async (v) => {
          const data = (await envkit.mysql.getSettings(v)) as MysqlData | null;
          if (!data) return null;
          return { port: data.port, ...data.settings };
        }}
        save={async (patch, v) => {
          // The engine restarts a running server itself; one still starting may have read the old my.ini.
          const saved = (await envkit.mysql.saveSettings(patch, v)) as { restartNeeded?: boolean } | null;
          if (saved?.restartNeeded) toast.info(t('svcForms.mysql.stillStarting', { name }));
        }}
      />
      {/* The saved root password is the ACTIVE server's; an extra version keeps a passwordless root. */}
      {active && <MysqlRootPasswordForm className="mt-6" />}
    </>
  );
}
