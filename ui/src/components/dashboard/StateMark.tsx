import { useTranslation } from 'react-i18next';
import { StatusDot } from '@/components/ui/primitives';
import type { ServiceState } from '@/lib/dashboard-model';

/**
 * State marker: the shared {@link StatusDot} (filled = running, hollow =
 * stopped, dashed = not set up, ✕ = failed); the word is always in the
 * accessible name next to it.
 */
export function StateMark({ state }: { state: ServiceState }) {
  return <StatusDot state={state} />;
}

/** One vocabulary with the Services page. */
export function useStateLabel() {
  const { t } = useTranslation();
  return (state: ServiceState) =>
    state === 'running'
      ? t('services.status.running')
      : state === 'starting'
        ? t('services.status.starting')
        : state === 'error'
          ? t('services.status.failed')
          : state === 'notSetUp'
            ? t('services.status.notSetUp')
            : t('services.status.stopped');
}
