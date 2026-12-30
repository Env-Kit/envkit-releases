import {
  memo,
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type ComponentType,
  type ReactNode,
  type RefObject,
} from 'react';
import { Trans, useTranslation } from 'react-i18next';
import type { OwnDomainStatus } from '@shared/own-domain';
import type {
  CmderAliasInfo,
  CmderInfo,
  ComposerGlobalToolId,
  ComposerGlobalToolInfo,
  ComposerGlobalToolLatestInfo,
  GhInfo,
  ComposerToolStatus,
  HerdDetected,
  HerdMigrateResult,
  LaragonDetected,
  ReservedNames,
  ShareState,
  WampDetected,
  WampMigrateResult,
  XamppDetected,
  XamppMigrateResult,
  XdebugStatus,
} from '@shared/ipc';
import { isValidCmderAliasName } from '@shared/cmder-alias';
import { SHARE_DOMAIN } from '@shared/share-subdomain';
import { Dropdown } from '@/components/ui/Dropdown';
import { Badge, Button, Callout, Empty, Field, Hint, IconButton, Input, NewDot, PANEL_CLASS, Spinner, StatusPill, Toggle } from '@/components/ui/primitives';
import { ConfirmModal } from '@/components/ConfirmModal';
import { OwnDomainListError } from '@/components/OwnDomainListError';
import { WampHeldNotice } from '@/components/tools/WampHeldNotice';
import { Icon } from '@/components/Icon';
import { trapTabIndex } from '@/components/ui/Modal';
import { ToolMark, ToolTile, type ToolMarkId } from '@/components/tools/ToolMark';
import { ServiceLogo } from '@/components/ServiceLogo';
import { useSeenAfterVisit, useSeenFeature } from '@/lib/seen-feature';
import type { BuildToolsStatus } from '@shared/laravel-rust';
import { ghDetail } from '../lib/gh-detail';
import { buildToolsUnanswered } from '@/lib/build-tools-view';
import { globalToolShowsUpdate } from '@/lib/global-tool-update';
import { SectionNav } from '@/components/ui/SectionNav';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { SystemPathCleanupSection } from '@/components/SystemPathCleanup';
import { useStore } from '@/lib/store';
import { useToast } from '@/lib/toast';
import { cn } from '@/lib/utils';
import { ShareProviderLogo, providerNameKey } from './site-detail/SharePicker';
import { CopyButton } from '@/components/ui/CopyButton';
import { GitProfilesSection } from '@/components/tools/GitProfilesSection';


type ToolsTabId =
  | 'composer'
  | 'cli'
  | 'globalTools'
  | 'gitProfiles'
  | 'terminal'
  | 'sharing'
  | 'environment'
  | 'portable'
  | 'laragon'
  | 'xampp'
  | 'wamp'
  | 'herd';

const TOOLS_TAB_KEY = 'envkit-tools-tab';
const DEFAULT_TOOLS_TAB: ToolsTabId = 'composer';

type ToolsGroup = 'dev' | 'setup' | 'migrate';

interface ToolsNavItem {
  id: ToolsTabId;
  mark: ToolMarkId;
  group: ToolsGroup;
  labelKey: string;
  descKey?: string;
  Panel: ComponentType;
}

/** "New" dot on the Global CLI tools tab until the user opens it. */
const GLOBAL_TOOLS_FEATURE = 'feat-tools-global-cli';
/** Tools → Terminal → Use an existing Cmder (new in 1.0.12). */
const CMDER_EXISTING_FEATURE = 'feat-terminal-cmder-existing';
/** Tools → Terminal → Also use EnvKit's tools when I open Cmder myself (new in 1.0.12). */
const CMDER_OWN_LAUNCH_FEATURE = 'feat-cmder-own-launch';
/** Tools → Terminal (Windows): Site → Terminal opens in Cmder's own window. */
const CMDER_OPEN_IN_FEATURE = 'feat-terminal-open-in-cmder';
/** "New" dot on Import from WampServer (Windows) until the user opens it. */
const WAMP_IMPORT_FEATURE = 'feat-import-wamp';
/** WP-CLI joined the Global CLI tools tab later: its own id shows the tab dot again once. */
const WP_CLI_FEATURE = 'feat-tools-wp-cli';
/** "New" dot on Tools → Git profiles (#212) until the user opens it. */
const GIT_PROFILES_FEATURE = 'feat-tools-git-profiles';

function readStoredToolsTab(valid: Set<ToolsTabId>): ToolsTabId {
  try {
    const raw = sessionStorage.getItem(TOOLS_TAB_KEY);
    if (raw && valid.has(raw as ToolsTabId)) return raw as ToolsTabId;
  } catch {
    // ignore
  }
  return DEFAULT_TOOLS_TAB;
}

function buildToolsNav(isWin: boolean): ToolsNavItem[] {
  const items: ToolsNavItem[] = [
    {
      id: 'composer',
      mark: 'composer',
      group: 'dev',
      labelKey: 'settings.tools.composer',
      descKey: 'settings.tools.hint',
      Panel: ComposerSection,
    },
    {
      id: 'cli',
      mark: 'git',
      group: 'dev',
      labelKey: 'settings.cli.title',
      descKey: envkit.platform === 'linux' ? 'settings.cli.hintLinux' : 'settings.cli.hint',
      Panel: DevCliSection,
    },
    {
      id: 'globalTools',
      mark: 'globalTools',
      group: 'dev',
      labelKey: 'settings.globalTools.title',
      descKey: 'settings.globalTools.hint',
      Panel: ComposerGlobalToolsSection,
    },
  ];
  // The Rust app's engine only (#212).
  if (envkit.gitProfiles) {
    items.push({
      id: 'gitProfiles',
      mark: 'git',
      group: 'dev',
      labelKey: 'gitProfiles.title',
      descKey: 'gitProfiles.hint',
      Panel: GitProfilesSection,
    });
  }
  if (isWin || envkit.platform === 'darwin') {
    items.push({
      id: 'terminal',
      mark: 'terminal',
      group: 'dev',
      labelKey: 'settings.sections.terminal',
      descKey: isWin ? 'settings.terminal.hint' : 'settings.terminal.macHint',
      Panel: isWin ? TerminalSection : MacTerminalSection,
    });
  }
  items.push(
    {
      id: 'sharing',
      mark: 'sharing',
      group: 'setup',
      labelKey: 'settings.sections.sharing',
      Panel: SharingSection,
    },
    {
      id: 'portable',
      mark: 'portable',
      group: 'setup',
      labelKey: 'settings.portable.title',
      descKey: 'settings.portable.hint',
      Panel: PortableConfigSection,
    },
    {
      id: 'environment',
      mark: 'environment',
      group: 'setup',
      labelKey: 'settings.sections.environment',
      descKey: isWin ? 'settings.environment.hint' : 'settings.environment.hintUnix',
      Panel: EnvironmentSection,
    },
  );
  if (isWin) {
    items.push({
      id: 'laragon',
      mark: 'laragon',
      group: 'migrate',
      labelKey: 'settings.laragon.title',
      Panel: LaragonMigrateSection,
    });
    items.push({
      id: 'xampp',
      mark: 'xampp',
      group: 'migrate',
      labelKey: 'settings.xampp.title',
      Panel: XamppMigrateSection,
    });
    items.push({
      id: 'wamp',
      mark: 'wamp',
      group: 'migrate',
      labelKey: 'settings.wamp.title',
      Panel: WampMigrateSection,
    });
  }
  // Laravel Herd ships for macOS and Windows only: nothing to import from on Linux.
  if (isWin || envkit.platform === 'darwin') {
    items.push({
      id: 'herd',
      mark: 'herd',
      group: 'migrate',
      labelKey: 'settings.herd.title',
      Panel: HerdMigrateSection,
    });
  }
  return items;
}

const GROUP_ORDER: ToolsGroup[] = ['dev', 'setup', 'migrate'];

function ToolsSidebar({
  items,
  active,
  onSelect,
  unseen,
}: {
  items: ToolsNavItem[];
  active: ToolsTabId;
  onSelect: (id: ToolsTabId) => void;
  unseen: ReadonlySet<ToolsTabId>;
}) {
  const { t } = useTranslation();

  return (
    <aside className="hidden w-56 shrink-0 sm:block lg:w-60">
      <SectionNav
        label={t('nav.tools')}
        idPrefix="tools"
        className="sticky top-0 pe-4"
        active={active}
        onSelect={onSelect}
        groups={GROUP_ORDER.map((group) => ({
          label: t(`toolsNav.${group}`),
          items: items
            .filter((i) => i.group === group)
            .map((item) => ({
              id: item.id,
              label: t(item.labelKey),
              icon: <ToolMark id={item.mark} size={16} />,
              trailing: unseen.has(item.id) ? <NewDot title={t('nav.newFeature')} /> : undefined,
            })),
        })).filter((g) => g.items.length > 0)}
      />
    </aside>
  );
}

function ToolsMobileNav({
  items,
  active,
  onSelect,
  unseen,
}: {
  items: ToolsNavItem[];
  active: ToolsTabId;
  onSelect: (id: ToolsTabId) => void;
  unseen: ReadonlySet<ToolsTabId>;
}) {
  const { t } = useTranslation();
  return (
    <div className="@container pb-2 sm:hidden">
      <SectionNav
        wrap
        label={t('nav.tools')}
        active={active}
        onSelect={onSelect}
        groups={[
          {
            items: items.map((item) => ({
              id: item.id,
              label: t(item.labelKey),
              icon: <ToolMark id={item.mark} size={14} />,
              trailing: unseen.has(item.id) ? <NewDot title={t('nav.newFeature')} /> : undefined,
            })),
          },
        ]}
      />
    </div>
  );
}

function ToolsPanelHeader({ item }: { item: ToolsNavItem }) {
  const { t } = useTranslation();
  return (
    <header className="mb-5 flex items-start gap-4">
      <ToolTile id={item.mark} size={52} />
      <div className="min-w-0 pt-0.5">
        <h2 className="text-xl font-semibold tracking-tight text-foreground">{t(item.labelKey)}</h2>
        {item.descKey && <p className="mt-1 max-w-2xl text-sm leading-relaxed text-text-secondary">{t(item.descKey)}</p>}
      </div>
    </header>
  );
}

function ToolsBody({ children, className }: { children: ReactNode; className?: string }) {
  return <div className={cn('flex max-w-3xl flex-col gap-5', className)}>{children}</div>;
}

interface EnvInfo {
  candidates: { id: string; label: string; path: string; service: string }[];
  selected: string[];
  paths: string[];
  scope: 'user' | 'machine';
}

/** Developer tooling — one tab panel mounts at a time so status IPC doesn't pile up. */
export function Tools() {
  const isWin = envkit.platform === 'win32';
  const nav = useMemo(() => buildToolsNav(isWin), [isWin]);
  const validIds = useMemo(() => new Set(nav.map((i) => i.id)), [nav]);
  const [active, setActive] = useState<ToolsTabId>(() => readStoredToolsTab(validIds));
  const activeItem = nav.find((i) => i.id === active) ?? nav[0];
  const globalToolsFeature = useSeenFeature(GLOBAL_TOOLS_FEATURE);
  const wampFeature = useSeenFeature(WAMP_IMPORT_FEATURE);
  const wpCliFeature = useSeenFeature(WP_CLI_FEATURE);
  const gitProfilesFeature = useSeenFeature(GIT_PROFILES_FEATURE);
  const unseen = useMemo(() => {
    const ids = new Set<ToolsTabId>();
    if (!gitProfilesFeature.seen) ids.add('gitProfiles');
    if (!globalToolsFeature.seen || !wpCliFeature.seen) ids.add('globalTools');
    if (!wampFeature.seen) ids.add('wamp');
    return ids;
  }, [globalToolsFeature.seen, wpCliFeature.seen, wampFeature.seen, gitProfilesFeature.seen]);
  const { markSeen: markGlobalToolsSeen } = globalToolsFeature;
  const { markSeen: markWpCliSeen } = wpCliFeature;
  const { markSeen: markWampSeen } = wampFeature;
  const { markSeen: markGitProfilesSeen } = gitProfilesFeature;
  useEffect(() => {
    if (activeItem.id === 'globalTools') {
      markGlobalToolsSeen();
      markWpCliSeen();
    }
    if (activeItem.id === 'wamp') markWampSeen();
    if (activeItem.id === 'gitProfiles') markGitProfilesSeen();
  }, [activeItem.id, markGlobalToolsSeen, markWpCliSeen, markWampSeen, markGitProfilesSeen]);

  const selectTab = (id: ToolsTabId) => {
    setActive(id);
    try {
      sessionStorage.setItem(TOOLS_TAB_KEY, id);
    } catch {
      // ignore
    }
  };

  // Warm slow tool probes in the background so CLI / Environment tabs feel instant.
  useEffect(() => {
    void envkit.cli.panelStatus();
    void envkit.env.info();
  }, []);

  const Panel = activeItem.Panel;

  return (
    <div className="flex min-h-[min(36rem,calc(100vh-10rem))] flex-col gap-4 sm:flex-row sm:gap-0">
      <ToolsMobileNav items={nav} active={active} onSelect={selectTab} unseen={unseen} />
      <ToolsSidebar items={nav} active={active} onSelect={selectTab} unseen={unseen} />
      <div
        className="min-w-0 flex-1 sm:ps-2 lg:ps-4"
        role="region"
        id={`tools-panel-${activeItem.id}`}
        aria-labelledby={`tools-tab-${activeItem.id}`}
      >
        <div key={activeItem.id} className="pane-in">
          <ToolsPanelHeader item={activeItem} />
          <div className={cn(PANEL_CLASS, 'p-5')}>
            <Panel />
          </div>
        </div>
      </div>
    </div>
  );
}

