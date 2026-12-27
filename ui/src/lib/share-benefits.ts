import type { IconName } from '@/components/Icon';

/**
 * The benefits list under "Start sharing". The link line follows the
 * "Require a password" toggle, so it never promises open access to a share
 * that will ask for a password.
 */
export function shareBenefits(requirePassword: boolean): { icon: IconName; key: string }[] {
  return [
    { icon: 'shield', key: 'siteDetail.share.benefitFast' },
    {
      icon: 'external',
      key: requirePassword ? 'siteDetail.share.benefitLinkProtected' : 'siteDetail.share.benefitLink',
    },
    { icon: 'code', key: 'siteDetail.share.benefitNoCode' },
    { icon: 'clock', key: 'siteDetail.share.benefitStop' },
  ];
}
