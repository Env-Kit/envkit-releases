import type { IconName } from '@/components/Icon';
import {
  DEFAULT_SHARE_PROVIDER,
  SHARE_PROVIDER_TRAITS,
  isShareProvider,
  type ShareProvider,
} from '../../../shared/share-providers';

/**
 * Pure pieces of the Share dialog's provider picker, kept out of the component
 * so the keyboard model and the remembered choice are unit-tested.
 */

const LAST_PROVIDER_KEY = 'envkit.share.provider';

/** The provider the picker preselects: the last one chosen, else the default. */
export function readLastShareProvider(storage: Pick<Storage, 'getItem'> | null = safeStorage()): ShareProvider {
  try {
    const value = storage?.getItem(LAST_PROVIDER_KEY);
    return isShareProvider(value) ? value : DEFAULT_SHARE_PROVIDER;
  } catch {
    return DEFAULT_SHARE_PROVIDER;
  }
}

/** Remember the choice for next time. A viewing preference only — failure is fine. */
export function writeLastShareProvider(
  provider: ShareProvider,
  storage: Pick<Storage, 'setItem'> | null = safeStorage(),
): void {
  try {
    storage?.setItem(LAST_PROVIDER_KEY, provider);
  } catch {
    /* private mode / blocked storage */
  }
}

function safeStorage(): Storage | null {
  try {
    return typeof window !== 'undefined' ? window.localStorage : null;
  } catch {
    return null;
  }
}

/**
 * Where an arrow key moves the selection in the radio group (WAI-ARIA radio
 * pattern: arrows move AND select, wrapping). Up/Down follow the visual stack;
 * Left/Right follow reading direction, so they swap under RTL. Null = not ours.
 */
export function radioKeyTarget(key: string, index: number, count: number, rtl: boolean): number | null {
  if (count <= 0) return null;
  const forward = rtl ? 'ArrowLeft' : 'ArrowRight';
  const backward = rtl ? 'ArrowRight' : 'ArrowLeft';
  if (key === 'ArrowDown' || key === forward) return (index + 1) % count;
  if (key === 'ArrowUp' || key === backward) return (index - 1 + count) % count;
  if (key === 'Home') return 0;
  if (key === 'End') return count - 1;
  return null;
}

export interface ProviderFact {
  icon: IconName;
  /** Translation key, or null when `literal` is shown as-is (a hostname). */
  key: string | null;
  literal?: string;
}

/** The compact facts under each provider card, derived from its traits. */
export function providerFacts(provider: ShareProvider): ProviderFact[] {
  const traits = SHARE_PROVIDER_TRAITS[provider];
  return [
    { icon: 'external', key: null, literal: traits.exampleHost },
    {
      icon: traits.stableUrl ? 'check' : 'refresh',
      key: traits.stableUrl ? 'siteDetail.share.provider.factStable' : 'siteDetail.share.provider.factNewLink',
    },
    {
      icon: 'shield',
      key: traits.supportsPassword
        ? 'siteDetail.share.provider.factPassword'
        : 'siteDetail.share.provider.factNoPassword',
    },
  ];
}