/** Export the EnvKit stack to a shareable file, or import one to reproduce it. */
const PortableConfigSection = memo(function PortableConfigSection() {
  const { t } = useTranslation();
  const toast = useToast();
  const { refresh } = useStore();
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState('');
  const [result, setResult] = useState<{
    installedServices: string[];
    addedSites: string[];
    skippedSites: string[];
    addedCron: string[];
    switchedOff?: string[];
    devServerReset?: string[];
    errors: string[];
  } | null>(null);

  useEffect(() => envkit.portable.onImportProgress(setProgress), []);

  const onExport = async () => {
    setBusy(true);
    try {
      const res = await envkit.portable.export();
      if (res.canceled) return;
      if (res.ok) toast.success(t('settings.portable.exported'));
      else toast.error(res.error || t('settings.portable.exportFailed'));
    } finally {
      setBusy(false);
    }
  };

  const onImport = async () => {
    setBusy(true);
    setResult(null);
    setProgress('');
    try {
      const res = await envkit.portable.import();
      if (res.canceled) return;
      if (res.ok && res.result) {
        setResult(res.result);
        toast.success(t('settings.portable.imported'));
        await refresh();
      } else {
        toast.error(res.error || t('settings.portable.importFailed'));
      }
    } finally {
      setBusy(false);
      setProgress('');
    }
  };

  return (
    <ToolsBody>
      <div className="flex items-center gap-2">
        <Button size="sm" variant="primary" className="shrink-0" disabled={busy} onClick={onExport}>
          {t('settings.portable.export')}
        </Button>
        <Button size="sm" className="shrink-0" disabled={busy} onClick={onImport}>
          {t('settings.portable.import')}
        </Button>
        {busy && progress && (
          <span className="min-w-0 max-w-72 truncate font-mono text-xs text-text-secondary" title={progress}>
            {progress}
          </span>
        )}
      </div>
      {result && (
        <div className="mt-3 rounded-lg border border-border bg-background/40 p-3 text-xs">
          <p className="text-foreground">
            {t('settings.portable.resultServices', { count: result.installedServices.length })} ·{' '}
            {t('settings.portable.resultSites', { count: result.addedSites.length })} ·{' '}
            {t('settings.portable.resultCron', { count: result.addedCron.length })}
          </p>
          {result.skippedSites.length > 0 && (
            <p className="mt-1 text-warning">
              {t('settings.portable.skippedSites', { sites: result.skippedSites.join(', ') })}
            </p>
          )}
          {(result.switchedOff?.length ?? 0) > 0 && (
            <p className="mt-1 text-text-secondary">
              <bdi>{t('settings.portable.switchedOff', { names: result.switchedOff?.join(', ') })}</bdi>
            </p>
          )}
          {(result.devServerReset?.length ?? 0) > 0 && (
            <p className="mt-1 text-text-secondary">
              <bdi>{t('settings.portable.devServerReset', { names: result.devServerReset?.join(', ') })}</bdi>
            </p>
          )}
          {result.errors.length > 0 && (
            <ul className="mt-1 list-disc ps-4 text-danger">
              {result.errors.slice(0, 8).map((e) => (
                <li key={e}>{e}</li>
              ))}
            </ul>
          )}
        </div>
      )}
    </ToolsBody>
  );
});

/** Composer (installed via active PHP) + Xdebug on-demand toggle. */
const ComposerSection = memo(function ComposerSection() {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const { config, refresh } = useStore();
  const [composer, setComposer] = useState<ComposerToolStatus | null>(null);
  const composerInstalled = composer ? composer.installed : null;
  const ownComposer = composer?.source === 'envkit';
  const [pieInstalled, setPieInstalled] = useState<boolean | null>(null);
  const [xdebug, setXdebug] = useState<XdebugStatus | null>(null);
  const breakpointsSeen = useSeenFeature('feat-xdebug-breakpoints');
  const xdebugOn = config?.general?.xdebug === true;

  useEffect(() => {
    void (async () => {
      try {
        setComposer(await envkit.composer.status());
        setPieInstalled((await envkit.pie.status()).installed);
        setXdebug(await envkit.xdebug.status());
      } catch {
        // ignore
      }
    })();
  }, []);

  return (
    <ToolsBody>
      <ToolRow
        mark="composer"
        name={t('settings.tools.composer')}
        installed={composerInstalled}
        detail={composer?.source === 'system' ? t('settings.tools.composerSystem', { path: composer.dir }) : undefined}
        action={
          <Button
            busy={isBusy('composer-install')}
            size="sm"
            variant={composerInstalled === false ? 'primary' : 'ghost'}
            onClick={() =>
              runAction({
                key: 'composer-install',
                label: ownComposer ? 'Reinstall Composer' : 'Install Composer',
                global: true,
                run: async () => {
                  const result = await envkit.composer.install();
                  setComposer(result);
                  await refresh();
                },
              })
            }
          >
            {ownComposer ? t('settings.common.reinstall') : t('settings.tools.installComposer')}
          </Button>
        }
      />
      <ToolRow
        mark="pie"
        name={t('settings.tools.pie')}
        installed={pieInstalled}
        action={
          <Button
            busy={isBusy('pie-install')}
            size="sm"
            // One primary per view: while Composer is missing, installing it is the next step.
            variant={pieInstalled === false && composerInstalled !== false ? 'primary' : 'ghost'}
            onClick={() =>
              runAction({
                key: 'pie-install',
                label: pieInstalled ? 'Reinstall PIE' : 'Install PIE',
                global: true,
                run: async () => {
                  const result = await envkit.pie.install();
                  setPieInstalled(result.installed);
                  await refresh();
                },
              })
            }
          >
            {pieInstalled ? t('settings.common.reinstall') : t('settings.tools.installPie')}
          </Button>
        }
      >
        <p className="ps-12 text-xs leading-relaxed text-text-muted">
          <Trans i18nKey="settings.tools.pieHint" components={{ code: <code /> }} />
        </p>
      </ToolRow>
      <div>
        <Toggle
          label={t('settings.tools.xdebug')}
          checked={config?.general?.xdebug === true}
          onChange={(c) =>
            runAction({
              key: 'xdebug-toggle',
              label: t('settings.tools.updateXdebug'),
              global: true,
              run: async () => {
                // Turning it on fetches Xdebug first when it's missing (Windows
                // PECL), so the toggle works with no manual install step.
                if (c && xdebug && !xdebug.available && xdebug.canInstall) {
                  setXdebug(await envkit.xdebug.install());
                }
                await envkit.settings.save({ general: { xdebug: c } });
                setXdebug(await envkit.xdebug.status());
                await refresh();
              },
            })
          }
        />
        <Hint className="mt-1">{t('settings.tools.xdebugHint')}</Hint>
        {xdebug && xdebug.phpVersion && (
          <p className={cn('mt-1 text-xs', xdebug.available ? 'text-success' : 'text-text-muted')}>
            {xdebug.available
              ? t('settings.tools.xdebugReady', { version: xdebug.phpVersion })
              : xdebug.canInstall
                ? t('settings.tools.xdebugWillInstall', { version: xdebug.phpVersion })
                : envkit.platform === 'linux'
                  ? t('settings.tools.xdebugMissingLinux', { version: xdebug.phpVersion })
                  : <Trans i18nKey="settings.tools.xdebugMissingMac" values={{ version: xdebug.phpVersion }} components={{ code: <code /> }} />}
          </p>
        )}
        <div className="mt-3 ps-12">
          <Toggle
            label={
              <span className="inline-flex items-center gap-2">
                {t('settings.tools.xdebugBreakpoints')}
                {!breakpointsSeen.seen && <NewDot title={t('nav.newFeature')} />}
              </span>
            }
            checked={xdebugOn && config?.general?.xdebug_breakpoints === true}
            disabled={!xdebugOn}
            onChange={(c) =>
              runAction({
                key: 'xdebug-breakpoints-toggle',
                label: t('settings.tools.xdebugBreakpoints'),
                global: true,
                run: async () => {
                  breakpointsSeen.markSeen();
                  await envkit.settings.save({ general: { xdebug_breakpoints: c } });
                  await refresh();
                },
              })
            }
          />
          <Hint className="mt-1">
            {xdebugOn ? t('settings.tools.xdebugBreakpointsHint') : t('settings.tools.xdebugBreakpointsNeedsXdebug')}
          </Hint>
        </div>
      </div>
    </ToolsBody>
  );
});

/** Your own domain: the connected account, and anything EnvKit still has to remove from it. */
function OwnDomainConnection({ activeShares }: { activeShares: number }) {
  const { t } = useTranslation();
  const toast = useToast();
  const [status, setStatus] = useState<OwnDomainStatus | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let alive = true;
    void envkit.share.ownDomain.status().then((next) => {
      if (alive) setStatus(next);
    });
    return () => {
      alive = false;
    };
  }, [activeShares]);

  if (!status || (!status.connected && status.pending.length === 0 && !status.error)) return null;

  const run = async (work: () => Promise<unknown>) => {
    setBusy(true);
    try {
      await work();
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e));
    } finally {
      setStatus(await envkit.share.ownDomain.status());
      setBusy(false);
    }
  };

  return (
    <div className="mt-3 flex flex-col gap-1.5 border-t border-border pt-3">
      <div className="flex items-center gap-3">
        <p className="text-sm text-foreground">
          {status.connected ? t('settings.sharing.ownDomainConnected') : t('settings.sharing.ownDomainNotConnected')}
        </p>
        {status.connected && (
          <Button
            size="sm"
            className="ms-auto"
            disabled={busy}
            onClick={() => void run(() => envkit.share.ownDomain.disconnect())}
          >
            {t('settings.sharing.ownDomainDisconnect')}
          </Button>
        )}
      </div>
      <Hint>{t('settings.sharing.ownDomainDisconnectHint')}</Hint>
      {status.error && <OwnDomainListError error={status.error} />}
      {status.pending.length > 0 && (
        <div className="flex flex-col gap-1.5">
          <p className="text-xs font-medium text-text-secondary">{t('settings.sharing.ownDomainPendingTitle')}</p>
          {status.pending.map((p) => (
            <div key={p.hostname} className="flex flex-col">
              <span dir="ltr" className="text-start font-mono text-xs text-foreground">
                {p.hostname}
              </span>
              <span className="text-xs text-text-muted">{t(`settings.sharing.ownDomainPending.${p.reason}`)}</span>
            </div>
          ))}
          <Button
            size="sm"
            className="self-start"
            busy={busy}
            disabled={busy || !status.connected}
            onClick={() => void run(() => envkit.share.ownDomain.retry())}
          >
            {t('settings.sharing.ownDomainRetry')}
          </Button>
        </div>
      )}
    </div>
  );
}

