import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { BRAND } from '@shared/brand';
import { envkit } from '@/lib/envkit';
import { EnvKitLogo } from '@/components/EnvKitLogo';
import { Icon } from '@/components/Icon';
import { useTooltip } from '@/components/ui/Tooltip';
import { LanguageMenu } from '@/components/shell/LanguageMenu';
import { ThemeMenu } from '@/components/shell/ThemeMenu';
import { UpdateBadge } from '@/components/shell/UpdateBadge';
import { WindowControls } from '@/components/shell/WindowControls';
import { appName } from '@/lib/shell';
import { cn } from '@/lib/utils';
import { SIDEBAR_COLLAPSED_PX, SIDEBAR_WIDTH_PX } from '@/components/shell/nav';

/** Room the macOS traffic lights take on the PHYSICAL left (Tauri: inset 14/12). */
const MAC_LIGHTS_PX = 78;

/**
 * The window's own title bar. One quiet strip: the brand lockup sits over the
 * sidebar (same width, so the rail and the bar read as one column), the
 * sidebar toggle marks where the content starts, the app-wide menus sit at the
 * end, and on Windows/Linux the caption buttons close the row.
 *
 * Direction: the row is laid out physically (`dir="ltr"`) so the macOS traffic
 * lights stay left and the caption buttons stay right in both directions, as
 * the OS draws them; the middle part follows the UI direction, so in Arabic
 * the brand sits over the (right-hand) sidebar.
 */
export function TitleBar({
  sidebarCollapsed,
  onToggleSidebar,
}: {
  sidebarCollapsed: boolean;
  onToggleSidebar: () => void;
}) {
  const { t, i18n } = useTranslation();
  const isMac = envkit.platform === 'darwin';
  const rtl = i18n.dir() === 'rtl';
  const toggleLabel = sidebarCollapsed ? t('sidebar.expand') : t('sidebar.collapse');
  const toggleTip = useTooltip(toggleLabel);
  const [name, setName] = useState<string>(BRAND.name);
  useEffect(() => void appName().then((n) => n && setName(n)), []);

  useEffect(() => {
    document.documentElement.classList.toggle('platform-mac', isMac);
    // Windows: the window is opaque, so its corners come from the OS (rounded on
    // Windows 11, square on Windows 10), never from #root (main/window-material.ts).
    document.documentElement.classList.toggle('platform-win', envkit.platform === 'win32');
    return () => document.documentElement.classList.remove('platform-mac', 'platform-win');
  }, [isMac]);

  // The brand column matches the sidebar (SIDEBAR_WIDTH_PX / w-16). On a Mac in LTR the
  // traffic lights already take the first 78 px of it.
  const railPx = sidebarCollapsed ? SIDEBAR_COLLAPSED_PX : SIDEBAR_WIDTH_PX;
  const brandPx = isMac && !rtl ? Math.max(0, railPx - MAC_LIGHTS_PX) : railPx;
  const showWordmark = !sidebarCollapsed && brandPx >= 120;

  return (
    <header
      dir="ltr"
      className="app-drag app-chrome app-titlebar flex h-[var(--titlebar-h)] shrink-0 items-stretch border-b border-border bg-background/80"
    >
      {isMac && <div aria-hidden className="shrink-0" style={{ width: MAC_LIGHTS_PX }} />}
      <div dir={rtl ? 'rtl' : 'ltr'} className="flex min-w-0 flex-1 items-center">
        {brandPx > 0 && (
          <div
            className={cn(
              'flex h-full shrink-0 items-center gap-2 overflow-hidden',
              sidebarCollapsed ? 'justify-center' : 'ps-7',
              isMac && !rtl && 'ps-1',
            )}
            style={{ width: brandPx }}
          >
            <EnvKitLogo className="h-[13px] w-auto shrink-0" />
            {showWordmark && (
              <span className="truncate text-sm font-semibold leading-none tracking-[-0.01em] text-foreground">
                {name}
              </span>
            )}
          </div>
        )}
        <button
          {...toggleTip.triggerProps}
          type="button"
          onClick={onToggleSidebar}
          aria-label={toggleLabel}
          aria-expanded={!sidebarCollapsed}
          className="app-no-drag ms-2 flex size-7 shrink-0 items-center justify-center rounded-md text-text-muted transition-colors duration-100 hover:bg-foreground/[0.07] hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
        >
          <Icon name="sidebar" size={15} className="rtl:-scale-x-100" />
        </button>
        {toggleTip.tooltip}
        {/* Empty space: the drag handle. */}
        <div className="h-full min-w-4 flex-1" />
        <div className="flex h-full shrink-0 items-center gap-1 pe-1">
          {/* Sticky update chip — stays put after the dialog is dismissed, and
              clicking it brings the dialog back. */}
          <UpdateBadge className="me-0.5" />
          <LanguageMenu />
          <ThemeMenu />
        </div>
      </div>
      <WindowControls />
    </header>
  );
}
