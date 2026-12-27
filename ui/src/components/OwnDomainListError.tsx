import { useTranslation } from 'react-i18next';
import { Callout } from '@/components/ui/primitives';

/** EnvKit can't read its list of names on the user's domain (OwnDomainStatus.error): what that may leave behind. */
export function OwnDomainListError({ error }: { error: string }) {
  const { t } = useTranslation();
  return (
    <Callout tone="warning">
      <p className="text-sm text-text-secondary">{t('siteDetail.share.provider.ownDomainListUnreadable')}</p>
      <p dir="ltr" className="selectable text-start rtl:text-right font-mono text-xs text-text-muted [overflow-wrap:anywhere]">
        {error}
      </p>
    </Callout>
  );
}