/** Public sharing: the active share plus the subdomain reserved to this install. */
const SharingSection = memo(function SharingSection() {
  const { t } = useTranslation();
  const toast = useToast();
  const [shares, setShares] = useState<ShareState[]>([]);
  const [reserved, setReserved] = useState<ReservedNames | null>(null);
  const [busy, setBusy] = useState(false);

  // Pushed state only — no poll, so an idle page costs no CPU.
  useEffect(() => {
    let alive = true;
    void envkit.share.state().then((state) => {
      if (alive) setShares(state);
    });
    const off = envkit.share.onChanged((state) => setShares(state));
    return () => {
      alive = false;
      off();
    };
  }, []);

  // Reserved names are only fetched when this panel is open — it is a network
  // call to the broker, and no other page needs it.
  const loadNames = useCallback(async () => {
    try {
      setReserved(await envkit.share.listNames());
    } catch {
      // Offline or not registered yet: the panel just shows no reservations.
      setReserved(null);
    }
  }, []);

  useEffect(() => {
    void loadNames();
  }, [loadNames, shares.length]);

  const release = async (subdomain: string) => {
    setBusy(true);
    try {
      await envkit.share.releaseName(subdomain);
      toast.success(t('settings.sharing.releasedToast', { name: subdomain }));
      await loadNames();
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  const stop = async (site?: string) => {
    setBusy(true);
    try {
      await envkit.share.stop(site);
      toast.success(t('settings.sharing.stoppedToast'));
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <ToolsBody>
      <Hint>{t('settings.sharing.hint', { domain: SHARE_DOMAIN })}</Hint>
      {shares.length > 0 ? (
        <div className="flex flex-col gap-2">
          {shares.map((share) => (
            <div key={share.site} className="flex flex-col gap-1">
              <div className="flex items-center gap-3">
                <StatusPill
                  state={
                    share.status === 'live'
                      ? 'running'
                      : share.status === 'stopped' || share.status === 'expired'
                        ? 'error'
                        : 'starting'
                  }
                  className="shrink-0"
                >
                  {share.status === 'live'
                    ? t('siteDetail.share.live')
                    : share.status === 'reconnecting'
                      ? t('siteDetail.share.reconnecting')
                      : share.status === 'expired'
                        ? t('siteDetail.share.expired')
                        : share.status === 'stopped'
                          ? t('siteDetail.share.provider.ended')
                          : t('siteDetail.share.starting')}
                </StatusPill>
                <span title={t(providerNameKey(share.provider))} className="inline-flex shrink-0">
                  <ShareProviderLogo provider={share.provider} size={14} />
                </span>
                {share.hostname && (
                  <Button
                    variant="link"
                    size="sm"
                    dir="ltr"
                    className="min-w-0 shrink font-mono [&>span]:min-w-0"
                    title={share.url}
                    onClick={() => void envkit.shell.openExternal(share.url)}
                  >
                    <span className="truncate">{share.hostname}</span>
                  </Button>
                )}
                <span className="min-w-0 truncate text-xs text-text-muted">
                  {t('settings.sharing.servingSite', { site: share.site })}
                </span>
                <Button
                  size="sm"
                  className="ms-auto shrink-0"
                  busy={busy}
                  disabled={busy}
                  onClick={() => void stop(share.site)}
                >
                  {t('siteDetail.share.stop')}
                </Button>
              </div>
              {share.error && <Hint>{share.error}</Hint>}
            </div>
          ))}
          {shares.length > 1 && (
            <Button
              size="sm"
              className="self-end"
              busy={busy}
              disabled={busy}
              onClick={() => void stop()}
            >
              {t('settings.sharing.stopAll')}
            </Button>
          )}
        </div>
      ) : (
        <p className="text-sm text-text-muted">{t('settings.sharing.idle')}</p>
      )}
      {reserved && reserved.names.length > 0 && (
        <div className="mt-3 flex flex-col gap-1.5 border-t border-border pt-3">
          <p className="text-xs text-text-muted">
            {t('settings.sharing.reservedTitle', {
              count: reserved.names.length,
              max: reserved.max,
            })}
          </p>
          {reserved.names.map((n) => (
            <div key={n.subdomain} className="flex items-center gap-3">
              <span className="font-mono text-xs text-foreground">{n.hostname}</span>
              {n.inUse && (
                <span className="text-2xs text-text-muted">
                  {t('settings.sharing.reservedInUse')}
                </span>
              )}
              <Button
                size="sm"
                className="ms-auto"
                disabled={busy || n.inUse}
                title={n.inUse ? t('settings.sharing.reservedInUse') : undefined}
                onClick={() => void release(n.subdomain)}
              >
                {t('settings.sharing.release')}
              </Button>
            </div>
          ))}
          <Hint>{t('settings.sharing.reservedHint')}</Hint>
        </div>
      )}
      <OwnDomainConnection activeShares={shares.length} />
      <Hint className="mt-1">{t('settings.sharing.publicWarning')}</Hint>
    </ToolsBody>
  );
});

/** Terminal experience: auto-install Cmder/Clink for rich tab completion. */
const MAC_TERMINAL_FEATURE = 'feat-settings-terminal-app';

/** Tools → Terminal on macOS: which terminal app Site → Terminal opens. */
const MacTerminalSection = memo(function MacTerminalSection() {
  const { t } = useTranslation();
  const toast = useToast();
  const { config, refresh } = useStore();
  const feature = useSeenFeature(MAC_TERMINAL_FEATURE);
  const [apps, setApps] = useState<{ id: string; name: string }[] | null>(null);
  const [busy, setBusy] = useState(false);
  const chosen = config?.general?.terminal_app ?? '';

  useEffect(() => {
    void (async () => {
      try {
        setApps((await envkit.terminalApps?.list()) ?? []);
      } catch {
        setApps([]);
      }
    })();
  }, []);

  // A saved app that is no longer installed shows as Terminal.app, which is what opens.
  const value = apps?.some((a) => a.id === chosen) ? chosen : '';
  const options = [
    { value: '', label: t('settings.terminal.macDefault') },
    ...(apps ?? []).filter((a) => a.id !== 'terminal').map((a) => ({ value: a.id, label: a.name })),
  ];

  return (
    <ToolsBody>
      <Field label={t('settings.terminal.macLabel')}>
        {!feature.seen && <NewDot title={t('nav.newFeature')} />}
        <Dropdown
          className="max-w-sm"
          ariaLabel={t('settings.terminal.macLabel')}
          value={value}
          disabled={apps === null || busy}
          options={options}
          onChange={async (v) => {
            feature.markSeen();
            setBusy(true);
            try {
              await envkit.settings.save({ general: { terminal_app: v } });
              await refresh();
            } catch (e) {
              toast.error(e instanceof Error ? e.message : String(e), { reported: false });
            } finally {
              setBusy(false);
            }
          }}
        />
      </Field>
      <Hint>{apps === null ? t('settings.common.checking') : t('settings.terminal.macNote')}</Hint>
    </ToolsBody>
  );
});

const TerminalSection = memo(function TerminalSection() {
  const { t } = useTranslation();
  const toast = useToast();
  const { config, refresh } = useStore();
  const [status, setStatus] = useState<CmderInfo | null>(null);
  const [wtInstalled, setWtInstalled] = useState(false);
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState('');

  const enabled = config?.general?.enhanced_terminal !== false;
  const existingFeature = useSeenFeature(CMDER_EXISTING_FEATURE);
  const ownLaunchFeature = useSeenFeature(CMDER_OWN_LAUNCH_FEATURE);
  const openInFeature = useSeenFeature(CMDER_OPEN_IN_FEATURE);
  const linked = status?.linked === true;
  const openInCmder = config?.general?.terminal_app === 'cmder';

  const setOpenInCmder = async (on: boolean) => {
    openInFeature.markSeen();
    setBusy(true);
    try {
      await envkit.settings.save({ general: { terminal_app: on ? 'cmder' : '' } });
      await refresh();
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e), { reported: false });
    } finally {
      setBusy(false);
    }
  };

  const setOwnLaunch = async (on: boolean) => {
    ownLaunchFeature.markSeen();
    setBusy(true);
    try {
      setStatus(await envkit.cmder.setOwnLaunch(on));
      await refresh();
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e), { reported: false });
    } finally {
      setBusy(false);
    }
  };

  const useExisting = async () => {
    existingFeature.markSeen();
    const picked = await envkit.dialog.pickDirectory(status?.linked ? status.dir : undefined);
    if (!picked) return;
    setBusy(true);
    try {
      const next = await envkit.cmder.link(picked);
      setStatus(next);
      await refresh();
      toast.success(t('settings.terminal.linkedToast', { dir: next.dir }));
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e), { reported: false });
    } finally {
      setBusy(false);
    }
  };

  const useOwnCopy = async () => {
    setBusy(true);
    try {
      setStatus(await envkit.cmder.unlink());
      await refresh();
      toast.success(t('settings.terminal.unlinkedToast'));
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  useEffect(() => {
    void (async () => {
      try {
        setStatus(await envkit.cmder.status());
      } catch {
        // ignore
      }
      try {
        setWtInstalled((await envkit.cmder.wtStatus()).installed);
      } catch {
        // ignore
      }
    })();
    const off = envkit.cmder.onProgress((m) => setProgress(m));
    return off;
  }, []);

  const install = async () => {
    setBusy(true);
    setProgress('');
    try {
      setStatus(await envkit.cmder.install());
      toast.success(t('settings.terminal.installedToast'));
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
      setProgress('');
    }
  };

  const toggle = async (on: boolean) => {
    setBusy(true);
    try {
      await envkit.settings.save({ general: { enhanced_terminal: on } });
      await refresh();
      // Turning it on auto-installs Cmder if it isn't there yet.
      if (on && !status?.installed) {
        setProgress('');
        setStatus(await envkit.cmder.install());
        toast.success(t('settings.terminal.installedToast'));
      }
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
      setProgress('');
    }
  };

  return (
    <ToolsBody>
      <div className="flex flex-col gap-3">
        <Toggle
          label={t('settings.terminal.useClink')}
          checked={enabled}
          disabled={busy}
          onChange={(c) => void toggle(c)}
        />
      </div>
      <div className="flex items-center gap-3">
        <span className="text-sm text-foreground">{t('settings.terminal.cmder')}</span>
        {status === null ? (
          <span className="text-xs text-text-muted">{t('settings.common.checking')}</span>
        ) : status.installed ? (
          <span className="text-xs text-success">{t('settings.common.installed')}</span>
        ) : (
          <span className="text-xs text-text-muted">{t('settings.common.notInstalled')}</span>
        )}
        {status?.exePath && (
          <Button
            size="sm"
            className="ms-auto"
            disabled={busy}
            onClick={async () => {
              try {
                await envkit.cmder.open();
              } catch (e) {
                toast.error(
                  `${t('settings.terminal.openFailed')}: ${e instanceof Error ? e.message : String(e)}`,
                );
              }
            }}
          >
            {t('settings.terminal.openCmder')}
          </Button>
        )}
        {status?.installed && (
          <Button
            size="sm"
            disabled={busy}
            onClick={async () => {
              try {
                const res = await envkit.cmder.relink();
                if (res.linked) toast.success(t('settings.terminal.relinked'));
                else toast.error(t('settings.terminal.relinkFailed'), { reported: false });
              } catch (e) {
                toast.error(e instanceof Error ? e.message : String(e));
              }
            }}
          >
            {t('settings.terminal.relink')}
          </Button>
        )}
        {!linked && (
          <Button
            size="sm"
            className={status?.exePath ? '' : 'ms-auto'}
            disabled={busy}
            onClick={install}
          >
            {status?.installed ? t('settings.common.reinstall') : t('settings.terminal.installCmder')}
          </Button>
        )}
      </div>
      {status !== null && (
        <div className="flex items-center gap-3">
          <div className="min-w-0">
            <p className="text-sm text-foreground">{t('settings.terminal.cmderFolder')}</p>
            <p className="truncate font-mono text-xs text-text-muted" title={status.dir}>
              {status.dir}
            </p>
          </div>
          {linked ? (
            <>
              <Button size="sm" className="ms-auto" disabled={busy} onClick={() => void useExisting()}>
                {t('settings.terminal.changeExisting')}
              </Button>
              <Button size="sm" disabled={busy} onClick={() => void useOwnCopy()}>
                {t('settings.terminal.useOwnCopy')}
              </Button>
            </>
          ) : (
            <Button size="sm" className="ms-auto" disabled={busy} onClick={() => void useExisting()}>
              {!existingFeature.seen && <NewDot title={t('nav.newFeature')} />}
              {t('settings.terminal.useExisting')}
            </Button>
          )}
        </div>
      )}
      {linked && (
        <>
          <Toggle
            label={
              <span className="inline-flex items-center gap-2">
                {t('settings.terminal.ownLaunch')}
                {!ownLaunchFeature.seen && <NewDot title={t('nav.newFeature')} />}
              </span>
            }
            checked={status?.ownLaunch === true}
            disabled={busy}
            onChange={(c) => void setOwnLaunch(c)}
          />
          <Hint>{status?.ownLaunch ? t('settings.terminal.ownLaunchNote') : t('settings.terminal.linkedNote')}</Hint>
        </>
      )}
      {status?.installed && (
        <>
          <Toggle
            label={
              <span className="inline-flex items-center gap-2">
                {t('settings.terminal.openInCmder')}
                {!openInFeature.seen && <NewDot title={t('nav.newFeature')} />}
              </span>
            }
            checked={openInCmder}
            disabled={busy}
            onChange={(c) => void setOpenInCmder(c)}
          />
          <Hint>{t('settings.terminal.openInCmderNote')}</Hint>
        </>
      )}
      {status?.installed && wtInstalled && (
        <div className="flex items-center gap-3">
          <span className="text-sm text-foreground">{t('settings.terminal.wtProfile')}</span>
          <Button
            size="sm"
            className="ms-auto"
            disabled={busy}
            onClick={async () => {
              try {
                const res = await envkit.cmder.addToWindowsTerminal();
                if (res.ok) toast.success(t('settings.terminal.wtAdded'));
                else toast.error(res.message || t('settings.terminal.wtFailed'));
              } catch (e) {
                toast.error(e instanceof Error ? e.message : String(e));
              }
            }}
          >
            {t('settings.terminal.wtAdd')}
          </Button>
        </div>
      )}
      <Hint className="mt-1">{t('settings.terminal.clinkNote')}</Hint>
      {status?.installed && <CmderAliases />}
      {status?.installed && status.initBat && (
        <div className="mt-3 rounded-lg border border-border bg-background/40 p-3">
          <p className="text-xs font-medium text-foreground">
            {t('settings.terminal.guideTitle')}
          </p>
          <p className="mt-1 text-xs text-text-muted">{t('settings.terminal.guideDesc')}</p>
          {[
            { key: 'plain', label: t('settings.terminal.guidePlain'), cmd: `cmd.exe /k "${status.initBat}"` },
            {
              key: 'here',
              label: t('settings.terminal.guideHere'),
              cmd: `cmd.exe /K "cd /d "%cd%" && ${status.initBat}"`,
            },
            {
              key: 'vscode',
              label: t('settings.terminal.guideVscode'),
              // Ready-to-paste profile with the real install path (issue #52) —
              // Cmder sets no CMDER_ROOT env var, so the path must be literal.
              cmd: [
                `"Cmder": {`,
                `  "path": ["\${env:windir}\\\\Sysnative\\\\cmd.exe", "\${env:windir}\\\\System32\\\\cmd.exe"],`,
                `  "args": ["/K", "${status.initBat.replace(/\\/g, '\\\\')}"]`,
                `}`,
              ].join('\n'),
            },
          ].map((snip) => (
            <div key={snip.key} className="mt-2">
              <p className="text-2xs text-text-muted">{snip.label}</p>
              <div className="mt-1 flex items-center gap-2 rounded-md border border-border bg-surface/60 px-2.5 py-1.5">
                <code className="min-w-0 flex-1 truncate font-mono text-xs text-foreground [overflow-wrap:anywhere]">
                  {snip.cmd}
                </code>
                <CopyButton value={snip.cmd} iconSize={13} toast={t('settings.terminal.copied')} />
              </div>
            </div>
          ))}
        </div>
      )}
      {progress && <p className="text-xs text-text-muted">{progress}</p>}
    </ToolsBody>
  );
});

