import type {
  RendererEventName,
  RendererEventProps,
  SettingsChangeKey,
} from '@shared/analytics-events';
import type { SiteFramework } from '@shared/ipc';
import { envkit } from '@/lib/envkit';
import { rememberSiteOpened } from '@/lib/share-nudge';

/**
 * Send a usage event to main (`envkit:analytics:track`). Fire and
 * forget: main applies the allow-list and the telemetry opt-out, so callers
 * never need to check either, and a failure here must never reach the UI.
 */
export function track<N extends RendererEventName>(name: N, props: RendererEventProps[N]): void {
  try {
    envkit.analytics.track(name, props);
  } catch {
    // ignore
  }
}

/**
 * site.open — the stand-in for "saw a working site". Only the framework and the
 * scheme leave: never the hostname. An unknown framework is dropped in main.
 */
export function trackSiteOpen(framework: string, url: string): void {
  track('site.open', { kind: framework as SiteFramework, https: url.startsWith('https://') });
  // Local only (works with telemetry off): the site page's share hint waits
  // for a site that has been opened at least once (lib/share-nudge.ts).
  rememberSiteOpened(url);
}

/** settings.change — the setting's name only, never its value. */
export function trackSettingChange(key: SettingsChangeKey): void {
  track('settings.change', { key });
}
