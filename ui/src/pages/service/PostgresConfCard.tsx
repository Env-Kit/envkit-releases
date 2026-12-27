import { useTranslation } from 'react-i18next';
import { Button, Hint, NewDot } from '@/components/ui/primitives';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { useSeenFeature } from '@/lib/seen-feature';
import { useToast } from '@/lib/toast';

/**
 * PostgreSQL's config file: the active server's postgresql.conf, in its data
 * folder, opened in the user's editor (like MySQL's "Open my.ini").
 */
export function PostgresConfCard() {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const toast = useToast();
  const { seen, markSeen } = useSeenFeature('feat-postgres-open-conf');

  return (
    <div className="mt-4 flex flex-col gap-2">
      <div className="flex flex-wrap items-center gap-2">
        <Button
          busy={isBusy('postgres-open-conf')}
          size="sm"
          onClick={() => {
            markSeen();
            runAction({
              key: 'postgres-open-conf',
              label: t('svcForms.postgres.openConf'),
              successToast: false,
              run: async () => {
                await envkit.postgres.openConf();
                toast.success(t('svcForms.postgres.confOpened'));
              },
            });
          }}
        >
          {t('svcForms.postgres.openConf')}
        </Button>
        {!seen && <NewDot title={t('nav.newFeature')} />}
      </div>
      <Hint>{t('svcForms.postgres.confHint')}</Hint>
    </div>
  );
}
