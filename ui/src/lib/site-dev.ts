/**
 * Sites list dev control: ONE visibility-aware poller for
 * `envkit.site.devStatus()` (mounted once by the Sites page, never per card)
 * and the pure mapping from a status to what the card shows.
 */
import { useEffect, useState } from 'react';
import { siteDevAction, type SiteDevInfo, type SiteDevStatus } from '@shared/site-dev-control';
import { createUsagePoller, stabilizeUsage } from '@/lib/site-usage';

export type SitesDev = Record<string, SiteDevInfo>;

/**
 * Status poll while the Sites page is visible. The engine side is in-memory
 * state plus cached package.json reads (no OS process listing), so it can run
 * faster than the usage poll; it stops entirely while the window is hidden.
 */
export const DEV_STATUS_POLL_MS = 4_000;

export function useSitesDevStatus(refreshKey = 0, intervalMs = DEV_STATUS_POLL_MS): SitesDev | null {
  const [data, setData] = useState<SitesDev | null>(null);
  useEffect(
    () =>
      createUsagePoller<SitesDev>({
        fetch: () => window.envkit.site.devStatus(),
        onData: (next) => setData((prev) => stabilizeUsage(prev, next)),
        isHidden: () => document.hidden,
        setInterval: (fn, ms) => window.setInterval(fn, ms),
        clearInterval: (id) => window.clearInterval(id),
        onVisibilityChange: (fn) => {
          document.addEventListener('visibilitychange', fn);
          return () => document.removeEventListener('visibilitychange', fn);
        },
        intervalMs,
      }),
    [refreshKey, intervalMs],
  );
  return data;
}

/** What a card's dev control renders for one status (i18n keys under `sites.dev`). */
export interface SiteDevView {
  /** Status word next to the dot/icon, or null when stopped (only the Start button shows). */
  labelKey: 'running' | 'failed' | 'external' | null;
  tone: 'running' | 'error' | 'neutral';
  /** Tooltip explaining the state, if any. */
  hintKey: 'externalHint' | 'failedServer' | 'failedCode' | 'failedScript' | null;
  action: 'start' | 'stop' | null;
  /** i18n key naming the start/stop button. */
  actionLabelKey: 'startServer' | 'startScript' | 'stopServer' | 'stopScript' | null;
  /** The status opens the process output (EnvKit's own process only). */
  canShowOutput: boolean;
}

export function siteDevView(status: SiteDevStatus): SiteDevView {
  const action = siteDevAction(status);
  const server = status.kind === 'devServer';
  const actionLabelKey =
    action === 'start'
      ? server
        ? 'startServer'
        : 'startScript'
      : action === 'stop'
        ? server
          ? 'stopServer'
          : 'stopScript'
        : null;
  switch (status.state) {
    case 'running':
      return { labelKey: 'running', tone: 'running', hintKey: null, action, actionLabelKey, canShowOutput: true };
    case 'external':
      return { labelKey: 'external', tone: 'running', hintKey: 'externalHint', action, actionLabelKey, canShowOutput: false };
    case 'failed':
      return {
        labelKey: 'failed',
        tone: 'error',
        hintKey: server ? 'failedServer' : status.exitCode != null ? 'failedCode' : 'failedScript',
        action,
        actionLabelKey,
        canShowOutput: true,
      };
    default:
      return { labelKey: null, tone: 'neutral', hintKey: null, action, actionLabelKey, canShowOutput: server };
  }
}

/** A site's Scripts page; `output` pre-selects that run's output (the PHP `dev` script's log). */
export function siteScriptsPath(siteName: string, output?: string): string {
  const q = new URLSearchParams({ tab: 'scripts' });
  if (output) q.set('output', output);
  return `/sites/${encodeURIComponent(siteName)}?${q.toString()}`;
}
