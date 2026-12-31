/**
 * "Put to sleep", shared by the usage pill's panel and the ⋯ menus of the site card and the site
 * page. The menus have it for every awake site: a site with nothing running shows no pill on its
 * card, and the site page has no pill at all.
 */
import { useCallback } from 'react';
import { useTranslation } from 'react-i18next';
import type { OverflowMenuItem } from '@/components/ui/OverflowMenu';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { sleepFocus } from '@/lib/sleep-focus';
import { useStore } from '@/lib/store';
import { sleepBlocker, type SleepRuleSite } from '@shared/site-sleep-rules';

/** The "new" dot of the menu item. */
export const SLEEP_MENU_FEATURE_ID = 'feat-site-sleep-menu';

/** Busy key of putting a site to sleep. */
export const siteSleepKey = (siteName: string) => `sleep-${siteName}`;

/** Puts a site to sleep. `onSlept` runs once the engine did it, before the app's state is read again. */
export function usePutToSleep(): (siteName: string, on?: { onSlept?: () => void; onChanged?: () => void }) => void {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const { refresh } = useStore();
  return useCallback(
    (siteName, on) =>
      void runAction({
        key: siteSleepKey(siteName),
        label: t('sites.sleep.putToSleep'),
        startToast: false,
        successMessage: t('sites.sleep.sleptToast', { name: siteName }),
        run: async () => {
          // The control that was pressed unmounts once the site is asleep: hand focus to Wake.
          sleepFocus.request(siteName, 'wake');
          try {
            await envkit.sitesActions.sleep(siteName);
          } catch (err) {
            sleepFocus.cancel(siteName);
            throw err;
          }
          sleepFocus.touch(siteName, 'wake');
          on?.onSlept?.();
          await refresh();
          on?.onChanged?.();
        },
      }),
    [t, runAction, refresh],
  );
}

type SleepMenuSite = SleepRuleSite & { not_ready?: string | null; nginx_extra?: string | null };

/**
 * The ⋯ menu's "Put to sleep": none for a site that is asleep (it shows Wake), refused or not
 * started yet; disabled with the reason where the engine refuses it.
 */
export function useSleepMenuItems(): (site: SleepMenuSite, opts: { isNew: boolean; onUsed: () => void; onSlept?: () => void; onChanged?: () => void }) => OverflowMenuItem[] {
  const { t } = useTranslation();
  const putToSleep = usePutToSleep();
  return useCallback(
    (site, { isNew, onUsed, onSlept, onChanged }) => {
      if (site.asleep || site.not_ready === 'refused' || site.not_ready === 'start') return [];
      const why = sleepBlocker(site);
      const reason =
        why === 'custom-vhost' ? t('sites.sleep.unavailableCustomVhost') : why === 'disabled' ? t('sites.sleep.unavailableDisabled') : undefined;
      return [
        {
          id: 'sleep',
          label: t('sites.sleep.putToSleep'),
          icon: 'moon',
          disabled: why !== null,
          hint: reason ?? (site.nginx_extra?.trim() ? t('sites.sleep.nginxNote') : undefined),
          newDot: isNew && why === null ? t('nav.newFeature') : undefined,
          onSelect: () => {
            onUsed();
            putToSleep(site.name, { onSlept, onChanged });
          },
        },
      ];
    },
    [t, putToSleep],
  );
}
