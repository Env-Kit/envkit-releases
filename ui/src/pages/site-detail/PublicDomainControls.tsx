import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { ConfirmModal } from '@/components/ConfirmModal';
import { Hint, NewDot, Toggle } from '@/components/ui/primitives';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { useSeenFeature } from '@/lib/seen-feature';

/** The NewDot id of Site → Configuration → Use on this computer. */
export const PUBLIC_DOMAIN_FEATURE_ID = 'feat-site-public-domain';

/** envkitd's code for a real internet name saved without the user's confirmation. */
export const PUBLIC_DOMAIN_NEEDS_CONFIRM = 'PUBLIC_DOMAIN_NEEDS_CONFIRM';

/** True for the refusal envkitd sends when a real internet name needs the user's confirmation. */
export function needsPublicConfirm(err: unknown): boolean {
  return typeof err === 'object' && err !== null && (err as { code?: unknown }).code === PUBLIC_DOMAIN_NEEDS_CONFIRM;
}

/** The real internet names in `after` the site didn't have (`before`): what the user confirms. */
export function newPublicNames(before: readonly string[], after: readonly string[]): string[] {
  const had = new Set(before.map((n) => n.toLowerCase()));
  return after.filter((n) => !had.has(n.toLowerCase()));
}

/**
 * Asked before a real internet name (shop.com) opens the local site on this computer: from then
 * on the real website doesn't open here until the switch is turned off.
 */
export function PublicDomainConfirmModal({
  open,
  names,
  onClose,
  onConfirm,
}: {
  open: boolean;
  names: readonly string[];
  onClose: () => void;
  onConfirm: () => void;
}) {
  const { t } = useTranslation();
  const list = names.join(', ');
  return (
    <ConfirmModal
      open={open}
      onClose={onClose}
      onConfirm={onConfirm}
      variant="primary"
      title={t('siteDetail.publicDomain.confirmTitle')}
      confirmLabel={t('siteDetail.publicDomain.confirmButton')}
      message={
        <>
          <span className="block">{t('siteDetail.publicDomain.confirmBody', { names: list, count: names.length })}</span>
          <span className="mt-2 block text-xs text-text-muted">{t('siteDetail.publicDomain.dohNote')}</span>
        </>
      }
    />
  );
}

/**
 * Site → Configuration → Use on this computer: shown while the site has a real internet name.
 * Off keeps the names saved (the vhost and certificate still answer them) but the real website
 * opens on this computer again. Turning it on asks first.
 */
export function PublicDomainSwitch({
  name,
  names,
  on,
  onSaved,
}: {
  name: string;
  names: readonly string[];
  on: boolean;
  onSaved: () => Promise<void> | void;
}) {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const seen = useSeenFeature(PUBLIC_DOMAIN_FEATURE_ID);
  const [asking, setAsking] = useState(false);
  if (names.length === 0) return null;
  const list = names.join(', ');
  const save = (enabled: boolean) => {
    seen.markSeen();
    void runAction({
      key: `site-public-hosts-${name}`,
      label: t('siteDetail.publicDomain.switch'),
      successToast: false,
      run: async () => {
        await envkit.sitesActions.setPublicHosts(name, enabled);
        await onSaved();
      },
    });
  };
  return (
    <div className="flex flex-col gap-1.5">
      <div className="flex items-center gap-2">
        <Toggle
          size="sm"
          label={t('siteDetail.publicDomain.switch')}
          checked={on}
          disabled={isBusy(`site-public-hosts-${name}`)}
          onChange={(next) => (next ? setAsking(true) : save(false))}
        />
        {!seen.seen && <NewDot title={t('nav.newFeature')} />}
      </div>
      <Hint className="text-xs">
        {t(on ? 'siteDetail.publicDomain.onHint' : 'siteDetail.publicDomain.offHint', { names: list })}
      </Hint>
      <PublicDomainConfirmModal
        open={asking}
        names={names}
        onClose={() => setAsking(false)}
        onConfirm={() => save(true)}
      />
    </div>
  );
}