/**
 * The user's Cmder aliases (`config/user_aliases.cmd`), editable in place, so
 * `art=php artisan $*` & co. need no hand-editing of the file.
 * The engine keeps every other line of the file; EnvKit's own projects alias
 * shows up read-only because Settings owns it.
 */
const CmderAliases = memo(function CmderAliases() {
  const { t } = useTranslation();
  const toast = useToast();
  const [aliases, setAliases] = useState<CmderAliasInfo[] | null>(null);
  const [name, setName] = useState('');
  const [command, setCommand] = useState('');
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    void envkit.cmder
      .listAliases()
      .then(setAliases)
      .catch((e: unknown) => {
        setAliases([]);
        toast.error(e instanceof Error ? e.message : String(e));
      });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const trimmedName = name.trim();
  const trimmedCommand = command.trim();
  const nameOk = isValidCmderAliasName(trimmedName);
  const canSave = nameOk && trimmedCommand !== '' && !busy;
  const editing = aliases?.some((a) => a.name.toLowerCase() === trimmedName.toLowerCase());

  const save = async () => {
    if (!canSave) return;
    setBusy(true);
    try {
      setAliases(await envkit.cmder.saveAlias(trimmedName, trimmedCommand));
      setName('');
      setCommand('');
      toast.success(t('settings.terminal.aliasSaved', { name: trimmedName }));
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  const remove = async (alias: CmderAliasInfo) => {
    setBusy(true);
    try {
      setAliases(await envkit.cmder.removeAlias(alias.name));
      toast.success(t('settings.terminal.aliasRemoved', { name: alias.name }));
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="mt-3 rounded-lg border border-border bg-background/40 p-3">
      <p className="text-xs font-medium text-foreground">{t('settings.terminal.aliasesTitle')}</p>
      <p className="mt-1 text-xs text-text-muted">{t('settings.terminal.aliasesHint')}</p>
      {aliases && aliases.length > 0 && (
        <ul className="mt-2 flex flex-col gap-1">
          {aliases.map((alias) => (
            <li
              key={alias.name}
              className="flex items-center gap-2 rounded-md border border-border bg-surface/60 px-2.5 py-1.5"
            >
              <code className="shrink-0 font-mono text-xs text-foreground">{alias.name}</code>
              <span className="text-xs text-text-muted">=</span>
              <code className="min-w-0 flex-1 truncate font-mono text-xs text-text-secondary [overflow-wrap:anywhere]">
                {alias.command}
              </code>
              {alias.managed ? (
                <span className="shrink-0 text-2xs text-text-muted">
                  {t('settings.terminal.aliasManaged')}
                </span>
              ) : (
                <>
                  <IconButton
                    size="sm"
                    disabled={busy}
                    onClick={() => {
                      setName(alias.name);
                      setCommand(alias.command);
                    }}
                    label={t('settings.terminal.aliasEdit')}
                  >
                    <Icon name="edit" size={13} />
                  </IconButton>
                  <IconButton
                    size="sm"
                    tone="danger"
                    disabled={busy}
                    onClick={() => void remove(alias)}
                    label={t('settings.terminal.aliasRemove')}
                  >
                    <Icon name="dismiss" size={13} />
                  </IconButton>
                </>
              )}
            </li>
          ))}
        </ul>
      )}
      {aliases && aliases.length === 0 && (
        <p className="mt-2 text-xs text-text-muted">{t('settings.terminal.aliasesEmpty')}</p>
      )}
      <div className="mt-2 flex items-center gap-2">
        <Input
          controlSize="sm"
          className="w-32 shrink-0 font-mono"
          value={name}
          spellCheck={false}
          placeholder={t('settings.terminal.aliasName')}
          aria-label={t('settings.terminal.aliasName')}
          onChange={(e) => setName(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter') void save();
          }}
        />
        <span className="text-xs text-text-muted">=</span>
        <Input
          controlSize="sm"
          className="min-w-0 flex-1 font-mono"
          value={command}
          spellCheck={false}
          placeholder={t('settings.terminal.aliasCommand')}
          aria-label={t('settings.terminal.aliasCommand')}
          onChange={(e) => setCommand(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter') void save();
          }}
        />
        <Button size="sm" variant="primary" className="shrink-0" disabled={!canSave} onClick={() => void save()}>
          {editing ? t('settings.terminal.aliasSave') : t('settings.terminal.aliasAdd')}
        </Button>
      </div>
      {trimmedName !== '' && !nameOk && (
        <p className="mt-1 text-xs text-warning">{t('settings.terminal.aliasInvalidName')}</p>
      )}
    </div>
  );
});

/** Install Git (with Git Bash) and the GitHub CLI locally. */
const DevCliSection = memo(function DevCliSection() {
  const { t } = useTranslation();
  const isWin = envkit.platform === 'win32';
  const [panel, setPanel] = useState<{
    git: {
      installed: boolean;
      version: string | null;
      bundledVersion: string;
      updateAvailable: boolean;
      source: 'bundled' | 'system' | null;
    };
    gh: boolean;
    ghInfo?: GhInfo;
    laravel: boolean;
    gitContextMenu: boolean | null;
  } | null>(null);
  const ghSeen = useSeenFeature('feat-tools-gh-update');

  const refreshGit = async () => {
    const git = await envkit.git.status();
    setPanel((prev) =>
      prev
        ? {
            ...prev,
            git: {
              installed: git.installed,
              version: git.version,
              bundledVersion: git.bundledVersion,
              updateAvailable: git.updateAvailable,
              source: git.source,
            },
          }
        : prev,
    );
  };

  useEffect(() => {
    let cancelled = false;
    void envkit.cli.panelStatus().then((status) => {
      if (!cancelled) setPanel(status);
    });
    return () => {
      cancelled = true;
    };
  }, []);

  return (
    <ToolsBody>
      <div className="flex flex-col gap-3">
        <CliToolRow
          mark="git"
          name={isWin ? t('settings.cli.git') : t('settings.cli.gitMac')}
          api={envkit.git}
          installed={panel?.git.installed ?? null}
          versionLabel={
            panel?.git.version
              ? t('settings.cli.gitVersion', { version: panel.git.version })
              : undefined
          }
          metaLabel={
            panel?.git.updateAvailable
              ? t('settings.cli.gitUpdateAvailable', { version: panel.git.bundledVersion })
              : panel?.git.installed && panel.git.source === 'system'
                ? t('settings.cli.gitSystemInstall')
                : undefined
          }
          metaWarning={panel?.git.updateAvailable ?? false}
          primaryActionLabel={
            panel?.git.updateAvailable ? t('settings.common.update') : undefined
          }
          onInstalledChange={() => void refreshGit()}
          // The engine installs Git on Windows and macOS only ("Git install is only supported on
          // Windows and macOS", src/engine/git.ts): on Linux the row shows what was found.
          missingHint={envkit.platform === 'linux' ? t('settings.cli.gitLinuxMissing') : undefined}
        />
        {isWin && panel?.git.installed && (
          <GitBashContextMenuRow
            enabled={panel.gitContextMenu}
            onEnabledChange={(enabled) =>
              setPanel((prev) => (prev ? { ...prev, gitContextMenu: enabled } : prev))
            }
          />
        )}
        {isWin && (
          <CliToolRow
            mark="gh"
            name={t('settings.cli.gh')}
            api={envkit.gh}
            installed={panel?.gh ?? null}
            metaLabel={ghDetail(t, panel?.ghInfo)}
            metaWarning={panel?.ghInfo?.updateAvailable ?? false}
            primaryActionLabel={
              panel?.ghInfo?.updateAvailable ? t('settings.common.update') : undefined
            }
            badge={
              panel?.ghInfo?.updateAvailable && !ghSeen.seen ? (
                <NewDot title={t('nav.newFeature')} />
              ) : undefined
            }
            onInstallClick={() => {
              if (panel?.ghInfo?.updateAvailable) ghSeen.markSeen();
            }}
            onInstalledChange={() =>
              void envkit.gh
                .status()
                .then((gh) =>
                  setPanel((prev) => (prev ? { ...prev, gh: gh.installed, ghInfo: gh } : prev)),
                )
            }
          />
        )}
        {envkit.buildTools && <BuildToolsRow />}
      </div>
    </ToolsBody>
  );
});

/**
 * Build tools (Rust app): the C toolchain Rust needs to build Laravel for Rust apps. Windows:
 * EnvKit's MinGW-w64 (size and license shown before Install); macOS: Apple's Command Line Tools
 * (Install opens Apple's installer); Linux: the package to install. NEW until first used.
 */
function BuildToolsRow() {
  const { t } = useTranslation();
  const api = envkit.buildTools!;
  const seen = useSeenFeature('feat-build-tools');
  const [status, setStatus] = useState<BuildToolsStatus | null>(null);
  const [unanswered, setUnanswered] = useState(false);
  const [checking, setChecking] = useState(false);
  const check = async () => {
    setChecking(true);
    const s = await api.status().catch(() => null);
    if (s) setStatus(s);
    setUnanswered(buildToolsUnanswered(s));
    setChecking(false);
  };
  useEffect(() => {
    void check();
    // api is a stable bridge handle.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const meta =
    status?.kind === 'mingw'
      ? t('settings.cli.buildToolsMingw', { download: status.downloadMb, disk: ((status.diskMb ?? 0) / 1000).toFixed(1), license: status.license })
      : status?.kind === 'xcode'
        ? t('settings.cli.buildToolsXcode')
        : undefined;
  return (
    <CliToolRow
      mark="globalTools"
      name={status ? t('settings.cli.buildTools', { name: status.label }) : t('settings.cli.buildTools', { name: '' })}
      api={{ status: api.status, install: api.install, onProgress: api.onProgress }}
      installed={unanswered ? null : (status?.installed ?? null)}
      onInstalledChange={() => void check()}
      recheck={unanswered ? { busy: checking, run: () => void check() } : undefined}
      metaLabel={meta}
      missingHint={status && !status.installable ? status.hint : undefined}
      badge={!seen.seen ? <NewDot title={t('nav.newFeature')} /> : undefined}
      onInstallClick={seen.markSeen}
    />
  );
}

/** "Git Bash Here" Explorer context-menu toggle (shown once Git is installed). */
function GitBashContextMenuRow({
  enabled,
  onEnabledChange,
}: {
  enabled: boolean | null;
  onEnabledChange: (enabled: boolean) => void;
}) {
  const { t } = useTranslation();
  const toast = useToast();
  const [busy, setBusy] = useState(false);

  return (
    <div className="ms-3 border-s border-border ps-3">
      <Toggle
        label={t('settings.cli.gitBashContextMenu')}
        checked={enabled === true}
        disabled={busy || enabled === null}
        onChange={async (c) => {
          setBusy(true);
          try {
            const next = await envkit.git.setContextMenu(c);
            onEnabledChange(next);
            toast.success(
              c
                ? t('settings.cli.gitBashContextAdded')
                : t('settings.cli.gitBashContextRemoved'),
            );
          } catch (e) {
            toast.error(e instanceof Error ? e.message : String(e));
          } finally {
            setBusy(false);
          }
        }}
      />
      <Hint className="mt-1">{t('settings.cli.gitBashContextHint')}</Hint>
    </div>
  );
}

interface CliToolApi {
  status: () => Promise<{ installed: boolean | null }>;
  install: () => Promise<{ installed: boolean | null }>;
  onProgress: (callback: (message: string) => void) => () => void;
}

/**
 * One tool as a row: brand tile, name + state (and an optional detail line),
 * the action on the end. Shared by Composer/PIE and the CLI installers.
 */
function ToolRow({
  mark,
  name,
  installed,
  checkFailed = false,
  detail,
  detailTone = 'muted',
  action,
  badge,
  children,
}: {
  mark: ToolMarkId;
  name: string;
  installed: boolean | null;
  /** The check ended without an answer: `installed` stays null, but nothing is running. */
  checkFailed?: boolean;
  detail?: ReactNode;
  detailTone?: 'muted' | 'warning';
  action: ReactNode;
  /** Beside the name (a NEW dot). */
  badge?: ReactNode;
  children?: ReactNode;
}) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-2 border-b border-border/60 pb-4 last:border-b-0 last:pb-0">
      <div className="flex min-w-0 items-center gap-3">
        <ToolTile id={mark} size={36} />
        <div className="flex min-w-0 flex-1 flex-col gap-0.5">
          <div className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1">
            <span dir="auto" className="min-w-0 break-words text-sm font-semibold text-foreground">{name}</span>
            {badge}
            {installed === null ? (
              <span className="text-xs text-text-muted">{t(checkFailed ? 'settings.common.checkFailed' : 'settings.common.checking')}</span>
            ) : (
              <StatusPill state={installed ? 'ready' : 'notSetUp'}>
                {installed ? t('settings.common.installed') : t('settings.common.notInstalled')}
              </StatusPill>
            )}
          </div>
          {detail && (
            <span className={cn('truncate text-xs', detailTone === 'warning' ? 'text-warning' : 'text-text-muted')} title={typeof detail === 'string' ? detail : undefined}>{detail}</span>
          )}
        </div>
        <div className="shrink-0">{action}</div>
      </div>
      {children}
    </div>
  );
}

/** One installable CLI row: status badge + Install/Reinstall with progress. */
function CliToolRow({
  mark,
  name,
  api,
  installed,
  onInstalledChange,
  recheck,
  versionLabel,
  metaLabel,
  metaWarning = false,
  primaryActionLabel,
  missingHint,
  badge,
  onInstallClick,
}: {
  mark: ToolMarkId;
  name: string;
  api: CliToolApi;
  installed: boolean | null;
  onInstalledChange: (installed: boolean) => void;
  /** The last check had no answer: the row offers another one in place of the install. */
  recheck?: { busy: boolean; run: () => void };
  versionLabel?: string;
  metaLabel?: string;
  metaWarning?: boolean;
  primaryActionLabel?: string;
  /** EnvKit cannot install this tool here (Git on Linux): no button, and this text when it is missing. */
  missingHint?: string;
  badge?: ReactNode;
  onInstallClick?: () => void;
}) {
  const { t } = useTranslation();
  const toast = useToast();
  const { refresh } = useStore();
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState('');

  useEffect(() => {
    const off = api.onProgress((m) => setProgress(m));
    return off;
    // api is a stable preload handle; intentionally run once.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const actionLabel =
    primaryActionLabel ??
    (installed ? t('settings.common.reinstall') : t('settings.common.install'));

  const install = async () => {
    onInstallClick?.();
    setBusy(true);
    setProgress('');
    try {
      const result = await api.install();
      onInstalledChange(result.installed === true);
      if (result.installed === true) toast.success(t('settings.cli.installedToast', { name }));
      await refresh();
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
      setProgress('');
    }
  };

  return (
    <ToolRow
      mark={mark}
      name={name}
      installed={installed}
      checkFailed={!!recheck && !recheck.busy}
      badge={badge}
      detail={missingHint && installed === false ? missingHint : progress || metaLabel || versionLabel}
      detailTone={!progress && metaWarning ? 'warning' : 'muted'}
      action={
        recheck ? (
          <Button size="sm" variant="ghost" busy={recheck.busy} disabled={busy} aria-label={`${t('settings.common.retry')} ${name}`} onClick={recheck.run}>
            {t('settings.common.retry')}
          </Button>
        ) : missingHint ? undefined :
        <Button
          size="sm"
          variant={installed === false || primaryActionLabel ? 'primary' : 'ghost'}
          busy={busy && !!progress}
          disabled={busy}
          aria-label={`${actionLabel} ${name}`}
          onClick={install}
        >
          {actionLabel}
        </Button>
      }
    />
  );
}

const GLOBAL_TOOL_MARK: Record<ComposerGlobalToolId, ToolMarkId> = {
  laravel: 'laravel',
  statamic: 'statamic',
  wp: 'wordpress',
};
const GLOBAL_TOOL_NAME_KEY: Record<ComposerGlobalToolId, string> = {
  laravel: 'settings.globalTools.laravel',
  statamic: 'settings.globalTools.statamic',
  wp: 'settings.globalTools.wp',
};
/** A first command to show under each tool. */
const GLOBAL_TOOL_EXAMPLE: Record<ComposerGlobalToolId, string> = {
  laravel: 'laravel new',
  statamic: 'statamic new',
  wp: 'wp core download',
};

type GlobalToolAction = 'install' | 'update' | 'remove';

/**
 * Composer-global CLIs (`laravel`, `statamic`, `wp`): installed version, the latest
 * release on Packagist (looked up when the tab opens or on "Check for updates",
 * cached in the main process), and Install / Update / Remove.
 */
const ComposerGlobalToolsSection = memo(function ComposerGlobalToolsSection() {
  const { t } = useTranslation();
  const toast = useToast();
  const { runAction, isBusy } = useAction();
  const { refresh } = useStore();
  const [tools, setTools] = useState<ComposerGlobalToolInfo[] | null>(null);
  const [composer, setComposer] = useState<ComposerToolStatus | null>(null);
  const [latest, setLatest] = useState<Partial<Record<ComposerGlobalToolId, ComposerGlobalToolLatestInfo>>>({});
  const [checking, setChecking] = useState(false);
  const [busy, setBusy] = useState<{ id: ComposerGlobalToolId; action: GlobalToolAction } | null>(null);
  const [progress, setProgress] = useState('');
  const [confirmRemove, setConfirmRemove] = useState<ComposerGlobalToolInfo | null>(null);
  const busyId = useRef<ComposerGlobalToolId | null>(null);

  const checkLatest = useCallback(async (force: boolean) => {
    setChecking(true);
    try {
      const list = await envkit.composerGlobal.latest(force);
      setLatest(Object.fromEntries(list.map((l) => [l.id, l])));
    } catch {
      // offline / Packagist down: the rows just don't show a latest version
    } finally {
      setChecking(false);
    }
  }, []);

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        const [list, comp] = await Promise.all([envkit.composerGlobal.list(), envkit.composer.status()]);
        if (cancelled) return;
        setTools(list);
        setComposer(comp);
      } catch {
        if (!cancelled) setTools([]);
      }
    })();
    void checkLatest(false);
    return () => {
      cancelled = true;
    };
  }, [checkLatest]);

  useEffect(
    () =>
      envkit.composerGlobal.onProgress(({ id, message }) => {
        if (busyId.current === id) setProgress(message);
      }),
    [],
  );

  const run = async (tool: ComposerGlobalToolInfo, action: GlobalToolAction) => {
    const name = t(GLOBAL_TOOL_NAME_KEY[tool.id]);
    busyId.current = tool.id;
    setBusy({ id: tool.id, action });
    setProgress('');
    try {
      const next = await envkit.composerGlobal.run(tool.id, action);
      setTools((prev) => (prev ? prev.map((x) => (x.id === next.id ? next : x)) : prev));
      if (action === 'remove') toast.success(t('settings.globalTools.removedToast', { name }));
      else if (action === 'update' && next.version)
        toast.success(t('settings.globalTools.updatedToast', { name, version: next.version }));
      else toast.success(t('settings.globalTools.installedToast', { name }));
      // Re-derive "update available" against the new version (served from cache).
      void checkLatest(false);
      await refresh();
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e));
    } finally {
      busyId.current = null;
      setBusy(null);
      setProgress('');
    }
  };

  const composerMissing = composer !== null && !composer.installed;
  const anyLatestError = Object.values(latest).some((l) => l?.error);

  return (
    <ToolsBody>
      {composerMissing && (
        <Callout
          tone="warning"
          actions={
            <Button
              busy={isBusy('composer-install')}
              size="sm"
              variant="primary"
              onClick={() =>
                runAction({
                  key: 'composer-install',
                  label: t('settings.tools.installComposer'),
                  global: true,
                  run: async () => {
                    setComposer(await envkit.composer.install());
                    await refresh();
                  },
                })
              }
            >
              {t('settings.tools.installComposer')}
            </Button>
          }
        >
          {t('settings.globalTools.needsComposer')}
        </Callout>
      )}
      <div className="flex flex-col gap-3">
        {(tools ?? []).map((tool) => {
          const name = t(GLOBAL_TOOL_NAME_KEY[tool.id]);
          const info = latest[tool.id];
          const rowBusy = busy?.id === tool.id;
          const showUpdate = globalToolShowsUpdate(tool, info);
          const parts: string[] = [];
          if (tool.installed && tool.version) parts.push(t('settings.globalTools.version', { version: tool.version }));
          if (showUpdate && info?.latest) {
            parts.push(t('settings.globalTools.updateAvailable', { version: info.latest }));
          } else if (tool.installed && tool.version && info?.latest) {
            parts.push(t('settings.globalTools.upToDate'));
          } else if (!tool.installed && info?.latest) {
            parts.push(t('settings.globalTools.latest', { version: info.latest }));
          }
          const disabled = busy !== null || composerMissing;
          return (
            <ToolRow
              key={tool.id}
              mark={GLOBAL_TOOL_MARK[tool.id]}
              name={name}
              installed={tool.installed}
              detail={(rowBusy && progress) || parts.join(' · ') || undefined}
              detailTone={!(rowBusy && progress) && showUpdate ? 'warning' : 'muted'}
              action={
                <div className="flex items-center gap-2">
                  {tool.installed ? (
                    <>
                      {(showUpdate || (rowBusy && busy?.action === 'update')) && (
                        <Button
                          size="sm"
                          variant="primary"
                          busy={rowBusy && busy?.action === 'update'}
                          disabled={disabled}
                          aria-label={`${t('settings.common.update')} ${name}`}
                          onClick={() => void run(tool, 'update')}
                        >
                          {t('settings.common.update')}
                        </Button>
                      )}
                      <Button
                        size="sm"
                        variant="ghost"
                        busy={rowBusy && busy?.action === 'remove'}
                        disabled={disabled}
                        aria-label={`${t('common.remove')} ${name}`}
                        onClick={() => setConfirmRemove(tool)}
                      >
                        {t('common.remove')}
                      </Button>
                    </>
                  ) : (
                    <Button
                      size="sm"
                      variant="primary"
                      busy={rowBusy}
                      disabled={disabled}
                      aria-label={`${t('settings.common.install')} ${name}`}
                      onClick={() => void run(tool, 'install')}
                    >
                      {t('settings.common.install')}
                    </Button>
                  )}
                </div>
              }
            >
              <p className="ps-12 text-xs text-text-muted">
                <code dir="ltr" className="font-mono">
                  {GLOBAL_TOOL_EXAMPLE[tool.id]}
                </code>
                <span className="mx-1.5" aria-hidden>
                  ·
                </span>
                <span dir="ltr" className="font-mono">
                  {tool.package}
                </span>
              </p>
            </ToolRow>
          );
        })}
        {tools === null && <p className="text-sm text-text-muted">{t('settings.common.checking')}</p>}
      </div>
      <div className="flex flex-wrap items-center gap-3">
        <Button size="sm" busy={checking} disabled={checking || busy !== null} onClick={() => void checkLatest(true)}>
          {t('settings.globalTools.checkUpdates')}
        </Button>
        {anyLatestError && !checking && (
          <span className="text-xs text-text-muted">{t('settings.globalTools.latestUnavailable')}</span>
        )}
      </div>
      <Hint>{t('settings.globalTools.pathHint')}</Hint>
      <ConfirmModal
        open={confirmRemove !== null}
        onClose={() => setConfirmRemove(null)}
        onConfirm={() => {
          if (confirmRemove) void run(confirmRemove, 'remove');
        }}
        title={t('settings.globalTools.removeTitle', {
          name: confirmRemove ? t(GLOBAL_TOOL_NAME_KEY[confirmRemove.id]) : '',
        })}
        message={t('settings.globalTools.removeBody', {
          command: confirmRemove?.command ?? '',
          package: confirmRemove?.package ?? '',
        })}
        confirmLabel={t('common.remove')}
      />
    </ToolsBody>
  );
});

