import { ENVKIT_GITHUB_URL } from './constants';

/** The engine's answer when usage data is off (Settings, ENVKIT_NO_TELEMETRY or a test build). */
export const TELEMETRY_OFF = 'Telemetry is disabled.';

/** A new GitHub issue with the request filled in, for when it can't be sent from the app (#231). */
export function featureIssueUrl(title: string, details: string): string {
  const q = new URLSearchParams({ labels: 'enhancement', title: title.trim(), body: details.trim() });
  return `${ENVKIT_GITHUB_URL}/issues/new?${q.toString()}`;
}

/**
 * Usage data is off for "Request a feature": turned off in Settings → General → About (read the
 * way Settings does, `general.telemetry === false`), or the engine already answered TELEMETRY_OFF
 * (ENVKIT_NO_TELEMETRY or a test build, which the config doesn't show). Then the note and
 * "Open on GitHub" show as soon as the dialog opens, not after a Send that can't go out.
 */
export function featureRequestOff(general: { telemetry?: boolean } | undefined | null, engineSaidOff: boolean): boolean {
  return engineSaidOff || general?.telemetry === false;
}
