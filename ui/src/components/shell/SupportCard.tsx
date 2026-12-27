import { useTranslation } from 'react-i18next';
import { Icon } from '@/components/Icon';
import { useTooltip } from '@/components/ui/Tooltip';
import { useSupportConfig } from '@/lib/use-support';
import { ONBOARDED_KEY, shouldShowSupportCard } from '@/lib/support';
import { cn } from '@/lib/utils';
import { openSupporterPanel } from '@/lib/supporter';
import { useSeenFeature } from '@/lib/seen-feature';
import { NewDot } from '@/components/ui/primitives';

function readStorage(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

/**
 * The sidebar footer's small icon buttons (Community, Support) next to Settings: 30 px tall, 28 px wide on
 * the wide rail (so "Einstellungen" still fits beside them), a full-width row (icon centred) on the icon rail.
 */
export function SIDEBAR_FOOTER_ICON(collapsed: boolean): string {
  return cn(
    'group relative flex h-[30px] shrink-0 cursor-pointer items-center justify-center rounded-lg text-text-secondary transition-colors hover:bg-surface/60 hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/60',
    collapsed ? 'w-full' : 'w-7',
  );
}

/**
 * The one support ask: a small heart button in the sidebar footer, beside Settings (a
 * card with its thanks line and Support button makes the rail too tall).
 * The heart is a quiet rose, never the brand mint (Signal Rule). Its tooltip carries the thanks;
 * it opens the supporter dialog (openSupporterPanel; SupporterRuntime in App.tsx). No goal and no
 * progress. Shows when the remote config is on and onboarding is done (shouldShowSupportCard).
 */
export function SidebarSupport({ collapsed }: { collapsed: boolean }) {
  const { t } = useTranslation();
  const config = useSupportConfig();
  const label = t('support.settingsTitle');
  const thanks = t('support.thanks');
  // The supporter panel (themes + app icons) is new: one calm dot until it is first opened.
  const supporterNew = useSeenFeature('feat-supporter-panel');
  const tip = useTooltip(`${label} · ${thanks}`, { placement: 'side' });

  const visible = shouldShowSupportCard({
    config,
    onboarded: readStorage(ONBOARDED_KEY) === '1',
  });
  if (!visible) return null;

  const open = () => {
    supporterNew.markSeen();
    openSupporterPanel();
  };

  return (
    <>
      <button
        {...tip.triggerProps}
        type="button"
        onClick={open}
        aria-label={label}
        data-support-card
        className={SIDEBAR_FOOTER_ICON(collapsed)}
      >
        <span className="relative flex shrink-0 text-rose-600/90 group-hover:text-rose-600 dark:text-rose-300/90 dark:group-hover:text-rose-300">
          <Icon name="heart" />
          {!supporterNew.seen && (
            <span className="absolute -end-1 -top-1">
              <NewDot title={t('nav.newFeature')} />
            </span>
          )}
        </span>
      </button>
      {tip.tooltip}
    </>
  );
}
