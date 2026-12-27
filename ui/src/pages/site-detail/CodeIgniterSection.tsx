import { useState } from 'react';
import { useTranslation } from 'react-i18next';

import { Button, Hint, Section, Spinner } from '@/components/ui/primitives';
import { Icon } from '@/components/Icon';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { siteAuthority } from '@/lib/site-url';
import { useStore } from '@/lib/store';
import { useToast } from '@/lib/toast';

/**
 * Explicit "Prepare CodeIgniter" for a CodeIgniter 4 site: writes .env (base
 * URL, MySQL, Mailpit SMTP) and creates the site's database. Never automatic —
 * it edits the user's project, so it only runs on this button.
 */
export function CodeIgniterSection({
  name,
  hostname,
  onPrepared,
}: {
  name: string;
  hostname: string;
  onPrepared: () => void;
}) {
  const { t } = useTranslation();
  const toast = useToast();
  const { config } = useStore();
  const { runAction } = useAction();
  const [busy, setBusy] = useState(false);

  const prepare = () =>
    runAction({
      key: `ci-prepare-${name}`,
      label: t('siteDetail.env.ciPrepare'),
      successToast: false,
      run: async () => {
        setBusy(true);
        try {
          const res = await envkit.sitesActions.prepareCodeIgniter(name);
          if (res.dbCreated) toast.success(t('siteDetail.env.ciPrepared', { db: res.dbName }));
          else toast.error(t('siteDetail.env.ciDbFailed', { error: res.dbError ?? '' }), { reported: false });
          onPrepared();
        } finally {
          setBusy(false);
        }
      },
    });

  return (
    <Section
      title={t('siteDetail.env.ciTitle')}
      actions={
        <Button variant="primary" size="sm" disabled={busy} onClick={() => void prepare()}>
          {busy ? <Spinner /> : <Icon name="check" size={14} />}
          <span>{t('siteDetail.env.ciPrepare')}</span>
        </Button>
      }
    >
      <Hint>{t('siteDetail.env.ciBody', { url: `https://${siteAuthority(hostname, config)}/` })}</Hint>
    </Section>
  );
}