const TOOL_PATH_MARKS = new Set<ToolMarkId>(['composer', 'pie', 'laravel', 'statamic', 'wordpress', 'git', 'gh']);

/** The owner's logo beside a PATH entry (a service, or one of the CLI tools). */
function PathMark({ service: owner }: { service: string }) {
  // The Composer global bin entry is owned by its first installed tool; WP-CLI's id is `wp`.
  const service = owner === 'wp' ? 'wordpress' : owner;
  return (
    <span className="flex size-7 shrink-0 items-center justify-center rounded-md bg-surface-raised/60 ring-1 ring-inset ring-border">
      {TOOL_PATH_MARKS.has(service as ToolMarkId) ? (
        <ToolMark id={service as ToolMarkId} size={15} />
      ) : (
        <ServiceLogo id={service} size={15} />
      )}
    </span>
  );
}

/** Pick which service folders are added to the Windows user PATH. */
const EnvironmentSection = memo(function EnvironmentSection() {
  const { t } = useTranslation();
  const toast = useToast();
  const { runAction, isBusy } = useAction();
  const { refresh } = useStore();
  const [envInfo, setEnvInfo] = useState<EnvInfo>({ candidates: [], selected: [], paths: [], scope: 'user' });
  const [selectedPaths, setSelectedPaths] = useState<Set<string>>(new Set());
  const [systemScope, setSystemScope] = useState(false);
  const [loading, setLoading] = useState(true);
  const ghFeature = useSeenAfterVisit('feat-env-path-gh', envInfo.candidates.some((c) => c.id === 'gh:bin'));

  useEffect(() => {
    let cancelled = false;
    void envkit.env.info().then((info) => {
      if (cancelled) return;
      const typed = info as EnvInfo;
      setEnvInfo(typed);
      setSelectedPaths(new Set(typed.selected));
      setSystemScope(typed.scope === 'machine');
      setLoading(false);
    });
    return () => {
      cancelled = true;
    };
  }, []);

  const persistSelection = async () => {
    await envkit.settings.save({
      general: { path_env_selected: [...selectedPaths], path_scope: systemScope ? 'machine' : 'user' },
    });
  };

  return (
    <ToolsBody className="max-w-2xl">
      <div className="flex gap-2">
        <Button
          size="sm"
          disabled={loading}
          onClick={() => setSelectedPaths(new Set(envInfo.candidates.map((c) => c.id)))}
        >
          {t('settings.environment.selectAll')}
        </Button>
        <Button size="sm" disabled={loading} onClick={() => setSelectedPaths(new Set())}>
          {t('settings.environment.selectNone')}
        </Button>
      </div>
      {/* The classic app's folders in the System Path, which win over the user Path (Windows). */}
      <SystemPathCleanupSection />
      {/* The machine-wide PATH is a Windows idea; elsewhere EnvKit writes the shell profiles. */}
      {envkit.platform === 'win32' && (
      <div>
        <Toggle
          checked={systemScope}
          disabled={loading}
          onChange={(c) => setSystemScope(c)}
          label={
            <span className="flex flex-col">
              <strong className="font-medium">{t('settings.environment.systemScope')}</strong>
              <span className="text-xs text-text-muted">
                {t('settings.environment.systemScopeHint')}
              </span>
            </span>
          }
        />
      </div>
      )}
      <div className="flex flex-col gap-2">
        {loading ? (
          <p className="text-sm text-text-muted">{t('settings.common.checking')}</p>
        ) : envInfo.candidates.length === 0 ? (
          <Empty>{t('settings.environment.empty')}</Empty>
        ) : (
          envInfo.candidates.map((c) => (
            <Toggle
              key={c.id}
              checked={selectedPaths.has(c.id)}
              onChange={(checked) =>
                setSelectedPaths((prev) => {
                  const next = new Set(prev);
                  if (checked) next.add(c.id);
                  else next.delete(c.id);
                  return next;
                })
              }
              label={
                <span className="flex min-w-0 items-center gap-3">
                  <PathMark service={c.service} />
                  <span className="flex min-w-0 flex-col">
                    <span className="flex items-center gap-1.5">
                      <strong className="font-medium">{c.label}</strong>
                      {c.id === 'gh:bin' && !ghFeature.seen && <NewDot title={t('nav.newFeature')} />}
                    </span>
                    <span dir="ltr" className="truncate font-mono text-xs text-text-muted" title={c.path}>{c.path}</span>
                  </span>
                </span>
              }
            />
          ))
        )}
      </div>
      <div className="flex items-center gap-2">
        <Button
          busy={isBusy('env-save')}
          size="sm"
          disabled={loading}
          onClick={() =>
            runAction({
              key: 'env-save',
              label: t('settings.environment.saveSelection'),
              successMessage: t('settings.environment.saved'),
              run: async () => {
                await persistSelection();
                await refresh();
              },
            })
          }
        >
          {t('settings.environment.saveSelection')}
        </Button>
        <Button
          busy={isBusy('env-sync')}
          size="sm"
          disabled={loading}
          onClick={() =>
            runAction({
              key: 'env-sync',
              label: t('settings.environment.updatePath'),
              global: true,
              successToast: false,
              run: async () => {
                await persistSelection();
                const result = await envkit.env.sync();
                if (result.ok) toast.success(t('settings.environment.pathUpdated'));
                else toast.error(result.message);
                await refresh();
              },
            })
          }
        >
          {t('settings.environment.updatePath')}
        </Button>
        <Button
          busy={isBusy('env-restart')}
          variant="primary"
          size="sm"
          disabled={loading}
          onClick={() =>
            runAction({
              key: 'env-restart',
              label: t('settings.environment.restartEnv'),
              global: true,
              successToast: false,
              run: async () => {
                await persistSelection();
                const result = await envkit.env.restart(true);
                if (result.ok) toast.success(t('settings.environment.envRestarted'));
                else toast.error(result.message);
              },
            })
          }
        >
          {t('settings.environment.restartEnv')}
        </Button>
      </div>
    </ToolsBody>
  );
});

