import { useMemo } from 'react';
import { useTranslation } from 'react-i18next';
import type { SitePart, SplitItem } from '@/lib/process-monitor-view';
import type { MonitorGroup, MonitorPartKind, MonitorProcess, MonitorRole } from '@shared/process-monitor-types';

export interface MonitorNames {
  group: (g: Pick<MonitorGroup, 'kind' | 'label'>) => string;
  /** One part of a site: "Queue worker · emails", "Dev server". */
  part: (p: Pick<SitePart, 'kind' | 'label' | 'variant'>) => string;
  /** Several parts of one kind added up: "Queue workers". */
  split: (i: SplitItem) => string;
  /** What a process does in the app group ("Graphics"). */
  role: (role: MonitorRole | undefined) => string;
}

/** The id of a row's expand button. */
export function toggleId(groupId: string): string {
  return `monitor-toggle-${groupId.replace(/[^a-zA-Z0-9_-]/g, '_')}`;
}

/** The page's names for things, in the UI language. Stable until the language changes. */
export function useMonitorNames(): MonitorNames {
  const { t } = useTranslation();
  return useMemo(() => {
    const kindName = (kind: MonitorPartKind, label: string, variant?: MonitorProcess['variant']): string => {
      switch (kind) {
        case 'dev':
          return variant ? t(`monitor.part.${variant}`) : t('sites.sleep.dev');
        case 'horizon':
          return t('monitor.part.horizon');
        case 'queue':
          return t('monitor.part.queue');
        case 'scheduler':
          return t('monitor.part.scheduler');
        case 'reverb':
          return t('sites.sleep.reverb');
        case 'octane':
          return t('sites.sleep.octane');
        default:
          return label || t('monitor.kind.otherLabel');
      }
    };
    return {
      group: (g) => (g.kind === 'app' ? t('monitor.kind.appLabel') : g.kind === 'other' ? t('monitor.kind.otherLabel') : g.label),
      part: (p) => {
        const name = kindName(p.kind, p.label, p.variant);
        return p.kind === 'queue' && p.label ? `${name} · ${p.label}` : name;
      },
      split: (i) => (i.kind === 'queue' && i.parts > 1 ? t('monitor.part.queues') : kindName(i.kind, i.label, i.variant)),
      role: (role) => {
        if (!role || role.kind !== 'app') return '';
        if (role.type === 'Browser') return t('monitor.role.main');
        if (role.type === 'Tab') return t('monitor.role.window');
        if (role.type === 'GPU') return t('monitor.role.gpu');
        return role.label || (role.type === 'Utility' ? t('monitor.role.utility') : role.type);
      },
    };
  }, [t]);
}
