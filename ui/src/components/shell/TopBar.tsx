import { prettifyError } from '@/lib/pretty-error';
import { useTranslation } from 'react-i18next';
import { ActionBar, type ActionBarItem } from '@/components/ui/ActionBar';
import { useAction } from '@/lib/action';
import { useStore } from '@/lib/store';
import { envkit } from '@/lib/envkit';
import { requestSystemPathCheck } from '@/components/SystemPathCleanup';
import { runToggle } from '@/components/shell/run-toggle';
import type { IconName } from '@/components/Icon';
import type { ButtonVariant } from '@/components/ui/primitives';

export function TopBar({ title }: { title: string }) {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const {
    status,
    bootstrapping,
    autostart,
    refresh,
    refreshLive,
    clearRowErrors,
    setGlobalError,
  } = useStore();

  const bundled = status?.bundledServices ?? [];
  const hasAnyInstalled = bundled.some((s) => s.installed);
  // Only FTP, which comes with EnvKit: there is nothing to start or reload yet.
  const nothingToRun =
    status !== null && !bundled.some((s) => s.installed && s.id !== 'ftp') && !(status?.services ?? []).some((s) => s.state === 'running');
  const toggle = runToggle({ bootstrapping, hasAnyInstalled, states: (status?.services ?? []).map((s) => s.state) });

  // Sync the hosts file AND reload everything in one action: hosts entries land
  // first, then all configs/certs regenerate and running services restart.
  const syncReload = () =>
    runAction({
      key: 'sync-reload',
      label: t('topbar.syncReload'),
      global: true,
      run: async () => {
        await envkit.hosts.sync();
        await envkit.reloadAll();
        await refreshLive();
        void refresh();
      },
    });

  const reapply = () =>
    runAction({
      key: 'reapply',
      label: t('topbar.reapply'),
      global: true,
      run: async () => {
        await envkit.apply();
        await refreshLive();
        void refresh();
        requestSystemPathCheck();
      },
    });

  const startAll = () =>
    runAction({
      key: 'start-all',
      label: t('topbar.startAll'),
      global: true,
      run: async () => {
        setGlobalError(null);
        try {
          await envkit.start();
        } catch (err) {
          setGlobalError(prettifyError(err));
          throw err;
        }
        await refreshLive();
        void refresh();
      },
    });

  const stopAll = () =>
    runAction({
      key: 'stop-all',
      label: t('topbar.stopAll'),
      global: true,
      run: async () => {
        setGlobalError(null);
        clearRowErrors();
        await envkit.stop();
        await refreshLive();
        void refresh();
      },
    });

  const runDisabled = bootstrapping || !hasAnyInstalled;

  // A top-bar action with its explanatory hover hint.
  const titledAction = (
    id: string,
    labelKey: string,
    titleKey: string,
    icon: IconName,
    onSelect: () => void,
    priority: number,
    variant?: ButtonVariant,
  ): ActionBarItem => {
    const label = t(labelKey);
    return {
      id,
      label,
      icon,
      variant,
      priority,
      onSelect,
      busy: isBusy(id),
      disabled: runDisabled,
      hint: t(titleKey),
    };
  };

  const actions: ActionBarItem[] = [
    ...(autostart
      ? [
          {
            id: 'autostart',
            label: autostart,
            render: () => (
              <span className="flex shrink-0 items-center gap-2 whitespace-nowrap text-xs text-text-secondary">
                <span className="size-1.5 rounded-full bg-primary" />
                {autostart}
              </span>
            ),
          } satisfies ActionBarItem,
        ]
      : []),
    // A subset of Reload all: kept in the "⋯" menu for the rare config-only refresh.
    ...(nothingToRun ? [] : [{ ...titledAction('reapply', 'topbar.reapply', 'topbar.reapplyTitle', 'settings', reapply, 2), menuOnly: true },
    titledAction('sync-reload', 'topbar.syncReload', 'topbar.syncReloadTitle', 'refresh', syncReload, 3),
    {
      ...(toggle.action === 'stop-all'
        ? titledAction('stop-all', 'topbar.stopAll', 'topbar.stopAllTitle', 'stop', stopAll, 9)
        : titledAction('start-all', 'topbar.startAll', 'topbar.startAllTitle', 'play', startAll, 10, 'primary')),
      disabled: toggle.disabled,
    }]),
  ];

  return (
    <header className="flex min-h-16 shrink-0 items-center gap-3 border-b border-border px-4 py-2 sm:px-6">
      <h1
        key={title}
        // rtl: the Arabic face (Noto Kufi) is taller than the Latin line box and `truncate` cuts
        // what hangs below it (the tails and dots of the last letters): room inside the clip box,
        // taken back with a negative margin so nothing moves.
        className="min-w-0 truncate text-xl font-semibold animate-in fade-in slide-in-from-bottom-1 rtl:-my-1.5 rtl:py-1.5"
      >
        {title}
      </h1>
      {/* Room of its own beside a long site name: with none, the buttons were pushed out of the window. */}
      <ActionBar
        label={title}
        items={actions}
        size="sm"
        align="end"
        className={actions.length > 0 ? 'min-w-[min(16rem,45%)]' : undefined}
      />
    </header>
  );
}