type MigrateResult = Awaited<ReturnType<typeof envkit.sitesActions.migrateLaragon>>;

// Same selector Modal traps over (it doesn't export its helper).
const WIZARD_FOCUSABLE =
  'a[href], button:not([disabled]), input:not([disabled]):not([type="hidden"]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"]), [contenteditable="true"]';

/**
 * Dialog keyboard behaviour for the full-screen import wizards, which keep
 * their own takeover layout instead of Modal's card: Tab stays inside, focus
 * moves in on open and on each phase change (the button that started an import
 * unmounts), returns to the trigger on close, and Escape closes — except while
 * `locked` (an import is running; closing would hide its progress).
 * The wizard root needs `tabIndex={-1}`: the importing phase has nothing
 * focusable, so focus parks on the root.
 */
function useWizardFocusTrap(
  ref: RefObject<HTMLDivElement | null>,
  open: boolean,
  phase: string,
  locked: boolean,
  onClose: () => void,
) {
  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented) return;
      if (e.key === 'Escape') {
        if (!locked) onClose();
        return;
      }
      if (e.key !== 'Tab') return;
      const root = ref.current;
      if (!root) return;
      // A dialog stacked on top of the wizard owns Tab.
      const active = document.activeElement;
      const owner = active instanceof Element ? active.closest('[aria-modal="true"]') : null;
      if (owner && owner !== root) return;
      const items = Array.from(root.querySelectorAll<HTMLElement>(WIZARD_FOCUSABLE));
      const next = trapTabIndex(items.length, active instanceof HTMLElement ? items.indexOf(active) : -1, e.shiftKey);
      if (next === null) return;
      e.preventDefault();
      (items[next] ?? root).focus();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [ref, open, locked, onClose]);

  // Declared before the focus-in effect so it records the trigger, not the wizard.
  useEffect(() => {
    if (!open) return;
    const previous = document.activeElement;
    return () => {
      if (previous instanceof HTMLElement && previous.isConnected) previous.focus({ preventScroll: true });
    };
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const root = ref.current;
    if (root && !root.contains(document.activeElement)) {
      (root.querySelector<HTMLElement>(WIZARD_FOCUSABLE) ?? root).focus({ preventScroll: true });
    }
  }, [ref, open, phase]);
}

/** A labelled group of result chips (site names / extensions). */
/** Did a Laragon / XAMPP / WampServer import add or install anything? */
function xamppResultChanged(r: XamppMigrateResult): boolean {
  return r.added.length + r.databases.length + r.installedVersions.length + r.phpExtensions.length > 0;
}

/** One labelled list in an import result; an empty list is left out. */
function ResultRow({ label, items, tone }: { label: string; items: string[]; tone: 'added' | 'skipped' | 'ext' }) {
  if (items.length === 0) return null;
  const dot =
    tone === 'added' ? 'bg-success' : tone === 'skipped' ? 'bg-text-muted' : 'bg-primary';
  return (
    <div className="flex flex-col gap-1.5">
      <div className="flex items-center gap-2 text-xs font-medium text-text-secondary">
        <span className={`size-1.5 rounded-full ${dot}`} aria-hidden />
        {label}
        <span className="text-text-muted">({items.length})</span>
      </div>
      <div className="flex flex-wrap gap-1.5">
        {items.map((it) => (
          <span
            key={it}
            dir="ltr"
            className="rounded-md border border-border bg-surface/40 px-2 py-0.5 font-mono text-xs text-text-secondary"
          >
            {it}
          </span>
        ))}
      </div>
    </div>
  );
}

/**
 * The screen every import wizard (Laragon, XAMPP, WampServer, Herd) ends on.
 * `changed` = the import added or installed something; without it the title
 * is neutral ("Nothing new to import", no success check), so a re-import
 * doesn't celebrate. Empty lists are never shown.
 */
function ImportResult({
  title,
  changed,
  rows,
  notes,
  doneLabel,
  onDone,
}: {
  title: string;
  changed: boolean;
  rows: { label: string; items: string[]; tone: 'added' | 'skipped' | 'ext' }[];
  /** [label, text]: the label is translated, the text comes from the engine (English), so it is bidi-isolated. */
  notes: [label: string, text: string][];
  doneLabel: string;
  onDone: () => void;
}) {
  const { t } = useTranslation();
  const shown = rows.filter((r) => r.items.length > 0);
  return (
    <div className="flex flex-col items-center text-center">
      {changed ? (
        <div className="mb-5 flex size-20 items-center justify-center rounded-full bg-primary/15 text-primary ring-4 ring-primary/10">
          <Icon name="check" size={40} />
        </div>
      ) : (
        <div className="mb-5 flex size-20 items-center justify-center rounded-full bg-surface text-text-muted ring-4 ring-border/60">
          <Icon name="levelInfo" size={36} />
        </div>
      )}
      <div className="text-xl font-semibold text-foreground">
        {changed ? title : t('settings.laragon.nothingNewTitle')}
      </div>
      {(shown.length > 0 || notes.length > 0) && (
        <div className={cn(PANEL_CLASS, 'mt-4 flex w-full flex-col gap-2 p-4 text-start')}>
          {shown.map((r) => (
            <ResultRow key={r.label} label={r.label} items={r.items} tone={r.tone} />
          ))}
          {notes.map(([label, text]) => (
            <p key={text} className="text-xs text-text-muted">
              {label && `${label}: `}
              <bdi>{text}</bdi>
            </p>
          ))}
        </div>
      )}
      <Button variant="primary" className="mt-7" onClick={onDone}>
        {doneLabel}
      </Button>
    </div>
  );
}

