import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Hint, NewDot, Toggle } from '@/components/ui/primitives';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { useSeenFeature } from '@/lib/seen-feature';
import { useStore } from '@/lib/store';
import { useToast } from '@/lib/toast';
import { trackSettingChange } from '@/lib/analytics';
import type { LanAccessBlocker } from '@shared/ipc';

/** Shared by the Ports tab and the "Open on another device" dialog, so one look clears both dots. */
export const LAN_ACCESS_FEATURE_ID = 'feat-lan-access';

/**
 * The general.lan_access switch (#184). Saving re-renders the config and restarts the
 * running web server. When the switch can't flip, it's disabled and says what to change.
 */
export function LanAccessControl({
  onChanged,
  firstLook,
}: {
  onChanged?: () => void;
  /** Read by a parent that mounts this after the feature was already marked seen. */
  firstLook?: boolean;
}) {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const { config, refresh } = useStore();
  const toast = useToast();
  const allowed = config?.general?.lan_access !== false;
  const [blocker, setBlocker] = useState<LanAccessBlocker | null>(null);
  const { seen, markSeen } = useSeenFeature(LAN_ACCESS_FEATURE_ID);
  // Shown for this first look, then gone the next time it opens.
  const [showDot] = useState(firstLook ?? !seen);
  useEffect(() => markSeen(), [markSeen]);

  // On the store's config, not just the switch: moving the web ports on the Ports tab
  // or changing the web server is exactly what clears a blocker.
  useEffect(() => {
    let alive = true;
    void envkit.lan.info().then((info) => {
      if (alive) setBlocker(info.lanAccessBlocker);
    });
    return () => {
      alive = false;
    };
  }, [config]);

  return (
    <div className="flex flex-col gap-1">
      <Toggle
        label={
          <span className="inline-flex items-center gap-1.5">
            {t('lanShare.accessToggle')}
            {showDot && <NewDot title={t('nav.newFeature')} />}
          </span>
        }
        checked={allowed}
        disabled={!!blocker}
        onChange={(on) =>
          runAction({
            key: 'lan-access',
            label: t('lanShare.accessUpdate'),
            global: true,
            successToast: false,
            run: async () => {
              await envkit.settings.save({ general: { lan_access: on } });
              trackSettingChange('lan_access');
              await refresh();
              toast.success(t(on ? 'lanShare.accessTurnedOn' : 'lanShare.accessTurnedOff'));
              onChanged?.();
            },
          })
        }
      />
      <Hint className="text-xs">{t('lanShare.accessHint')}</Hint>
      {/* The how (addresses, which servers) stays out of the default view. */}
      <details className="group text-xs text-text-muted">
        <summary className="w-fit cursor-pointer select-none rounded-sm text-text-secondary hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring">
          {t('lanShare.accessDetails')}
        </summary>
        <p className="mt-1 max-w-prose">{t('lanShare.accessDetailsBody')}</p>
      </details>
      {blocker?.kind === 'macos-privileged-port' && (
        <Hint className="text-xs text-warning">{t('lanShare.accessBlockedMacos', { port: blocker.port })}</Hint>
      )}
      {blocker?.kind === 'nginx-custom-vhost' && (
        <Hint className="text-xs text-warning">
          {t('lanShare.accessBlockedNginx', { files: blocker.files.join(', ') })}
        </Hint>
      )}
    </div>
  );
}
