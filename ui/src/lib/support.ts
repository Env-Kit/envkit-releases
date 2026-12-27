/**
 * Pure rules for the "support EnvKit" card (config: @shared/support). Kept free
 * of window/localStorage so they run under the node test environment; the
 * hook in use-support.ts feeds them the stored values.
 */
import type { SupportConfig } from '@shared/support';

export const ONBOARDED_KEY = 'envkit-onboarded';

export interface SupportVisibilityInput {
  config: SupportConfig;
  /** localStorage `envkit-onboarded` === '1'. */
  onboarded: boolean;
}

/** Sidebar card rules: always shown once onboarding is done (no dismiss). */
export function shouldShowSupportCard(input: SupportVisibilityInput): boolean {
  const { config, onboarded } = input;
  if (!config.enabled || !config.url) return false;
  if (!onboarded) return false;
  return true;
}

/** Fill fraction 0..1 for the progress bar, or null when there is no goal. */
export function supportProgress(config: Pick<SupportConfig, 'goal' | 'raised'>): number | null {
  if (!(config.goal > 0)) return null;
  return Math.min(1, Math.max(0, config.raised / config.goal));
}

/**
 * A whole-unit currency amount ("$140"). Latin digits in every UI language so
 * the figure reads the same as the rest of the app's numbers.
 */
export function formatSupportAmount(amount: number, currency: string, locale: string): string {
  const opts: Intl.NumberFormatOptions = {
    style: 'currency',
    currency,
    minimumFractionDigits: 0,
    maximumFractionDigits: 0,
  };
  // Arabic/Persian currency formats read "US$ 140" in the RTL card; the plain
  // English "$140" is what the rest of the app's Latin-digit figures look like.
  const base = /^(ar|fa)\b/.test(locale) ? 'en' : locale;
  try {
    return new Intl.NumberFormat(`${base}-u-nu-latn`, opts).format(amount);
  } catch {
    try {
      return new Intl.NumberFormat('en', opts).format(amount);
    } catch {
      return `${Math.round(amount)} ${currency}`;
    }
  }
}

export interface SupportGoalView {
  /** Fill fraction 0..1. */
  fraction: number;
  raised: string;
  goal: string;
  /** The total is this calendar month's (period "month"); otherwise a running total. */
  monthly: boolean;
}

/**
 * The support dialog's goal block: null (hidden) when the data couldn't load (support off, which
 * is also what a failed first fetch leaves), there is no goal, or the machine is offline (a
 * cached total may be stale, so it isn't shown as live).
 */
export function supportGoalView(config: SupportConfig, online: boolean, locale: string): SupportGoalView | null {
  if (!online || !config.enabled) return null;
  const fraction = supportProgress(config);
  if (fraction === null) return null;
  return {
    fraction,
    raised: formatSupportAmount(config.raised, config.currency, locale),
    goal: formatSupportAmount(config.goal, config.currency, locale),
    monthly: config.period === 'month',
  };
}