/** Import projects (and PHP extensions) from a Laragon install. */
type WizardPhase = 'confirm' | 'importing' | 'result';

const LaragonMigrateSection = memo(function LaragonMigrateSection() {
  const { t } = useTranslation();
  const { refresh } = useStore();
  const toast = useToast();
  const [open, setOpen] = useState(false);
  const [phase, setPhase] = useState<WizardPhase>('confirm');
  const [rootPath, setRootPath] = useState('C:\\laragon');
  const [projectsPath, setProjectsPath] = useState('');
  const [stopServices, setStopServices] = useState(true);
  const [detected, setDetected] = useState<LaragonDetected | null>(null);
  const [progress, setProgress] = useState('');
  const [result, setResult] = useState<MigrateResult | null>(null);
  const titleId = useId();
  const wizardRef = useRef<HTMLDivElement>(null);
  const closeWizard = useCallback(() => setOpen(false), []);
  useWizardFocusTrap(wizardRef, open, phase, phase === 'importing', closeWizard);

  const openWizard = async () => {
    setResult(null);
    setProgress('');
    setPhase('confirm');
    setOpen(true);
    try {
      // Prefill with the detected root if present; leave empty otherwise (the input
      // placeholder shows the C:\laragon hint). The engine resolves the actual
      // default — don't duplicate that path here.
      const root = await envkit.sitesActions.laragonRoot();
      setRootPath(root);
      const info = await envkit.sitesActions.laragonDetect(root || undefined);
      setDetected(info);
      setProjectsPath(info.projectsRoots[0] || (await envkit.sitesActions.laragonDir()) || '');
    } catch {
      // leave defaults
    }
  };

  const pick = async (setter: (p: string) => void, current: string) => {
    const dir = await envkit.dialog.pickDirectory(current || undefined);
    if (dir) setter(dir);
  };

  const runImport = async () => {
    setPhase('importing');
    setProgress(t('settings.laragon.starting'));
    const off = envkit.sitesActions.onMigrateProgress((m) => setProgress(m));
    try {
      const res = await envkit.sitesActions.migrateLaragon(
        projectsPath.trim(),
        rootPath.trim() || undefined,
        stopServices,
      );
      setResult(res);
      setPhase('result');
      await refresh();
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e));
      setPhase('confirm');
    } finally {
      off();
      setProgress('');
    }
  };

  return (
    <ToolsBody>
      <Hint>
        <Trans i18nKey="settings.laragon.hint" components={{ code: <code /> }} />
      </Hint>
      <div>
        <Button variant="primary" onClick={() => void openWizard()}>
          <Icon name="download" />
          {t('settings.laragon.start')}
        </Button>
      </div>

      {open && (
        <div
          ref={wizardRef}
          role="dialog"
          aria-modal="true"
          aria-labelledby={titleId}
          tabIndex={-1}
          className="fixed inset-0 z-[var(--z-overlay)] flex flex-col items-center overflow-y-auto bg-background px-6 py-10 focus:outline-none"
        >
          {/* Named in every phase: only the first one shows the title on screen. */}
          <h2 id={titleId} className="sr-only">
            {t('settings.laragon.title')}
          </h2>
          {/* my-auto centers when it fits and scrolls from the top when it doesn't
              (justify-center would push a tall list's top out of reach). */}
          <div className="my-auto w-full max-w-md">
            {phase === 'confirm' && (
              <div className="flex flex-col gap-4">
                <div className="mb-2 text-center">
                  <div className="text-2xl font-bold tracking-tight text-foreground">
                    {t('settings.laragon.title')}
                  </div>
                </div>
                <Field label={t('settings.laragon.rootLabel')}>
                  <div className="flex items-center gap-2">
                    <Input dir="ltr" value={rootPath} onChange={(e) => setRootPath(e.target.value)} placeholder="C:\laragon" />
                    <IconButton label={t('settings.laragon.browse')} onClick={() => pick(setRootPath, rootPath)}>
                      <Icon name="folder" />
                    </IconButton>
                  </div>
                </Field>
                <Field label={t('settings.laragon.projectsLabel')}>
                  <div className="flex items-center gap-2">
                    <Input dir="ltr" value={projectsPath} onChange={(e) => setProjectsPath(e.target.value)} placeholder="D:\www" />
                    <IconButton label={t('settings.laragon.browse')} onClick={() => pick(setProjectsPath, projectsPath)}>
                      <Icon name="folder" />
                    </IconButton>
                  </div>
                </Field>
                {detected?.db?.version && (
                  <p className="text-xs text-text-muted">
                    {t('settings.laragon.detected')}: {detected.db.family} {detected.db.version} ·{' '}
                    {t('settings.xampp.databaseCount', { count: detected.db.databases.length })} · PHP{' '}
                    {detected.php.join(', ') || '—'}
                  </p>
                )}
                <Toggle
                  label={t('settings.laragon.stopServices')}
                  checked={stopServices}
                  onChange={setStopServices}
                />
                <div className="mt-1 flex items-center justify-between gap-2">
                  <Button size="sm" onClick={() => setOpen(false)}>
                    {t('settings.laragon.exit')}
                  </Button>
                  <Button
                    size="sm"
                    variant="primary"
                    disabled={!projectsPath.trim()}
                    onClick={() => void runImport()}
                  >
                    {t('settings.laragon.migrate')}
                  </Button>
                </div>
              </div>
            )}

            {phase === 'importing' && (
              <div className="flex flex-col items-center gap-5 text-center">
                <Spinner className="size-10 text-primary" />
                <p className="text-sm text-text-secondary" aria-live="polite">
                  {progress || t('settings.laragon.starting')}
                </p>
                <p className="text-2xs text-text-muted">{t('settings.laragon.dontClose')}</p>
              </div>
            )}

            {phase === 'result' && result && (
              <ImportResult
                title={t('settings.laragon.successTitle')}
                changed={xamppResultChanged(result)}
                rows={[
                  { label: t('settings.laragon.addedLabel'), items: result.added, tone: 'added' },
                  { label: t('settings.laragon.skippedLabel'), items: result.skipped, tone: 'skipped' },
                  { label: t('settings.laragon.dbLabel'), items: result.databases, tone: 'added' },
                  { label: t('settings.laragon.versionsLabel'), items: result.installedVersions, tone: 'ext' },
                  { label: t('settings.laragon.extLabel'), items: result.phpExtensions, tone: 'ext' },
                ]}
                notes={result.dbNote ? [[t('settings.laragon.dbNote'), result.dbNote] as [string, string]] : []}
                doneLabel={t('settings.laragon.done')}
                onDone={() => setOpen(false)}
              />
            )}
          </div>
        </div>
      )}
    </ToolsBody>
  );
});

/** Import htdocs projects, PHP extensions and databases from an XAMPP install. */
const XamppMigrateSection = memo(function XamppMigrateSection() {
  const { t } = useTranslation();
  const { refresh } = useStore();
  const toast = useToast();
  const [open, setOpen] = useState(false);
  const [phase, setPhase] = useState<WizardPhase>('confirm');
  const [rootPath, setRootPath] = useState('');
  const [detected, setDetected] = useState<XamppDetected | null>(null);
  const [importDatabases, setImportDatabases] = useState(true);
  const [progress, setProgress] = useState('');
  const [result, setResult] = useState<XamppMigrateResult | null>(null);
  const wizardRef = useRef<HTMLDivElement>(null);
  const closeWizard = useCallback(() => setOpen(false), []);
  useWizardFocusTrap(wizardRef, open, phase, phase === 'importing', closeWizard);

  // Detect at a folder (or search the drives when none is given), and keep the
  // root field in step with where XAMPP was actually looked for.
  const detect = async (root?: string) => {
    try {
      const info = await envkit.sitesActions.xamppDetect(root);
      setDetected(info);
      setRootPath(info.root);
    } catch {
      setDetected(null);
    }
  };

  const openWizard = async () => {
    setResult(null);
    setProgress('');
    setPhase('confirm');
    setOpen(true);
    await detect();
  };

  const pickRoot = async () => {
    const dir = await envkit.dialog.pickDirectory(rootPath || undefined);
    if (dir) await detect(dir);
  };

  const runImport = async () => {
    setPhase('importing');
    setProgress(t('settings.xampp.starting'));
    const off = envkit.sitesActions.onMigrateProgress((m) => setProgress(m));
    try {
      const res = await envkit.sitesActions.migrateXampp(rootPath.trim() || undefined, importDatabases);
      setResult(res);
      setPhase('result');
      await refresh();
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e));
      setPhase('confirm');
    } finally {
      off();
      setProgress('');
    }
  };

  const dbCount = detected?.db.databases.length ?? 0;

  return (
    <ToolsBody>
      <Hint>
        <Trans i18nKey="settings.xampp.hint" components={{ code: <code /> }} />
      </Hint>
      <div>
        <Button variant="primary" onClick={() => void openWizard()}>
          <Icon name="download" />
          {t('settings.xampp.migrate')}
        </Button>
      </div>

      {open && (
        <div
          ref={wizardRef}
          role="dialog"
          aria-modal="true"
          aria-label={t('settings.xampp.title')}
          tabIndex={-1}
          className="fixed inset-0 z-[var(--z-overlay)] flex flex-col items-center overflow-y-auto bg-background px-6 py-10 focus:outline-none"
        >
          {/* my-auto centers when it fits and scrolls from the top when it doesn't
              (justify-center would push a tall list's top out of reach). */}
          <div className="my-auto w-full max-w-md">
            {phase === 'confirm' && (
              <div className="flex flex-col gap-4">
                <div className="mb-2 text-center">
                  <div className="text-2xl font-bold tracking-tight text-foreground">
                    {t('settings.xampp.title')}
                  </div>
                </div>
                <Field label={t('settings.xampp.rootLabel')}>
                  <div className="flex items-center gap-2">
                    <Input
                      dir="ltr"
                      value={rootPath}
                      onChange={(e) => setRootPath(e.target.value)}
                      onBlur={() => void detect(rootPath.trim() || undefined)}
                      placeholder="C:\xampp"
                    />
                    <IconButton label={t('settings.laragon.browse')} onClick={() => void pickRoot()}>
                      <Icon name="folder" />
                    </IconButton>
                  </div>
                </Field>
                {detected && !detected.found && (
                  <p className="text-xs text-warning">{t('settings.xampp.noneFound')}</p>
                )}
                {detected?.found && (
                  <p className="text-xs text-text-muted">
                    {t('settings.xampp.detected')}: {t('dashboard.siteCount', { count: detected.sites.length })} · PHP{' '}
                    {detected.php.version ?? '—'}
                    {detected.db.version &&
                      ` · ${detected.db.family} ${detected.db.version} · ${t('settings.xampp.databaseCount', { count: dbCount })}`}
                  </p>
                )}
                {dbCount > 0 && (
                  <Toggle
                    label={t('settings.xampp.importDatabases', { count: dbCount })}
                    checked={importDatabases}
                    onChange={setImportDatabases}
                  />
                )}
                <div className="mt-1 flex items-center justify-between gap-2">
                  <Button size="sm" onClick={() => setOpen(false)}>
                    {t('settings.xampp.exit')}
                  </Button>
                  <Button
                    size="sm"
                    variant="primary"
                    disabled={!detected?.found}
                    onClick={() => void runImport()}
                  >
                    {t('settings.xampp.import')}
                  </Button>
                </div>
              </div>
            )}

            {phase === 'importing' && (
              <div className="flex flex-col items-center gap-5 text-center">
                <Spinner className="size-10 text-primary" />
                <p className="text-sm text-text-secondary" aria-live="polite">
                  {progress || t('settings.xampp.starting')}
                </p>
                <p className="text-2xs text-text-muted">{t('settings.xampp.dontClose')}</p>
              </div>
            )}

            {phase === 'result' && result && (
              <ImportResult
                title={t('settings.xampp.successTitle')}
                changed={xamppResultChanged(result)}
                rows={[
                  { label: t('settings.xampp.addedLabel'), items: result.added, tone: 'added' },
                  { label: t('settings.xampp.skippedLabel'), items: result.skipped, tone: 'skipped' },
                  { label: t('settings.xampp.dbLabel'), items: result.databases, tone: 'added' },
                  { label: t('settings.xampp.versionsLabel'), items: result.installedVersions, tone: 'ext' },
                  { label: t('settings.xampp.extLabel'), items: result.phpExtensions, tone: 'ext' },
                ]}
                notes={result.dbNote ? [[t('settings.xampp.dbNote'), result.dbNote] as [string, string]] : []}
                doneLabel={t('settings.xampp.done')}
                onDone={() => setOpen(false)}
              />
            )}
          </div>
        </div>
      )}
    </ToolsBody>
  );
});

