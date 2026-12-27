/**
 * The first time the window opens on this computer. Everything is new to that person, so the "new"
 * dots and pills would mark the whole app and mean nothing: the features this build has count as
 * seen, and only what a later release adds gets a mark. The sidebar's "More" group starts folded.
 *
 * main.tsx imports this first: it has to look before anything else writes to localStorage.
 */
import { FOLDED_GROUPS_KEY, MORE_GROUP_ID, NAV_GROUPS } from '@/components/shell/nav';
import { SEEN_BASELINE_KEY } from '@/lib/seen-feature';

/** The seen-feature id of a sidebar row's NEW pill. */
export const navBadgeId = (to: string): string => `nav:${to}`;

/** Marks a first run; false = EnvKit has been opened here before (nothing is touched). */
export function startFreshInstall(store: Storage, featureIds: readonly string[]): boolean {
  for (let i = 0; i < store.length; i++) {
    const key = store.key(i);
    // i18n.tsx saves the computer's language at load, in a bundle possibly before this runs.
    if (key?.startsWith('envkit') && key !== 'envkit-language') return false;
  }
  const pills = NAV_GROUPS.flatMap((g) => g.items).filter((i) => i.badge).map((i) => navBadgeId(i.to));
  store.setItem(SEEN_BASELINE_KEY, JSON.stringify([...featureIds, ...pills]));
  store.setItem(FOLDED_GROUPS_KEY, JSON.stringify([MORE_GROUP_ID]));
  return true;
}

try {
  if (typeof __FEATURE_IDS__ !== 'undefined') startFreshInstall(localStorage, __FEATURE_IDS__);
} catch {
  /* storage off: no dots are shown at all (isFeatureSeen) */
}
