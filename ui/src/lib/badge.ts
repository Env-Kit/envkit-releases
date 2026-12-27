import type { StatusState } from '@/components/ui/primitives';
import type { TFunction } from 'i18next';
import type { RuntimeService } from '@/lib/types';

/** Runtime state -> StatusPill state + translated label (one vocabulary with the Services page). */
export function badgeForRuntime(
  rt: RuntimeService,
  t: TFunction,
  opts: { starting?: boolean; error?: boolean } = {},
): { state: StatusState; label: string } {
  if (opts.starting) return { state: 'starting', label: t('services.status.starting') };
  // Same rule as the Services card: a start error the UI caught OR the engine's own error
  // state, unless it runs now. The detail header read only the first and showed Stopped
  // after a failed start while the card said Failed.
  if (rt.state !== 'running' && (opts.error || rt.state === 'error')) return { state: 'error', label: t('services.status.failed') };
  if (rt.state === 'running') return { state: 'running', label: t('services.status.running') };
  if (rt.state === 'not_configured') return { state: 'notSetUp', label: t('services.status.notSetUp') };
  return { state: 'stopped', label: t('services.status.stopped') };
}

/**
 * Service → header badge: the service itself, never the version picked in the list ("Not installed"
 * stood beside Restart and Stop while an older version was picked). `idle`: versions are installed,
 * none of them active.
 */
export function badgeForServiceDetail(
  rt: RuntimeService,
  t: TFunction,
  o: { installed: boolean; idle?: boolean; starting?: boolean; error?: boolean },
): { state: StatusState; label: string } {
  if (!o.installed) return { state: 'notSetUp', label: t(o.idle ? 'serviceDetail.noVersionActive' : 'serviceDetail.notInstalled') };
  return badgeForRuntime(rt, t, { starting: o.starting, error: o.error });
}