const WAMP_ENGINE_NAMES = { mysql: 'MySQL', mariadb: 'MariaDB' } as const;

/**
 * Import www projects, virtual hosts, PHP extensions and the databases of
 * every active engine (MySQL and MariaDB) from a WampServer install.
 */
const WampMigrateSection = memo(function WampMigrateSection() {
  const { t } = useTranslation();
  const { refresh } = useStore();
  const toast = useToast();
  const [open, setOpen] = useState(false);
  const [phase, setPhase] = useState<WizardPhase>('confirm');
  const [rootPath, setRootPath] = useState('');
  const [detected, setDetected] = useState<WampDetected | null>(null);
  const [importDatabases, setImportDatabases] = useState(true);
  const [progress, setProgress] = useState('');
  const [result, setResult] = useState<WampMigrateResult | null>(null);
  const wizardRef = useRef<HTMLDivElement>(null);
  const closeWizard = useCallback(() => setOpen(false), []);
  useWizardFocusTrap(wizardRef, open, phase, phase === 'importing', closeWizard);

  const detect = async (root?: string) => {
    try {
      const info = await envkit.sitesActions.wampDetect(root);
      setDetected(info);
      setRootPath(info.root);
    } catch {
      setDetected(null);
    }
  };

  const openWizard = async () => {
    setResult(null);
    setProgress('');
    setPhase('confirm');
    setOpen(true);
    await detect();
  };

  const pickRoot = async () => {
    const dir = await envkit.dialog.pickDirectory(rootPath || undefined);
    if (dir) await detect(dir);
  };

  const runImport = async () => {
    setPhase('importing');
    setProgress(t('settings.wamp.starting'));
    const off = envkit.sitesActions.onMigrateProgress((m) => setProgress(m));
    try {
      const res = await envkit.sitesActions.migrateWamp(rootPath.trim() || undefined, importDatabases);
      setResult(res);
      setPhase('result');
      await refresh();
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e));
      setPhase('confirm');
    } finally {
      off();
      setProgress('');
    }
  };

  const dbs = detected?.found ? detected.dbs : [];
  const dbCount = dbs.reduce((n, d) => n + d.databases.length, 0);
  const sites = detected?.found ? detected.sites : [];

  return (
    <ToolsBody>
      <Hint>
        <Trans i18nKey="settings.wamp.hint" components={{ code: <code /> }} />
      </Hint>
      <div>
        <Button variant="primary" onClick={() => void openWizard()}>
          <Icon name="download" />
          {t('settings.wamp.migrate')}
        </Button>
      </div>

      {open && (
        <div
          ref={wizardRef}
          role="dialog"
          aria-modal="true"
          aria-label={t('settings.wamp.title')}
          tabIndex={-1}
          className="fixed inset-0 z-[var(--z-overlay)] flex flex-col items-center overflow-y-auto bg-background px-6 py-10 focus:outline-none"
        >
          <div className="my-auto w-full max-w-md">
            {phase === 'confirm' && (
              <div className="flex flex-col gap-4">
                <div className="mb-2 text-center">
                  <div className="text-2xl font-bold tracking-tight text-foreground">
                    {t('settings.wamp.title')}
                  </div>
                </div>
                <Field label={t('settings.wamp.rootLabel')}>
                  <div className="flex items-center gap-2">
                    <Input
                      dir="ltr"
                      value={rootPath}
                      onChange={(e) => setRootPath(e.target.value)}
                      onBlur={() => void detect(rootPath.trim() || undefined)}
                      placeholder="C:\wamp64"
                    />
                    <IconButton label={t('settings.laragon.browse')} onClick={() => void pickRoot()}>
                      <Icon name="folder" />
                    </IconButton>
                  </div>
                </Field>
                {detected && !detected.found && (
                  <p className="text-xs text-warning">{t('settings.wamp.noneFound')}</p>
                )}
                {detected?.found && (
                  <div className={cn(PANEL_CLASS, 'flex flex-col gap-2 p-3 text-xs text-text-secondary')}>
                    <div>
                      <span className="font-medium text-foreground">
                        {t('dashboard.siteCount', { count: sites.length })}
                      </span>
                      {sites.length > 0 &&
                        ` · ${sites
                          .slice(0, 5)
                          .map((s) => s.hostname ?? `${s.name}.test`)
                          .join(', ')}${sites.length > 5 ? ', …' : ''}`}
                    </div>
                    <div>PHP {detected.php.version ?? '—'}</div>
                    {dbs.map((d) => (
                      <div key={d.engine} className="flex flex-wrap items-center gap-x-1.5">
                        <span>
                          {WAMP_ENGINE_NAMES[d.engine]} {d.version ?? ''} · {t('settings.wamp.port', { port: d.port })} ·{' '}
                          {t('settings.xampp.databaseCount', { count: d.databases.length })}
                        </span>
                        {d.isDefault && dbs.length > 1 && <Badge tone="neutral">{t('settings.wamp.defaultEngine')}</Badge>}
                        {d.duplicates.length > 0 && (
                          <span className="basis-full text-text-muted">
                            {t('settings.wamp.duplicates', { names: d.duplicates.join(', ') })}
                          </span>
                        )}
                      </div>
                    ))}
                    {dbs.length > 1 && <p className="text-text-muted">{t('settings.wamp.oneServer')}</p>}
                  </div>
                )}
                {detected?.found && <WampHeldNotice info={detected} importDatabases={importDatabases && dbCount > 0} />}
                {dbCount > 0 && (
                  <Toggle
                    label={t('settings.xampp.importDatabases', { count: dbCount })}
                    checked={importDatabases}
                    onChange={setImportDatabases}
                  />
                )}
                <div className="mt-1 flex items-center justify-between gap-2">
                  <Button size="sm" onClick={() => setOpen(false)}>
                    {t('settings.xampp.exit')}
                  </Button>
                  <div className="flex items-center gap-2">
                    {detected?.found && detected.heldPorts.length > 0 && (
                      <Button size="sm" onClick={() => void detect(rootPath.trim() || undefined)}>
                        {t('settings.wamp.recheck')}
                      </Button>
                    )}
                    <Button
                      size="sm"
                      variant="primary"
                      disabled={!detected?.found}
                      onClick={() => void runImport()}
                    >
                      {t('settings.xampp.import')}
                    </Button>
                  </div>
                </div>
              </div>
            )}

            {phase === 'importing' && (
              <div className="flex flex-col items-center gap-5 text-center">
                <Spinner className="size-10 text-primary" />
                <p className="text-sm text-text-secondary" aria-live="polite">
                  {progress || t('settings.wamp.starting')}
                </p>
                <p className="text-2xs text-text-muted">{t('settings.xampp.dontClose')}</p>
              </div>
            )}

            {phase === 'result' && result && (
              <ImportResult
                title={t('settings.wamp.successTitle')}
                changed={xamppResultChanged(result)}
                rows={[
                  { label: t('settings.xampp.addedLabel'), items: result.added, tone: 'added' },
                  { label: t('settings.xampp.skippedLabel'), items: result.skipped, tone: 'skipped' },
                  { label: t('settings.xampp.dbLabel'), items: result.databases, tone: 'added' },
                  { label: t('settings.xampp.versionsLabel'), items: result.installedVersions, tone: 'ext' },
                  { label: t('settings.xampp.extLabel'), items: result.phpExtensions, tone: 'ext' },
                ]}
                notes={[
                  ...(result.dbNote ? [[t('settings.xampp.dbNote'), result.dbNote] as [string, string]] : []),
                  ...(result.note ? [['', result.note] as [string, string]] : []),
                ]}
                doneLabel={t('settings.xampp.done')}
                onDone={() => setOpen(false)}
              />
            )}
          </div>
        </div>
      )}
    </ToolsBody>
  );
});

/** Import parked/linked sites from a Laravel Herd install. */
const HerdMigrateSection = memo(function HerdMigrateSection() {
  const { t } = useTranslation();
  const { refresh } = useStore();
  const toast = useToast();
  const [open, setOpen] = useState(false);
  const [phase, setPhase] = useState<WizardPhase>('confirm');
  const [detected, setDetected] = useState<HerdDetected | null>(null);
  const [progress, setProgress] = useState('');
  const [result, setResult] = useState<HerdMigrateResult | null>(null);
  const wizardRef = useRef<HTMLDivElement>(null);
  const closeWizard = useCallback(() => setOpen(false), []);
  useWizardFocusTrap(wizardRef, open, phase, phase === 'importing', closeWizard);

  const openWizard = async () => {
    setResult(null);
    setProgress('');
    setPhase('confirm');
    setOpen(true);
    try {
      const info = await envkit.sitesActions.herdDetect();
      setDetected(info);
    } catch {
      setDetected(null);
    }
  };

  const runImport = async () => {
    setPhase('importing');
    setProgress(t('settings.herd.starting'));
    const off = envkit.sitesActions.onMigrateProgress((m) => setProgress(m));
    try {
      const res = await envkit.sitesActions.migrateHerd();
      setResult(res);
      setPhase('result');
      await refresh();
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e));
      setPhase('confirm');
    } finally {
      off();
      setProgress('');
    }
  };

  return (
    <ToolsBody>
      <Hint>
        <Trans i18nKey="settings.herd.hint" components={{ code: <code /> }} />
      </Hint>
      <div>
        <Button variant="primary" onClick={() => void openWizard()}>
          <Icon name="download" />
          {t('settings.herd.migrate')}
        </Button>
      </div>

      {open && (
        <div
          ref={wizardRef}
          role="dialog"
          aria-modal="true"
          aria-label={t('settings.herd.title')}
          tabIndex={-1}
          className="fixed inset-0 z-[var(--z-overlay)] flex flex-col items-center overflow-y-auto bg-background px-6 py-10 focus:outline-none"
        >
          {/* my-auto centers when it fits and scrolls from the top when it doesn't
              (justify-center would push a tall list's top out of reach). */}
          <div className="my-auto w-full max-w-md">
            {phase === 'confirm' && (
              <div className="flex flex-col gap-4">
                <div className="mb-2 text-center">
                  <div className="text-2xl font-bold tracking-tight text-foreground">
                    {t('settings.herd.title')}
                  </div>
                </div>
                {!detected && (
                  <p className="text-xs text-warning">{t('settings.herd.noneFound')}</p>
                )}
                {detected && (
                  <p className="text-xs text-text-muted">
                    {t('settings.herd.detected')}: {t('dashboard.siteCount', { count: detected.sites.length })} · PHP{' '}
                    {detected.phpVersions.join(', ') || '—'}
                  </p>
                )}
                <div className="mt-1 flex items-center justify-between gap-2">
                  <Button size="sm" onClick={() => setOpen(false)}>
                    {t('settings.herd.exit')}
                  </Button>
                  <Button
                    size="sm"
                    variant="primary"
                    disabled={!detected || detected.sites.length === 0}
                    onClick={() => void runImport()}
                  >
                    {t('settings.xampp.import')}
                  </Button>
                </div>
              </div>
            )}

            {phase === 'importing' && (
              <div className="flex flex-col items-center gap-5 text-center">
                <Spinner className="size-10 text-primary" />
                <p className="text-sm text-text-secondary" aria-live="polite">
                  {progress || t('settings.herd.starting')}
                </p>
                <p className="text-2xs text-text-muted">{t('settings.herd.dontClose')}</p>
              </div>
            )}

            {phase === 'result' && result && (
              <ImportResult
                title={t('settings.herd.successTitle')}
                changed={result.imported.length > 0}
                rows={[
                  { label: t('settings.herd.addedLabel'), items: result.imported, tone: 'added' },
                  {
                    label: t('settings.herd.skippedLabel'),
                    items: result.skipped.map((s) => `${s.name} (${s.reason})`),
                    tone: 'skipped',
                  },
                  { label: t('settings.herd.missingPhpLabel'), items: result.missingPhp, tone: 'ext' },
                ]}
                notes={result.notes.map((n) => ['', n] as [string, string])}
                doneLabel={t('settings.herd.done')}
                onDone={() => setOpen(false)}
              />
            )}
          </div>
        </div>
      )}
    </ToolsBody>
  );
});
