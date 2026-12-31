import { prettifyError } from '@/lib/pretty-error';
import { extensions } from '@extensions';
import { memo, useCallback, useEffect, useMemo, useRef, useState, type ComponentType, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import type { DnsStatus, ElevationStatus, ServicePorts, UpdateStatus } from '@shared/ipc';
import {
  Button,
  Callout,
  Field,
  Hint,
  Input,
  NewDot,
  PANEL_CLASS,
  Toggle,
} from '@/components/ui/primitives';
import { Skeleton, SkeletonGroup } from '@/components/ui/Skeleton';
import { Dropdown } from '@/components/ui/Dropdown';
import { SectionNav } from '@/components/ui/SectionNav';
import { SupporterSettingsSection } from '@/components/supporter';
import { ExtensionAboutRows, ExtensionAppearance, Part } from '@/extensions/Part';
import { FilesSettingsSection } from '@/pages/files/FilesSettings';
import { HttpsTrustActions } from './settings/HttpsTrustActions';
import { LanguageMenu } from '@/components/shell/LanguageMenu';
import { useTheme, type ThemePreference } from '@/lib/theme';
import { THEME_PREFERENCES } from '@/lib/theme-resolve';
import { WebServerSwitch } from '@/components/WebServerSwitch';
import { Icon, type IconName } from '@/components/Icon';
import { openFeedback } from '@/components/FeedbackModal';
import { resetTour } from '@/components/WelcomeTour';
import { useConfirm } from '@/lib/use-confirm';
import { discardQuestion, hasUnsavedEdits, useDirtyFlag } from '@/lib/dirty-guard';
import { portBoxValid } from '@/lib/port-text';
import { keepTyped, useSavedDraft } from '@/lib/saved-draft';
import { OPEN_ONBOARDING_EVENT } from '@/lib/onboarding-plan';
import { LoadFailed } from '@/components/ui/LoadFailed';
import {
  ENVKIT_DISCORD_URL,
  ENVKIT_TRUSTPILOT_REVIEW_URL,
  ENVKIT_GITHUB_URL,
  ENVKIT_WEBSITE_URL,
  MAC_ONLY_SERVICES,
  SETTINGS_SERVICES,
} from '@/lib/constants';
import { useAction } from '@/lib/action';
import { commitSleepSuggestDaysDraft, createSerialDaysSaver } from '@/lib/sleep-suggestion';
import { frameworkLabel, frameworkPickerOptions } from '@/lib/framework';
import { envkit } from '@/lib/envkit';
import { settingAvailable } from '@/lib/shell';
import { startupCopyKeys } from '@/lib/startup-copy';
import { updateErrorText } from '@/lib/update-error';
import { UPDATE_NOTICE_CHOICES, updateNoticeChoice, type UpdateNoticeChoice } from '@/lib/update-notice-visibility';
import { trayIconHintKey, trayIconStyle, type TrayIconStyle } from '@/lib/tray-icon-setting';
import { track, trackSettingChange } from '@/lib/analytics';
import { useStore } from '@/lib/store';
import type { Status } from '@/lib/types';
import { portsNotStarted, untriedPorts } from '@/lib/port-save';
import { heldSentence, holderName, portConflict } from '@/lib/port-conflict';
import { errorToastIsReported } from '@shared/environment-errors';
import { errorWasReported } from '@/lib/reported-errors';
import { DownloadLatestButton, canDownloadLatest } from '@/components/DownloadLatestButton';
import { isFeatureSeen, useSeenFeature, useSeenFeatures } from '@/lib/seen-feature';
import { LAN_ACCESS_FEATURE_ID, LanAccessControl } from '@/components/LanAccessControl';
import { LanShareButton } from '@/components/LanShareModal';
import { useToast } from '@/lib/toast';
import { cn } from '@/lib/utils';
import {
  SLEEP_SUGGEST_DAYS_DEFAULT,
  SLEEP_SUGGEST_DAYS_MAX,
  SLEEP_SUGGEST_DAYS_MIN,
  clampSleepSuggestDays,
} from '@shared/site-sleep-rules';
import { copyText } from '@/lib/clipboard';
import { platformName } from '@/lib/format';

/** Render a semver prerelease tag as a friendly label, e.g. 0.27.0-beta.0 → "0.27.0 Beta". */
function formatVersion(v: string): string {
  // Keep the FULL version incl. the prerelease number, e.g.
  // "0.31.0-beta.21" → "0.31.0 Beta 21".
  return v
    .replace(/-beta\.?(\d+)?/i, (_m, n) => (n ? ` Beta ${n}` : ' Beta'))
    .replace(/-alpha\.?(\d+)?/i, (_m, n) => (n ? ` Alpha ${n}` : ' Alpha'))
    .replace(/-rc\.?(\d+)?/i, (_m, n) => (n ? ` RC ${n}` : ' RC'));
}


type SettingsTabId =
  | 'general'
  | 'paths'
  | 'startup'
  | 'performance'
  | 'blueprints'
  | 'reset'
  | 'https'
  | 'dns'
  | 'services'
  | 'ports'
  | 'webServer'
  | 'files'
  // An extension's section.
  | (string & {});

const SETTINGS_TAB_KEY = 'envkit-settings-tab';
const DEFAULT_TAB: SettingsTabId = 'general';
const LEGACY_GENERAL_TABS = new Set(['language', 'about', 'updates']);

interface SettingsNavItem {
  id: SettingsTabId;
  icon: IconName;
  labelKey: string;
  descKey?: string;
  Panel: ComponentType;
}

interface SettingsNavGroup {
  id: string;
  labelKey: string;
  items: SettingsNavItem[];
}

/** An extension's sections, in the shape of the built-in ones. */
const EXTENSION_GROUPS = extensions.settingsGroups.map((g) => ({ ...g, items: g.items.map((i) => ({ ...i, Panel: () => <Part of={i.Panel} /> })) }));
const EXTENSION_SECTIONS = EXTENSION_GROUPS.flatMap((g) => g.items);
const EXTENSION_NEW_IDS = EXTENSION_SECTIONS.flatMap((i) => (i.newId ? [i.newId] : []));

function readStoredTab(): SettingsTabId {
  try {
    const raw = sessionStorage.getItem(SETTINGS_TAB_KEY);
    if (raw) {
      if (LEGACY_GENERAL_TABS.has(raw)) return 'general';
      return raw as SettingsTabId;
    }
  } catch {
    // ignore
  }
  return DEFAULT_TAB;
}

function buildSettingsNav(): SettingsNavGroup[] {
  return [
    {
      id: 'general',
      labelKey: 'settings.groups.general',
      items: [
        {
          id: 'general',
          icon: 'sparkles',
          labelKey: 'settings.groups.general',
          Panel: GeneralSection,
        },
      ],
    },
    {
      id: 'application',
      labelKey: 'settings.groups.application',
      items: [
        {
          id: 'paths',
          icon: 'folder',
          labelKey: 'settings.sections.paths',
          Panel: PathsSection,
        },
        {
          id: 'startup',
          icon: 'clock',
          labelKey: 'settings.sections.startup',
          descKey: startupCopyKeys(envkit.platform).hint,
          Panel: StartupSection,
        },
        {
          id: 'performance',
          icon: 'optimize',
          labelKey: 'settings.sections.performance',
          descKey: 'settings.performance.hint',
          Panel: PerformanceSection,
        },
        // Files → the transfer queue (the new app only: envkit.files exists there).
        ...(envkit.files
          ? [
              {
                id: 'files' as const,
                icon: 'folder' as const,
                labelKey: 'settings.sections.files',
                descKey: 'settings.files.hint',
                Panel: FilesSettingsSection,
              },
            ]
          : []),
        {
          id: 'blueprints',
          icon: 'copy',
          labelKey: 'settings.sections.blueprints',
          descKey: 'settings.blueprints.hint',
          Panel: BlueprintsSection,
        },
        {
          id: 'reset',
          icon: 'clear',
          labelKey: 'ux3.setupWizard',
          descKey: 'settings.reset.hint',
          Panel: ResetSection,
        },
      ],
    },
    {
      id: 'network',
      labelKey: 'settings.groups.network',
      items: [
        {
          id: 'https',
          icon: 'shield',
          labelKey: 'settings.sections.https',
          descKey: envkit.platform === 'win32' ? 'settings.https.hint' : 'ux3.os.httpsHint',
          Panel: HttpsSection,
        },
        {
          id: 'dns',
          icon: 'language',
          labelKey: 'settings.sections.dns',
          descKey: 'settings.dns.hint',
          Panel: DnsSection,
        },
        {
          id: 'services',
          icon: 'navServices',
          labelKey: 'settings.sections.services',
          descKey: 'settings.servicesPanel.hint',
          Panel: ServicesToggleSection,
        },
        {
          id: 'ports',
          icon: 'sort',
          labelKey: 'settings.ports.title',
          descKey: 'settings.ports.hint',
          Panel: PortsSection,
        },
        {
          id: 'webServer',
          icon: 'server',
          labelKey: 'settings.sections.webServer',
          descKey: 'settings.webServer.hint',
          Panel: WebServerSettingsSection,
        },
      ],
    },
    ...EXTENSION_GROUPS.map((g) => ({ ...g, items: g.items.filter((i) => i.available()) })).filter((g) => g.items.length > 0),
  ];
}

function findNavItem(nav: SettingsNavGroup[], id: SettingsTabId): SettingsNavItem | undefined {
  for (const group of nav) {
    const item = group.items.find((i) => i.id === id);
    if (item) return item;
  }
  return undefined;
}

/** The section list (SectionNav) — group labels + icon items. */
function SettingsSidebar({
  nav,
  active,
  onSelect,
  newTabs,
}: {
  nav: SettingsNavGroup[];
  active: SettingsTabId;
  onSelect: (id: SettingsTabId) => void;
  /** Tabs holding a new, not-yet-seen setting (a "new" dot after the label). */
  newTabs: ReadonlySet<SettingsTabId>;
}) {
  const { t } = useTranslation();

  return (
    <aside className="hidden w-52 shrink-0 border-e border-border/50 sm:block lg:w-56">
      <SectionNav
        label={t('nav.settings')}
        idPrefix="settings"
        className="sticky top-0 py-1 pe-3"
        active={active}
        onSelect={onSelect}
        groups={nav.map((group) => ({
          label: group.items.length > 1 ? t(group.labelKey) : undefined,
          items: group.items.map((item) => ({
            id: item.id,
            label: t(item.labelKey),
            icon: <Icon name={item.icon} size={16} />,
            trailing: newTabs.has(item.id) ? <NewDot title={t('nav.newFeature')} /> : undefined,
          })),
        }))}
      />
    </aside>
  );
}

/** Mobile: compact group + tab selectors above content. */
function SettingsMobileNav({
  nav,
  active,
  onSelect,
  newTabs,
}: {
  nav: SettingsNavGroup[];
  active: SettingsTabId;
  onSelect: (id: SettingsTabId) => void;
  newTabs: ReadonlySet<SettingsTabId>;
}) {
  const { t } = useTranslation();
  return (
    <div className="@container sm:hidden">
      <SectionNav
        wrap
        label={t('nav.settings')}
        active={active}
        onSelect={onSelect}
        groups={nav.map((group) => ({
          label: group.items.length > 1 ? t(group.labelKey) : undefined,
          items: group.items.map((item) => ({
            id: item.id,
            label: t(item.labelKey),
            icon: <Icon name={item.icon} size={14} />,
            trailing: newTabs.has(item.id) ? <NewDot title={t('nav.newFeature')} /> : undefined,
          })),
        }))}
      />
    </div>
  );
}

function SettingsPanelHeader({ item }: { item: SettingsNavItem }) {
  const { t } = useTranslation();
  return (
    <header className="mb-6 flex items-start gap-3.5 sm:mb-8 sm:gap-4">
      <div
        className="flex size-10 shrink-0 items-center justify-center rounded-xl bg-primary/10 text-primary ring-1 ring-primary/15 sm:size-11"
        aria-hidden
      >
        <Icon name={item.icon} size={20} />
      </div>
      <div className="min-w-0 pt-0.5">
        <h2 className="text-base font-semibold tracking-tight text-foreground sm:text-lg">
          {t(item.labelKey)}
        </h2>
        {item.descKey && (
          <p className="mt-1 text-sm leading-relaxed text-text-secondary">{t(item.descKey)}</p>
        )}
      </div>
    </header>
  );
}

/** Minimal content stack — no nested cards. */
function SettingsBody({ children, className }: { children: ReactNode; className?: string }) {
  return <div className={cn('flex max-w-xl flex-col gap-5', className)}>{children}</div>;
}

/** Subtle divider between dense form blocks. */
function SettingsDivider() {
  return <div className="border-t border-border/50" role="separator" />;
}

/** In-panel block with icon heading (used inside multi-topic tabs like General). */
function SettingsBlock({
  icon,
  title,
  trailing,
  children,
}: {
  icon: IconName;
  title: string;
  /** Next to the title (a NewDot). */
  trailing?: ReactNode;
  children: ReactNode;
}) {
  return (
    <section className="flex flex-col gap-3">
      <div className="flex items-center gap-2">
        <span className="flex size-7 items-center justify-center rounded-md bg-primary/10 text-primary">
          <Icon name={icon} size={14} />
        </span>
        <h3 className="text-sm font-medium text-foreground">{title}</h3>
        {trailing}
      </div>
      <div className="ps-9">{children}</div>
    </section>
  );
}

export function Settings() {
  const { t } = useTranslation();
  const nav = useMemo(() => buildSettingsNav(), []);
  const [active, setActive] = useState<SettingsTabId>(readStoredTab);
  const activeItem = findNavItem(nav, active) ?? nav[0].items[0];

  // Warm the editor-detection cache in the background so the Startup tab's
  // picker is instant when opened (async probes still yield to the UI).
  useEffect(() => {
    void envkit.editors.detect();
  }, []);

  // New Caddy/FrankenPHP rows in Ports: the dot sits on the
  // Ports tab and clears once that tab is open.
  const webPortsSeen = useSeenFeature('feat-settings-ports-caddy-frankenphp');
  const { markSeen: markWebPorts } = webPortsSeen;
  useEffect(() => {
    if (active === 'ports') markWebPorts();
  }, [active, markWebPorts]);
  // New Reduce visual effects toggle in Performance (weak PCs).
  const reduceEffectsSeen = useSeenFeature('feat-settings-reduce-effects');
  const { markSeen: markReduceEffects } = reduceEffectsSeen;
  useEffect(() => {
    if (active === 'performance') markReduceEffects();
  }, [active, markReduceEffects]);
  // LAN access switch at the top of Ports (#184): the dot clears once that tab is open.
  const lanAccessSeen = useSeenFeature(LAN_ACCESS_FEATURE_ID);
  const { markSeen: markLanAccess } = lanAccessSeen;
  useEffect(() => {
    if (active === 'ports') markLanAccess();
  }, [active, markLanAccess]);
  // An extension's sections: the dot clears once the section is open.
  const extensionSeen = useSeenFeatures(EXTENSION_NEW_IDS);
  const { markSeen: markExtension } = extensionSeen;
  useEffect(() => {
    const id = EXTENSION_SECTIONS.find((i) => i.id === active)?.newId;
    if (id) markExtension(id);
  }, [active, markExtension]);
  // Local DNS → Wildcard resolver now runs on Windows (#224): the dot clears once the tab is open.
  const windowsDnsSeen = useSeenFeature('feat-settings-dns-resolver-windows');
  const { markSeen: markWindowsDns } = windowsDnsSeen;
  useEffect(() => {
    if (active === 'dns') markWindowsDns();
  }, [active, markWindowsDns]);
  // Settings → Files (transfers at once): the dot clears once the tab is open.
  const filesSeen = useSeenFeature('feat-settings-files');
  const { markSeen: markFiles } = filesSeen;
  useEffect(() => {
    if (active === 'files') markFiles();
  }, [active, markFiles]);
  // Startup → Browser (envkit-releases#272): the dot clears once the tab is open.
  const browserSeen = useSeenFeature(BROWSER_FEATURE);
  const { markSeen: markBrowser } = browserSeen;
  useEffect(() => {
    if (active === 'startup') markBrowser();
  }, [active, markBrowser]);
  const newTabs = useMemo(
    () =>
      new Set<SettingsTabId>([
        ...(webPortsSeen.seen && lanAccessSeen.seen ? [] : (['ports'] as const)),
        ...(reduceEffectsSeen.seen ? [] : (['performance'] as const)),
        ...EXTENSION_SECTIONS.filter((i) => i.newId && i.available() && !extensionSeen.seen.includes(i.newId)).map((i) => i.id),
        ...(windowsDnsSeen.seen || envkit.platform !== 'win32' ? [] : (['dns'] as const)),
        ...(filesSeen.seen || !envkit.files ? [] : (['files'] as const)),
        ...(browserSeen.seen || !envkit.browsers ? [] : (['startup'] as const)),
      ]),
    [webPortsSeen.seen, lanAccessSeen.seen, reduceEffectsSeen.seen, extensionSeen.seen, windowsDnsSeen.seen, filesSeen.seen, browserSeen.seen],
  );

  const { confirm: confirmLeave, dialog: leaveDialog } = useConfirm();
  const selectTab = async (id: SettingsTabId) => {
    // The section is unmounted when it is left: ask before a change nobody saved goes.
    if (id !== active && hasUnsavedEdits() && !(await confirmLeave(discardQuestion(t)))) return;
    setActive(id);
    try {
      sessionStorage.setItem(SETTINGS_TAB_KEY, id);
    } catch {
      // ignore
    }
  };

  const Panel = activeItem.Panel;

  return (
    <div className="flex min-h-[min(36rem,calc(100vh-10rem))] flex-col gap-4 sm:flex-row sm:gap-0">
      <SettingsMobileNav nav={nav} active={active} onSelect={selectTab} newTabs={newTabs} />
      <SettingsSidebar nav={nav} active={active} onSelect={selectTab} newTabs={newTabs} />
      <div
        className="min-w-0 flex-1 sm:ps-6 lg:ps-8"
        role="region"
        id={`settings-panel-${activeItem.id}`}
        aria-labelledby={`settings-tab-${activeItem.id}`}
      >
        {activeItem.id !== 'general' && <SettingsPanelHeader item={activeItem} />}
        <Panel key={activeItem.id} />
      </div>
      {leaveDialog}
    </div>
  );
}


/**
 * Settings → General → About: Send usage data and error reports (general.telemetry;
 * unset = on, only "off" is written). Off: no heartbeat, no usage events, no error reports, and
 * the Polls panel goes. ENVKIT_NO_TELEMETRY=1 still turns it off whatever this says. The change
 * itself is not tracked. New in 1.0.2.
 */
function TelemetryToggle() {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const { config, refresh } = useStore();
  const { markSeen } = useSeenFeature('feat-settings-telemetry');
  return (
    <div className="flex flex-col gap-0.5">
      <Toggle
        size="sm"
        label={t('settings.about.telemetryLabel')}
        checked={config?.general?.telemetry !== false}
        onChange={(on) => {
          markSeen();
          runAction({
            key: 'telemetry',
            label: 'Update usage data',
            successToast: false,
            run: async () => {
              await envkit.settings.save({ general: { telemetry: on } });
              await refresh();
            },
          });
        }}
      />
      <p className="ps-9 text-2xs text-text-muted">{t('settings.about.telemetryHint')}</p>
    </div>
  );
}

/**
 * Light / Dark / System in Settings → General (#217: people look for it here; the title-bar
 * ThemeMenu is the same preference, so either one changes both).
 */
function AppearanceBlock() {
  const { t } = useTranslation();
  const { preference, setPreference } = useTheme();
  const { seen, markSeen } = useSeenFeature('feat-settings-general-theme');
  const labelFor = (p: ThemePreference) =>
    p === 'light' ? t('titlebar.themeLight') : p === 'dark' ? t('titlebar.themeDark') : t('titlebar.themeSystem');
  return (
    <SettingsBlock
      icon="moon"
      title={t('settings.appearance.title')}
      trailing={seen ? undefined : <NewDot title={t('nav.newFeature')} />}
    >
      <p className="mb-3 text-sm text-text-secondary">{t('settings.appearance.hint')}</p>
      <Dropdown<ThemePreference>
        className="max-w-sm"
        ariaLabel={t('titlebar.theme')}
        value={preference}
        options={THEME_PREFERENCES.map((p) => ({
          value: p,
          label: labelFor(p),
          hint: p === 'system' ? t('titlebar.themeSystemHint') : undefined,
        }))}
        onChange={(p) => {
          markSeen();
          setPreference(p);
        }}
      />
      <ExtensionAppearance />
    </SettingsBlock>
  );
}

/**
 * Settings → General → Tray icon (general.tray_icon, 1.0.2): the colour mark, or a one-colour
 * glyph that matches the other notification-area / menu-bar icons (desktop/src/tray_icon.rs:
 * white or black for the Windows taskbar's theme, a template image on macOS). Unset is each
 * OS's look before the setting: colour, but monochrome on macOS. The shell swaps the icon as
 * soon as it is saved.
 */
function TrayIconBlock() {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const { config, refresh } = useStore();
  const { seen, markSeen } = useSeenFeature('feat-settings-tray-icon');
  const saved = config?.general?.tray_icon;
  const value = trayIconStyle(saved, envkit.platform);
  const hint = t(trayIconHintKey(envkit.platform));
  return (
    <SettingsBlock
      icon="monitor"
      title={t('settings.trayIcon.title')}
      trailing={seen ? undefined : <NewDot title={t('nav.newFeature')} />}
    >
      <p className="mb-3 text-sm text-text-secondary">{hint}</p>
      <Dropdown<TrayIconStyle>
        className="max-w-sm"
        ariaLabel={t('settings.trayIcon.title')}
        value={value}
        options={[
          { value: 'color', label: t('settings.trayIcon.color') },
          { value: 'mono', label: t('settings.trayIcon.mono') },
        ]}
        onChange={(next) => {
          markSeen();
          if (next === value) return;
          void runAction({
            key: 'tray-icon',
            label: 'Update tray icon',
            successToast: false,
            run: async () => {
              await envkit.settings.save({ general: { tray_icon: next } });
              trackSettingChange('tray_icon');
              await refresh();
            },
          });
        }}
      />
    </SettingsBlock>
  );
}

/**
 * Settings → General → Updates: which updates open the update notice by themselves
 * (general.update_notices; unset = every update). Only the notice: the check, the version chip
 * and the buttons here stay as they are, and a required update always shows.
 */
function UpdateNoticesField({ onUsed }: { onUsed: () => void }) {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const { config, refresh } = useStore();
  const value = updateNoticeChoice(config?.general?.update_notices);
  return (
    <div className="mt-4 border-t border-border/50 pt-3">
      <p className="mb-2 text-sm font-medium text-foreground">{t('settings.updates.notices.label')}</p>
      <Dropdown<UpdateNoticeChoice>
        className="max-w-sm"
        ariaLabel={t('settings.updates.notices.label')}
        value={value}
        disabled={isBusy('update-notices')}
        options={UPDATE_NOTICE_CHOICES.map((c) => ({ value: c, label: t(`settings.updates.notices.${c}`) }))}
        onChange={(next) => {
          onUsed();
          if (next === value) return;
          void runAction({
            key: 'update-notices',
            label: t('settings.updates.notices.label'),
            successToast: false,
            run: async () => {
              await envkit.settings.save({ general: { update_notices: next } });
              await refresh();
            },
          });
        }}
      />
      <p className="mt-2 text-xs text-text-muted">{t('settings.updates.notices.hint')}</p>
    </div>
  );
}

/** Language, about links, and updates — one General tab. */
function GeneralSection() {
  const { t } = useTranslation();
  const toast = useToast();
  const [version, setVersion] = useState<string>(__APP_VERSION__);
  const [supported, setSupported] = useState(true);
  const [updateStatus, setUpdateStatus] = useState<UpdateStatus>({ state: 'idle' });
  const [busy, setBusy] = useState(false);
  // The Rust app only: the engine is not connected (it failed to start, or stopped answering),
  // so nothing here can check or download. "Download the latest version" works without it.
  const { bootError } = useStore();
  const [engineUnreachable, setEngineUnreachable] = useState(false);
  // The Rust app only: the way back to classic EnvKit (absent in the classic app itself).
  const switchBackApi = envkit.update.switchBack;
  const [canSwitchBack, setCanSwitchBack] = useState(false);
  const [switchingBack, setSwitchingBack] = useState(false);
  const { confirm, dialog: confirmDialog } = useConfirm();
  const noticesSeen = useSeenFeature('feat-settings-update-notices');

  useEffect(() => {
    if (!switchBackApi) return;
    void switchBackApi
      .status()
      .then((s) => setCanSwitchBack(s.available))
      .catch(() => {});
  }, [switchBackApi]);

  const switchBack = async () => {
    if (!switchBackApi) return;
    const ok = await confirm({
      title: t('settings.updates.switchBackAction'),
      message: t('settings.updates.switchBackConfirm'),
      confirmLabel: t('settings.updates.switchBackAction'),
    });
    if (!ok) return;
    setSwitchingBack(true);
    try {
      await switchBackApi.run();
    } catch (e) {
      toast.error(prettifyError(e));
      setSwitchingBack(false);
    }
  };

  useEffect(() => {
    void (async () => {
      try {
        const cur = await envkit.update.current();
        setVersion(cur.version);
        setSupported(cur.supported);
        setUpdateStatus(cur.status);
        setEngineUnreachable(false);
      } catch (e) {
        if ((e as { code?: unknown } | null)?.code === 'DISCONNECTED') setEngineUnreachable(true);
      }
    })();
    const off = envkit.update.onStatus((s) => {
      setUpdateStatus(s);
      setEngineUnreachable(s.state === 'error' && s.engineDown === true);
      if (s.state !== 'checking' && s.state !== 'downloading') setBusy(false);
    });
    return off;
  }, []);

  const checkUpdates = async () => {
    setBusy(true);
    try {
      await envkit.update.check();
    } catch (e) {
      toast.error(prettifyError(e));
      setBusy(false);
    }
  };

  const downloadUpdate = async () => {
    setBusy(true);
    try {
      await envkit.update.download();
    } catch (e) {
      toast.error(prettifyError(e));
      setBusy(false);
    }
  };

  // A signature-rejected update (main/update-failure.ts): no retry helps, one
  // manual install of the offered release does.
  const manualInstall =
    updateStatus.state === 'error' && updateStatus.reason === 'signature'
      ? (updateStatus.manual ?? null)
      : null;
  const engineDown =
    canDownloadLatest() &&
    (bootError !== null || engineUnreachable || (updateStatus.state === 'error' && updateStatus.engineDown === true));
  // Any other failure: the latest release page, next to Check for updates.
  const releasePage =
    updateStatus.state === 'error' && updateStatus.reason !== 'signature' && !engineDown
      ? (updateStatus.manual?.releaseUrl ?? null)
      : null;

  const updateBadge = (() => {
    // The engine is down: the note below says so (a stale status from before would mislead).
    if (engineDown) return null;
    switch (updateStatus.state) {
      case 'available':
        return {
          label: t('settings.updates.available', { version: updateStatus.version, current: version }),
          tone: 'success' as const,
        };
      case 'downloaded':
        return {
          label: t('settings.updates.downloaded', { version: updateStatus.version }),
          tone: 'success' as const,
        };
      case 'downloading':
        return {
          label: t('settings.updates.downloading', {
            percent: Math.round(updateStatus.percent),
            transferred: formatMB(updateStatus.transferred),
            total: formatMB(updateStatus.total),
          }),
          tone: 'neutral' as const,
        };
      case 'checking':
        return { label: t('settings.updates.checking'), tone: 'neutral' as const };
      case 'not-available':
        return { label: t('settings.updates.upToDate'), tone: 'neutral' as const };
      case 'error': {
        const info = updateErrorText(updateStatus, t);
        return {
          label: info.text,
          detail: info.detail ? t('update.errorDetail', { message: info.detail }) : undefined,
          tone: 'warning' as const,
        };
      }
      default:
        return null;
    }
  })();

  const communityLinks = [
    {
      label: t('settings.about.visit'),
      sub: t('settings.about.website'),
      icon: 'external' as const,
      onClick: () => void envkit.shell.openExternal(ENVKIT_WEBSITE_URL),
    },
    {
      label: t('settings.about.star'),
      sub: 'GitHub',
      icon: 'star' as const,
      onClick: () => void envkit.shell.openExternal(ENVKIT_GITHUB_URL),
    },
    {
      label: t('settings.about.joinDiscord'),
      sub: t('settings.about.community'),
      icon: 'discord' as const,
      onClick: () => void envkit.shell.openExternal(ENVKIT_DISCORD_URL),
    },
    {
      label: t('settings.about.review'),
      sub: 'Trustpilot',
      icon: 'starFilled' as const,
      onClick: () => {
        track('feedback.trustpilot_click', { from: 'settings' });
        void envkit.shell.openExternal(ENVKIT_TRUSTPILOT_REVIEW_URL);
      },
    },
  ];

  return (
    <SettingsBody className="max-w-lg gap-8">
      {/* Brand + version hero */}
      <div className={cn(PANEL_CLASS, 'px-4 py-4 sm:px-5 sm:py-5')}>
        <div className="flex flex-wrap items-start justify-between gap-4">
          <div>
            <p className="text-2xl font-bold tracking-tight text-foreground">
              Env<span className="text-primary">Kit</span>
            </p>
            <p className="mt-1 text-xs text-text-muted">{t('settings.about.tagline', { os: platformName(envkit.platform) })}</p>
          </div>
          {/* One click to paste the exact build into a support message. */}
          <button
            type="button"
            title={t('settings.updates.copyVersion')}
            aria-label={t('settings.updates.copyVersion')}
            onClick={() => {
              const os = platformName(envkit.platform);
              const text = `EnvKit ${version} (${os})`;
              void copyText(text).then((ok) =>
                ok ? toast.success(t('settings.updates.versionCopied', { text })) : toast.error(t('settings.mcp.copyFailed'), { reported: false }),
              );
            }}
            className="shrink-0 cursor-pointer rounded-full border border-border/60 bg-background/50 px-2.5 py-1 font-mono text-2xs text-text-secondary transition-colors hover:border-foreground/20 hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
          >
            v{formatVersion(version)}
          </button>
        </div>
        {/* Bundled third-party art that asks for attribution (assets/anim/LICENSES.md). */}
        <p className="mt-3 text-2xs text-text-muted">{t('settings.about.credits')}</p>
      </div>

      <AppearanceBlock />

      <SettingsDivider />

      <TrayIconBlock />

      <SettingsDivider />

      <SettingsBlock icon="language" title={t('settings.language.title')}>
        <p className="mb-3 text-sm text-text-secondary">{t('settings.language.hint')}</p>
        <LanguageMenu align="start" />
        <div className="mt-3 flex items-center gap-2">
          <Button
            size="sm"
            className="shrink-0"
            onClick={() => void envkit.locales.openFolder()}
          >
            <Icon name="folder" size={13} />
            {t('settings.language.openFolder')}
          </Button>
          <p className="min-w-0 flex-1 text-xs text-text-muted">{t('settings.language.addHint')}</p>
        </div>
      </SettingsBlock>

      <SettingsDivider />

      {/* EnvKit Supporter: themes + app icons (pickers once unlocked, else the way to the panel). */}
      <SupporterSettingsSection />

      <SettingsDivider />

      <SettingsBlock icon="sparkles" title={t('settings.about.title')}>
        <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
          {communityLinks.map((link) => (
            <button
              key={link.sub}
              type="button"
              onClick={link.onClick}
              className={cn(PANEL_CLASS, 'group flex flex-col items-start gap-2 px-3 py-3 text-start transition-colors hover:border-foreground/20 hover:bg-surface/60')}
            >
              <span className="flex size-8 items-center justify-center rounded-lg bg-surface-raised text-text-secondary transition-colors group-hover:text-foreground">
                <Icon name={link.icon} size={16} />
              </span>
              <span className="text-sm font-medium text-foreground">{link.label}</span>
              <span className="text-2xs text-text-muted">{link.sub}</span>
            </button>
          ))}
        </div>
        {/* One support button in the app (the sidebar's): "Supporter
            extras" above opens the same panel, so About carries no second one. */}
        <div className="mt-4 flex flex-col gap-3">
          <div className="flex items-center justify-between gap-3">
            <div className="min-w-0 flex-1">
              <p className="text-sm font-medium text-foreground">{t('tour.settingsTitle')}</p>
              <p className="text-xs text-text-muted">{t('tour.settingsHint')}</p>
            </div>
            <Button size="sm" className="shrink-0" onClick={() => resetTour()}>
              <Icon name="refresh" size={14} />
              {t('ux3.tourReplay')}
            </Button>
          </div>
          <div className="flex items-center justify-between gap-3">
            <div className="min-w-0 flex-1">
              <p className="text-sm font-medium text-foreground">{t('feedback.settingsTitle')}</p>
              <p className="text-xs text-text-muted">{t('feedback.settingsHint')}</p>
            </div>
            <Button size="sm" className="shrink-0" onClick={() => openFeedback()}>
              <Icon name="star" size={14} />
              {t('feedback.cta')}
            </Button>
          </div>
        </div>
        {/* Quiet secondary options: small switches at the end of About. */}
        <div className="mt-3 flex flex-col gap-2.5 border-t border-border/50 pt-3">
          <ExtensionAboutRows />
          <TelemetryToggle />
        </div>
      </SettingsBlock>

      <SettingsDivider />

      <SettingsBlock
        icon="download"
        title={t('settings.sections.updates')}
        trailing={noticesSeen.seen ? undefined : <NewDot title={t('nav.newFeature')} />}
      >
        <p className="mb-3 text-sm text-text-secondary">{t('settings.updates.hint')}</p>
        <div className="flex items-center gap-2">
          <Button
            size="sm"
            busy={busy && updateStatus.state === 'checking'}
            disabled={!supported || busy}
            onClick={checkUpdates}
          >
            <Icon name="download" size={14} />
            {t('settings.updates.check')}
          </Button>
          {updateStatus.state === 'available' && (
            <Button size="sm" variant="primary" busy={busy} onClick={downloadUpdate}>
              {t('settings.updates.download')}
            </Button>
          )}
          {updateStatus.state === 'downloaded' && (
            <Button size="sm" variant="primary" onClick={() => envkit.update.install()}>
              {t('settings.updates.restartInstall')}
            </Button>
          )}
          {manualInstall && (
            <Button
              size="sm"
              variant="primary"
              onClick={() =>
                void envkit.shell.openExternal(manualInstall.installerUrl ?? manualInstall.releaseUrl)
              }
            >
              <Icon name="external" size={14} />
              {t('update.manualDownload')}
            </Button>
          )}
          {releasePage && (
            <Button size="sm" variant="outline" onClick={() => void envkit.shell.openExternal(releasePage)}>
              <Icon name="external" size={14} />
              {t('update.downloadManually')}
            </Button>
          )}
          {engineDown && <DownloadLatestButton />}
          {!supported && !engineDown && (
            <span className="text-xs text-text-muted">{t('settings.updates.devOnly')}</span>
          )}
        </div>
        {engineDown && <p className="mt-3 text-sm text-text-secondary">{t('update.reasons.engineDown')}</p>}
        {updateBadge && (
          <p
            className={cn(
              'mt-3 text-sm',
              updateBadge.tone === 'success' && 'text-success',
              updateBadge.tone === 'warning' && 'text-warning',
              updateBadge.tone === 'neutral' && 'text-text-secondary',
            )}
          >
            {updateBadge.label}
            {'detail' in updateBadge && updateBadge.detail && (
              <span className="mt-1 block break-words font-mono text-xs text-text-muted">{updateBadge.detail}</span>
            )}
          </p>
        )}
        {updateStatus.state === 'available' && updateStatus.notes && (
          <pre className="mt-2 max-h-28 overflow-auto whitespace-pre-wrap rounded-md border border-border/50 bg-background/40 p-2 text-xs text-text-secondary">
            {updateStatus.notes}
          </pre>
        )}
        <UpdateNoticesField onUsed={noticesSeen.markSeen} />
        {canSwitchBack && (
          <div className="mt-4 border-t border-border/50 pt-3">
            <p className="mb-3 text-sm text-text-secondary">
              {switchingBack ? t('settings.updates.switchBackWorking') : t('settings.updates.switchBackHint')}
            </p>
            <Button size="sm" variant="outline" busy={switchingBack} disabled={switchingBack || busy} onClick={() => void switchBack()}>
              {t('settings.updates.switchBackAction')}
            </Button>
          </div>
        )}
        {confirmDialog}
      </SettingsBlock>

      <SettingsDivider />

      <SettingsBlock icon="external" title={t('settings.proxy.title')}>
        <ProxyField />
      </SettingsBlock>

      <SettingsDivider />

      <SettingsBlock icon="shield" title={t('settings.caCert.title')}>
        <CaCertField />
      </SettingsBlock>
    </SettingsBody>
  );
}

/**
 * HTTP(S) proxy for all outbound traffic (service downloads, the mirror, the
 * updater). Empty = fall back to HTTP_PROXY/HTTPS_PROXY/NO_PROXY
 * from the environment, or direct.
 */
const ProxyField = memo(function ProxyField() {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const { config, refresh } = useStore();
  const saved = config?.general?.proxy_url || '';
  const [proxy, setProxy, proxyStored] = useSavedDraft(saved);

  const trimmed = proxy.trim();
  const valid =
    trimmed === '' ||
    (() => {
      try {
        const u = new URL(trimmed);
        return u.protocol === 'http:' || u.protocol === 'https:';
      } catch {
        return false;
      }
    })();
  const dirty = trimmed !== saved && valid;
  const save = () =>
    runAction({
      key: 'save-proxy-url',
      successToast: false,
      run: async () => {
        await envkit.settings.save({ general: { proxy_url: trimmed } });
        proxyStored();
        trackSettingChange('proxy_url');
        await refresh();
      },
    });

  return (
    <div>
      <p className="mb-2 text-sm text-text-secondary">{t('settings.proxy.hint')}</p>
      <div className="flex items-center gap-2">
        <Input
          controlSize="sm"
          className="min-w-0 max-w-xs flex-1 font-mono"
          value={proxy}
          spellCheck={false}
          placeholder="http://proxy.example:8080"
          onChange={(e) => setProxy(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter' && dirty) save();
          }}
        />
        <Button size="sm" variant="primary" className="shrink-0" disabled={!dirty} onClick={save}>
          {t('common.save')}
        </Button>
      </div>
      {!valid && <p className="mt-2 text-xs text-warning">{t('settings.proxy.invalid')}</p>}
    </div>
  );
});

/**
 * Extra trusted root CA for outbound HTTPS (#139). The OS trust store is always
 * used; this is for a corporate TLS-inspection root that isn't in it.
 */
const CaCertField = memo(function CaCertField() {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const { config, refresh } = useStore();
  const saved = config?.general?.ca_cert_path || '';

  const save = (value: string) =>
    runAction({
      key: 'save-ca-cert-path',
      successToast: false,
      run: async () => {
        await envkit.settings.save({ general: { ca_cert_path: value } });
        trackSettingChange('ca_cert_path');
        await refresh();
      },
    });

  const choose = async () => {
    const picked = await envkit.dialog.pickFile({
      name: t('settings.caCert.fileType'),
      extensions: ['pem', 'crt', 'cer'],
    });
    if (picked) await save(picked);
  };

  return (
    <div>
      <p className="mb-2 text-sm text-text-secondary">{t('settings.caCert.hint')}</p>
      <div className="flex items-center gap-2">
        <code
          className="min-w-0 max-w-md truncate rounded-md border border-border/60 bg-background/40 px-2 py-1 font-mono text-xs text-text-secondary"
          title={saved || t('settings.caCert.none')}
        >
          {saved || t('settings.caCert.none')}
        </code>
        <Button size="sm" variant="primary" className="shrink-0" onClick={() => void choose()}>
          {t('settings.caCert.choose')}
        </Button>
        {saved && (
          <Button size="sm" variant="ghost" className="shrink-0" busy={isBusy('save-ca-cert-path')} onClick={() => void save('')}>
            {t('settings.caCert.clear')}
          </Button>
        )}
      </div>
    </div>
  );
});

/** Paths — loads once on mount so the 4s live-status poll never re-renders this block. */
type PathRowKey =
  | 'settings.paths.dataDir'
  | 'settings.paths.configFile'
  | 'settings.paths.projects'
  | 'settings.paths.logs'
  | 'settings.paths.hostsFile';

const PathsSection = memo(function PathsSection() {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const toast = useToast();
  const { confirm, dialog: confirmDialog } = useConfirm();
  const { refresh } = useStore();
  // Rows keep the i18n KEY of their label (translated at render), so a language switch renames
  // them and the projects row is found by key, not by its translated text.
  const [paths, setPaths] = useState<{ key: PathRowKey; value: string }[]>([]);
  const [loadError, setLoadError] = useState<string | null>(null);

  const loadPaths = useCallback(async () => {
    try {
      const s = (await envkit.status()) as {
        dataDir?: string;
        configPath?: string;
        projectsDir?: string;
        logsDir?: string;
        hostsPath?: string;
      };
      setPaths([
        { key: 'settings.paths.dataDir', value: s.dataDir ?? '—' },
        { key: 'settings.paths.configFile', value: s.configPath ?? '—' },
        { key: 'settings.paths.projects', value: s.projectsDir ?? '—' },
        { key: 'settings.paths.logs', value: s.logsDir ?? '—' },
        { key: 'settings.paths.hostsFile', value: s.hostsPath ?? '—' },
      ]);
      setLoadError(null);
    } catch (err) {
      setLoadError(prettifyError(err));
    }
  }, []);

  useEffect(() => {
    void loadPaths();
  }, [loadPaths]);

  const openPath = (p: string) => {
    if (!p || p === '—') return;
    void runAction({
      key: `open-path-${p}`,
      successToast: false,
      run: () => envkit.settings.openPath(p),
    });
  };

  const reloadPaths = async () => {
    await refresh();
    await loadPaths();
  };

  return (
    <SettingsBody className="max-w-2xl">
      {loadError && paths.length === 0 ? (
        <LoadFailed error={loadError} onRetry={() => void loadPaths()} />
      ) : paths.length === 0 ? (
        <SkeletonGroup label={t('common.loading')} className="flex flex-col gap-2">
          {[0, 1, 2, 3, 4].map((i) => (
            <Skeleton key={i} className="h-10" />
          ))}
        </SkeletonGroup>
      ) : (
        <ul className="divide-y divide-border/50 rounded-lg border border-border/60">
          {paths.map(({ key, value }) => {
            const label = t(key);
            return (
            <li
              key={key}
              className="grid grid-cols-1 gap-2 px-3 py-2.5 text-sm sm:grid-cols-[7rem_1fr_auto] sm:items-center sm:gap-3"
            >
              <span className="text-text-muted">{label}</span>
              <span dir="ltr" className="break-all text-start font-mono text-xs text-text-secondary">{value}</span>
              <Button
                size="sm"
                className="w-fit"
                aria-label={`${t('settings.common.open')} ${label}`}
                onClick={() => openPath(value)}
              >
                {t('settings.common.open')}
              </Button>
            </li>
            );
          })}
        </ul>
      )}

      <SettingsDivider />

      <div className="flex flex-col gap-3">
        <div>
          <Button
            busy={isBusy('relocate-data')}
            size="sm"
            onClick={() =>
              runAction({
                key: 'relocate-data',
                // No start toast: the folder picker opens first, and the move has its own toast.
                global: true,
                successToast: false,
                run: async () => {
                  const dir = await envkit.dialog.pickDirectory();
                  if (!dir) return;
                  const progress = toast.pending(t('settings.paths.movingData'));
                  let res: Awaited<ReturnType<typeof envkit.settings.relocateDataDir>>;
                  try {
                    res = await envkit.settings.relocateDataDir(dir);
                  } catch (err) {
                    progress.dismiss();
                    throw err;
                  }
                  trackSettingChange('data_dir');
                  if (res.stayed?.length) {
                    // It stays until the user has read it. Then EnvKit restarts however they
                    // closed it: it still runs on the folder its data left.
                    progress.dismiss();
                    await confirm({
                      title: t('settings.paths.moveData'),
                      message: res.message,
                      confirmLabel: t('settings.performance.restartNow'),
                      variant: 'primary',
                      noCancel: true,
                    });
                  } else {
                    progress.success(res.message);
                    await new Promise((r) => setTimeout(r, 900));
                  }
                  await envkit.window.relaunch();
                },
              })
            }
          >
            {t('settings.paths.moveData')}
          </Button>
          <Hint className="mt-1.5">{t('settings.paths.moveDataHint')}</Hint>
        </div>
        <div>
          <Button
            busy={isBusy('use-existing-data')}
            size="sm"
            onClick={() =>
              runAction({
                key: 'use-existing-data',
                global: true,
                successToast: false,
                run: async () => {
                  const dir = await envkit.dialog.pickDirectory();
                  if (!dir) return;
                  const res = await envkit.settings.useExistingDataDir(dir);
                  trackSettingChange('data_dir');
                  toast.success(res.message);
                  await new Promise((r) => setTimeout(r, 900));
                  await envkit.window.relaunch();
                },
              })
            }
          >
            {t('settings.paths.useExisting')}
          </Button>
          <Hint className="mt-1.5">{t('settings.paths.useExistingHint')}</Hint>
        </div>
        <div>
          <Button
            busy={isBusy('open-error-log')}
            size="sm"
            onClick={() =>
              runAction({
                key: 'open-error-log',
                successToast: false,
                run: () => envkit.diagnostics.openLog(),
              })
            }
          >
            {t('settings.paths.openErrorLog')}
          </Button>
          <Hint className="mt-1.5">{t('settings.paths.openErrorLogHint')}</Hint>
        </div>
        <div className="flex items-center gap-2">
          <Button
            busy={isBusy('set-projects-dir')}
            size="sm"
            onClick={() =>
              runAction({
                key: 'set-projects-dir',
                global: true,
                successToast: false,
                run: async () => {
                  const dir = await envkit.dialog.pickDirectory();
                  if (!dir) return;
                  await envkit.settings.setProjectsDir(dir);
                  trackSettingChange('projects_dir');
                  await reloadPaths();
                  toast.success(t('settings.paths.projectsUpdated'));
                },
              })
            }
          >
            {t('settings.paths.changeProjects')}
          </Button>
          <Button
            busy={isBusy('reset-projects-dir')}
            size="sm"
            onClick={() =>
              runAction({
                key: 'reset-projects-dir',
                successToast: false,
                run: async () => {
                  await envkit.settings.setProjectsDir(null);
                  trackSettingChange('projects_dir');
                  await reloadPaths();
                  toast.success(t('settings.paths.projectsReset'));
                },
              })
            }
          >
            {t('settings.paths.resetDefault')}
          </Button>
        </div>
        <Hint>{t('settings.paths.projectsHint')}</Hint>
        <ExtraProjectRootsSection
          primary={paths.find((p) => p.key === 'settings.paths.projects')?.value}
          onChanged={reloadPaths}
        />
      </div>
      {confirmDialog}
    </SettingsBody>
  );
});

/** Extra parked project roots under Settings → Paths (Herd-style). */
const ExtraProjectRootsSection = memo(function ExtraProjectRootsSection({
  primary,
  onChanged,
}: {
  /** The primary projects folder; the list reloads when it changes (it never lists the primary). */
  primary?: string;
  onChanged: () => Promise<void>;
}) {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const toast = useToast();
  const [extra, setExtra] = useState<string[]>([]);

  const reload = useCallback(async () => {
    try {
      const roots = await envkit.settings.listProjectRoots();
      setExtra(roots.extra);
    } catch {
      // ignore
    }
  }, []);

  useEffect(() => {
    void reload();
  }, [reload, primary]);

  return (
    <div className="mt-3 flex flex-col gap-2">
      <div className="text-sm font-medium text-foreground">{t('settings.paths.extraRoots')}</div>
      <Hint>{t('settings.paths.extraRootsHint')}</Hint>
      {extra.length > 0 && (
        <ul className="divide-y divide-border/50 rounded-lg border border-border/60">
          {extra.map((dir) => (
            <li
              key={dir}
              className="flex items-center gap-2 px-3 py-2.5 text-sm"
            >
              <span
                className="min-w-0 flex-1 truncate font-mono text-xs text-text-secondary"
                title={dir}
              >
                {dir}
              </span>
              <Button
                busy={isBusy(`remove-project-root-${dir}`)}
                size="sm"
                className="w-fit shrink-0"
                onClick={() =>
                  runAction({
                    key: `remove-project-root-${dir}`,
                    successToast: false,
                    run: async () => {
                      await envkit.settings.removeProjectRoot(dir);
                      trackSettingChange('project_roots');
                      await reload();
                      await onChanged();
                      toast.success(t('settings.paths.extraRootRemoved'));
                    },
                  })
                }
              >
                {t('settings.paths.removeExtraRoot')}
              </Button>
            </li>
          ))}
        </ul>
      )}
      <Button
        busy={isBusy('add-project-root')}
        size="sm"
        className="w-fit"
        onClick={() =>
          runAction({
            key: 'add-project-root',
            label: t('settings.paths.addExtraRootAction'),
            global: true,
            successToast: false,
            run: async () => {
              const dir = await envkit.dialog.pickDirectory();
              if (!dir) return;
              await envkit.settings.addProjectRoot(dir);
              trackSettingChange('project_roots');
              await reload();
              await onChanged();
              toast.success(t('settings.paths.extraRootAdded'));
            },
          })
        }
      >
        {t('settings.paths.addExtraRoot')}
      </Button>
    </div>
  );
});

/**
 * Windows elevation mode (#140). Elevated by default (one UAC prompt per
 * launch); "run as current user" skips it so a developer with a SEPARATE admin
 * account keeps their own profile (Herd sites, editors, browser). Takes effect
 * on the next launch; the elevated helper still covers hosts/certificates.
 */
const RunAsUserField = memo(function RunAsUserField() {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const [status, setStatus] = useState<ElevationStatus | null>(null);
  const load = useCallback(async () => {
    try {
      setStatus(await envkit.elevation.status());
    } catch {
      setStatus(null);
    }
  }, []);
  useEffect(() => {
    void load();
  }, [load]);
  if (!status?.supported) return null;

  const set = (on: boolean) =>
    runAction({
      key: 'run-as-user',
      label: t('settings.runAsUser.label'),
      run: async () => {
        await envkit.elevation.setRunAsUser(on);
        trackSettingChange('run_as_user');
        await load();
      },
    });

  return (
    <div className="flex flex-col gap-2">
      <Toggle
        label={t('settings.runAsUser.label')}
        checked={status.runAsUser || status.envOptOut}
        disabled={status.envOptOut}
        onChange={(c) => void set(c)}
      />
      <p className="ps-0.5 text-xs text-text-muted">{t('settings.runAsUser.hint')}</p>
      {status.envOptOut && (
        <p className="ps-0.5 text-xs text-text-muted">{t('settings.runAsUser.envSet')}</p>
      )}
      {status.accountMismatch && status.launchedBy && (
        <p className="ps-0.5 text-xs text-warning">
          {t('settings.runAsUser.mismatch', { launchedBy: status.launchedBy, runningAs: status.runningAs })}
        </p>
      )}
      {status.runAsUser === status.elevated && !status.envOptOut && (
        <Button size="sm" variant="ghost" className="w-fit" onClick={() => void envkit.elevation.restartAsUser()}>
          {t('settings.runAsUser.restart')}
        </Button>
      )}
    </div>
  );
});

/** Startup toggles — editor picker is a separate block so PATH probes never delay paint. */
interface StartupFlags {
  start_minimized: boolean;
  close_to_tray: boolean;
  show_dock_icon: boolean;
  autostart: boolean;
  launch_on_login: boolean;
  php_auto_restart: boolean;
  php_project_error_log: boolean;
  force_https: boolean;
  auto_park: boolean;
  clink_autorun: boolean;
}

const StartupSection = memo(function StartupSection() {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const { config, refresh } = useStore();
  const g = config?.general;
  const saved: StartupFlags = {
    start_minimized: g?.start_minimized === true,
    close_to_tray: g?.close_to_tray !== false,
    show_dock_icon: g?.show_dock_icon !== false,
    autostart: g?.autostart !== false,
    launch_on_login: g?.launch_on_login === true,
    php_auto_restart: g?.php_auto_restart === true,
    php_project_error_log: g?.php_project_error_log === true,
    force_https: g?.force_https === true,
    auto_park: g?.auto_park === true,
    clink_autorun: g?.clink_autorun !== false,
  };
  // A switch is saved as it is flipped, like the other sections. It shows the new state at once
  // and goes back when the save fails.
  const [flipped, setFlipped] = useState<Partial<StartupFlags>>({});
  const startup: StartupFlags = { ...saved, ...flipped };
  const set = (key: keyof StartupFlags, on: boolean, label: string) => {
    setFlipped((f) => ({ ...f, [key]: on }));
    void runAction({
      key: `startup-${key}`,
      label,
      successToast: false,
      run: async () => {
        await envkit.settings.save({ general: { [key]: on } });
        trackSettingChange('startup');
        await refresh();
      },
    }).finally(() =>
      setFlipped((f) => {
        const { [key]: _done, ...rest } = f;
        void _done;
        return rest;
      }),
    );
  };

  return (
    <SettingsBody>
      <div className="flex flex-col gap-3 rounded-lg border border-border/60 px-3 py-2">
        <Toggle
          label={t('settings.startup.startMinimized')}
          checked={startup.start_minimized}
          onChange={(on) => set('start_minimized', on, t('settings.startup.startMinimized'))}
        />
        <Toggle
          label={t('settings.startup.keepTray')}
          checked={startup.close_to_tray}
          onChange={(on) => set('close_to_tray', on, t('settings.startup.keepTray'))}
        />
        {envkit.platform === 'darwin' && (
          <div>
            <Toggle
              label={t('settings.startup.showDockIcon')}
              checked={startup.show_dock_icon}
              onChange={(on) => set('show_dock_icon', on, t('settings.startup.showDockIcon'))}
            />
            <p className="mt-1 ps-0.5 text-xs text-text-muted">
              {t('settings.startup.showDockIconHint')}
            </p>
          </div>
        )}
        <Toggle
          label={t('settings.startup.autostart')}
          checked={startup.autostart}
          onChange={(on) => set('autostart', on, t('settings.startup.autostart'))}
        />
        <Toggle
          label={t(startupCopyKeys(envkit.platform).launchOnLogin)}
          checked={startup.launch_on_login}
          onChange={(on) => set('launch_on_login', on, t(startupCopyKeys(envkit.platform).launchOnLogin))}
        />
        <Toggle
          label={t('settings.startup.phpAutoRestart')}
          checked={startup.php_auto_restart}
          onChange={(on) => set('php_auto_restart', on, t('settings.startup.phpAutoRestart'))}
        />
        <Toggle
          label={t('settings.startup.phpProjectErrorLog')}
          checked={startup.php_project_error_log}
          onChange={(on) => set('php_project_error_log', on, t('settings.startup.phpProjectErrorLog'))}
        />
        <div>
          <Toggle
            label={t('settings.startup.forceHttps')}
            checked={startup.force_https}
            onChange={(on) => set('force_https', on, t('settings.startup.forceHttps'))}
          />
          <p className="mt-1 ps-0.5 text-xs text-text-muted">
            {t('settings.startup.forceHttpsHint')}
          </p>
        </div>
        <div>
          <Toggle
            label={t('settings.startup.autoPark')}
            checked={startup.auto_park}
            onChange={(on) => set('auto_park', on, t('settings.startup.autoPark'))}
          />
          <p className="mt-1 ps-0.5 text-xs text-text-muted">
            {t('settings.startup.autoParkHint')}
          </p>
        </div>
        {envkit.platform === 'win32' && (
          <div>
            <Toggle
              label={t('settings.startup.clinkAutorun')}
              checked={startup.clink_autorun}
              onChange={(on) => set('clink_autorun', on, t('settings.startup.clinkAutorun'))}
            />
            <p className="mt-1 ps-0.5 text-xs text-text-muted">
              {t('settings.startup.clinkAutorunHint')}
            </p>
          </div>
        )}
        {envkit.platform === 'win32' && <CmderAliasField />}
        <div>
          <Toggle
            label={t('settings.startup.allSitesProd')}
            checked={config?.general?.default_serve_mode === 'prod'}
            onChange={(c) =>
              runAction({
                key: 'all-serve-mode',
                label: t('settings.startup.allSitesProd'),
                run: async () => {
                  const { buildFailed } = await envkit.sitesActions.setAllServeMode(c ? 'prod' : 'dev');
                  trackSettingChange('serve_mode');
                  await refresh();
                  if (buildFailed?.length) {
                    throw new Error(t('settings.startup.prodBuildFailed', { sites: buildFailed.map((f) => f.site).join(', '), log: buildFailed.map((f) => f.log).join(', '), interpolation: { escapeValue: false } }));
                  }
                },
              })
            }
          />
          <p className="mt-1 ps-0.5 text-xs text-text-muted">
            {t('settings.startup.allSitesProdHint')}
          </p>
        </div>
      </div>

      {envkit.platform === 'win32' && (
        <>
          <SettingsDivider />
          <RunAsUserField />
        </>
      )}

      <SettingsDivider />

      <PreferredEditorField />

      {envkit.browsers && (
        <>
          <SettingsDivider />
          <BrowserField />
        </>
      )}
    </SettingsBody>
  );
});

const BROWSER_FEATURE = 'feat-settings-browser';

/** Which browser EnvKit opens links and sites in (envkit-releases#272). */
const BrowserField = memo(function BrowserField() {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const { config, refresh } = useStore();
  const chosen = config?.general?.browser ?? '';
  const [browsers, setBrowsers] = useState<{ id: string; name: string }[] | null>(null);
  // Opening the tab clears its dot; the field keeps its own for this visit, so it can be found.
  const [isNew] = useState(() => !isFeatureSeen(BROWSER_FEATURE));

  useEffect(() => {
    let cancelled = false;
    void envkit.browsers
      ?.list()
      .catch(() => [])
      .then((list) => {
        if (!cancelled) setBrowsers(list);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  // A saved browser that is no longer installed shows as the system default, which is what opens.
  const value = browsers?.some((b) => b.id === chosen) ? chosen : '';
  const options = [
    { value: '', label: t('settings.editor.systemDefault') },
    ...(browsers ?? []).map((b) => ({ value: b.id, label: b.name })),
  ];

  return (
    <>
      <Field label={t('settings.browser.label')}>
        {isNew && <NewDot title={t('nav.newFeature')} />}
        <Dropdown
          className="max-w-sm"
          ariaLabel={t('settings.browser.label')}
          value={value}
          disabled={browsers === null}
          options={options}
          onChange={(v) =>
            runAction({
              key: 'set-browser',
              label: t('settings.browser.label'),
              successMessage: t('settings.servicesPanel.saved'),
              global: true,
              run: async () => {
                await envkit.settings.save({ general: { browser: v } });
                trackSettingChange('browser');
                await refresh();
              },
            })
          }
        />
      </Field>
      <Hint>{browsers === null ? t('settings.common.checking') : t('settings.browser.hint')}</Hint>
    </>
  );
});

const PreferredEditorField = memo(function PreferredEditorField() {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const { config, refresh } = useStore();
  const preferredEditor = config?.general?.preferred_editor ?? '';
  const [editors, setEditors] = useState<{ id: string; name: string; available: boolean }[]>([]);
  const [detecting, setDetecting] = useState(true);

  useEffect(() => {
    let cancelled = false;
    void envkit.editors
      .detect()
      .then((list) => {
        if (!cancelled) setEditors(list);
      })
      // A failed detection leaves "System default" (always valid) instead of a picker that stays disabled.
      .catch(() => undefined)
      .finally(() => {
        if (!cancelled) setDetecting(false);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  const availableEditors = useMemo(
    () => editors.filter((e) => e.id !== 'system' && e.available).map((e) => ({ value: e.id, label: e.name })),
    [editors],
  );
  const editorOptions = useMemo(
    () => [{ value: '', label: t('settings.editor.systemDefault') }, ...availableEditors],
    [availableEditors, t],
  );
  // Per-type rows offer "Use default" (fall back to the global preferred editor).
  const perTypeOptions = useMemo(
    () => [{ value: '', label: t('settings.editor.useDefault') }, ...availableEditors],
    [availableEditors, t],
  );
  const overrides = config?.general?.preferred_editor_overrides ?? {};

  const saveOverride = (fw: string, v: string) =>
    runAction({
      key: `set-editor-${fw}`,
      label: t('settings.editor.byTypeTitle'),
      global: true,
      run: async () => {
        const next: Record<string, string> = { ...overrides };
        if (v) next[fw] = v;
        else delete next[fw];
        await envkit.settings.save({ general: { preferred_editor_overrides: next } });
        trackSettingChange('editor_overrides');
        await refresh();
      },
    });

  return (
    <>
      <Field label={t('settings.editor.label')}>
        <Dropdown
          className="max-w-sm"
          ariaLabel={t('settings.editor.label')}
          value={preferredEditor}
          disabled={detecting}
          options={editorOptions}
          onChange={(v) =>
            runAction({
              key: 'set-preferred-editor',
              label: t('settings.editor.label'),
              global: true,
              run: async () => {
                await envkit.settings.save({ general: { preferred_editor: v } });
                trackSettingChange('preferred_editor');
                await refresh();
              },
            })
          }
        />
      </Field>
      <Hint>
        {detecting ? t('settings.editor.detecting') : t('settings.editor.hint')}
      </Hint>

      {!detecting && availableEditors.length > 0 && (
        <div className="mt-2 flex flex-col gap-2 rounded-lg border border-border/60 px-3 py-2">
          <div>
            <p className="text-sm font-medium text-foreground">{t('settings.editor.byTypeTitle')}</p>
            <p className="text-xs text-text-muted">{t('settings.editor.byTypeHint')}</p>
          </div>
          {EDITOR_OVERRIDE_FRAMEWORKS.map((fw) => (
            <div key={fw} className="flex items-center justify-between gap-3">
              <span className="text-sm text-text-secondary">{frameworkLabel(fw)}</span>
              <Dropdown
                className="w-48"
                ariaLabel={`${frameworkLabel(fw)}: ${t('settings.editor.label')}`}
                value={overrides[fw] ?? ''}
                options={perTypeOptions}
                onChange={(v) => saveOverride(fw, v)}
              />
            </div>
          ))}
        </div>
      )}
    </>
  );
});

/** Configurable Cmder alias name that jumps to the projects folder (envkit-releases #35). */
const CmderAliasField = memo(function CmderAliasField() {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const { config, refresh } = useStore();
  const saved = config?.general?.cmder_alias || 'ekit-projects';
  const [alias, setAlias, aliasStored] = useSavedDraft(saved);
  const stored = useDirtyFlag(alias.trim() !== saved, undefined, alias);

  const dirty = alias.trim() !== saved && /^[a-z0-9][a-z0-9._-]*$/i.test(alias.trim());
  const save = () =>
    runAction({
      key: 'save-cmder-alias',
      successToast: false,
      run: async () => {
        await envkit.settings.save({ general: { cmder_alias: alias.trim() } });
        stored();
        aliasStored();
        trackSettingChange('cmder_alias');
        await refresh();
      },
    });

  return (
    <div>
      <p className="text-sm font-medium text-foreground">{t('settings.startup.cmderAlias')}</p>
      <p className="mt-1 mb-2 ps-0.5 text-xs text-text-muted">
        {t('settings.startup.cmderAliasHint')}
      </p>
      <div className="flex items-center gap-2">
        <Input
          controlSize="sm"
          className="min-w-0 max-w-xs flex-1 font-mono"
          value={alias}
          spellCheck={false}
          placeholder="ekit-projects"
          onChange={(e) => setAlias(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter' && dirty) save();
          }}
        />
        <Button size="sm" variant="primary" className="shrink-0" disabled={!dirty} onClick={save}>
          {t('common.save')}
        </Button>
      </div>
    </div>
  );
});

/** Frameworks offered in the per-project-type editor overrides (Settings), alphabetical by label. */
const EDITOR_OVERRIDE_FRAMEWORKS = frameworkPickerOptions([
  'laravel',
  'wordpress',
  'generic',
  'nextjs',
  'nuxtjs',
  'vite',
  'angular',
  'node',
] as const).map((o) => o.value);

/**
 * Site Sleep: days unvisited before the Dashboard suggests sleeping a site.
 * Saved on blur/Enter; the engine clamps to 1–365 too (saveAppSettings).
 */
function SleepSuggestDaysField() {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const { config, refresh } = useStore();
  const saved = clampSleepSuggestDays(config?.general?.sleep_suggest_days) ?? SLEEP_SUGGEST_DAYS_DEFAULT;
  const [draft, setDraft] = useSavedDraft(String(saved));
  const savedRef = useRef(saved);
  savedRef.current = saved;

  // One save at a time: a commit during an in-flight save is queued (latest
  // wins) rather than deduplicated by runAction, whose `undefined` would read
  // as a failure and flash the old value back. Only a real failure (its toast
  // already shown) resets the draft to the saved value.
  const [saveDays] = useState(() =>
    createSerialDaysSaver(
      async (days) =>
        (await runAction({
          key: 'sleep-suggest-days',
          successToast: false,
          run: async () => {
            await envkit.settings.save({ general: { sleep_suggest_days: days } });
            trackSettingChange('sleep_suggest_days');
            await refresh();
            return true;
          },
        })) === true,
      () => setDraft(String(savedRef.current)),
    ),
  );

  const commit = () => {
    // Only a plain whole number is accepted; anything else reverts, unsaved.
    const next = commitSleepSuggestDaysDraft(draft, saved);
    setDraft(next.draft);
    if (next.save === null) return;
    void saveDays(next.save);
  };

  return (
    <div className="flex flex-col gap-1.5">
      <label className="flex flex-wrap items-center gap-2 text-sm text-foreground">
        <span>{t('settings.performance.sleepSuggestDays')}</span>
        <Input
          type="number"
          inputMode="numeric"
          min={SLEEP_SUGGEST_DAYS_MIN}
          max={SLEEP_SUGGEST_DAYS_MAX}
          step={1}
          className="w-20 tabular-nums"
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          onBlur={commit}
          onKeyDown={(e) => {
            if (e.key === 'Enter') e.currentTarget.blur();
          }}
        />
        <span className="text-text-secondary">{t('settings.performance.sleepSuggestDaysUnit')}</span>
      </label>
      <Hint>{t('settings.performance.sleepSuggestDaysHint')}</Hint>
    </div>
  );
}

/** Hardware acceleration + restart — only subscribes to config. */
function PerformanceSection() {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  // Whether this machine can show the glass window at all (Windows needs 11 22H2+):
  // when it can't, the toggle is off and disabled and says why, instead of reading
  // "on" over an opaque window and offering a relaunch that cannot help.
  const [glass, setGlass] = useState<Awaited<ReturnType<typeof envkit.window.getGlassSupport>> | null>(null);
  useEffect(() => {
    let alive = true;
    void envkit.window
      .getGlassSupport()
      .then((g) => alive && setGlass(g))
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, []);
  const glassUnavailable = glass?.available === false;
  const { confirm, dialog: confirmDialog } = useConfirm();
  const confirmRestart = () =>
    confirm({
      title: t('confirm2.restartTitle'),
      message: t('settings.performance.restartConfirm'),
      confirmLabel: t('settings.performance.restartNow'),
      variant: 'primary',
    });
  const toast = useToast();
  const { config, refresh } = useStore();

  return (
    <SettingsBody>
      {/* Lite mode restarts the app without GPU acceleration; the new app's window has no such switch yet. */}
      {settingAvailable('hardware_acceleration') && (
      <>
      <Toggle
        label={t('settings.performance.liteMode')}
        // Presented as "Lite mode" (the user-facing concept) but stored as the
        // long-standing `hardware_acceleration` key, hence the inversion: lite
        // mode ON == acceleration OFF. Default is lite, so an unset config
        // reads as checked.
        checked={config?.general?.hardware_acceleration !== true}
        onChange={async (lite) => {
          // The save is the action; the restart question comes after it, so nothing reads as
          // "still running" (spinner toast, top bar) while the dialog waits for an answer.
          const saved = await runAction({
            key: 'hw-accel',
            global: true,
            successToast: false,
            run: async () => {
              await envkit.settings.save({ general: { hardware_acceleration: !lite } });
              trackSettingChange('hardware_acceleration');
              await refresh();
              return true;
            },
          });
          if (!saved) return;
          if (await confirmRestart()) await envkit.window.relaunch();
          else toast.info(t('settings.performance.restartNote'));
        }}
      />
      <Hint>{t('settings.performance.restartNote')}</Hint>
      </>
      )}
      <Toggle
        label={t('settings.performance.reduceEffects')}
        checked={config?.general?.reduce_effects === true}
        onChange={(on) =>
          runAction({
            key: 'reduce-effects',
            successToast: false,
            run: async () => {
              await envkit.settings.save({ general: { reduce_effects: on } });
              trackSettingChange('reduce_effects');
              await refresh();
            },
          })
        }
      />
      <Hint>{t('settings.performance.reduceEffectsHint')}</Hint>
      <Toggle
        label={t('settings.performance.freeHiddenWindow')}
        // Default ON: only an explicit false keeps the hidden window loaded.
        checked={config?.general?.free_hidden_window !== false}
        onChange={(on) =>
          runAction({
            key: 'free-hidden-window',
            successToast: false,
            run: async () => {
              await envkit.settings.save({ general: { free_hidden_window: on } });
              trackSettingChange('free_hidden_window');
              await refresh();
            },
          })
        }
      />
      <Hint>{t('settings.performance.freeHiddenWindowHint')}</Hint>
      {(envkit.platform === 'darwin' || envkit.platform === 'win32') && (
        <>
          <Toggle
            label={t('settings.performance.vibrancy')}
            // Default ON: only an explicit false in config turns the material off.
            checked={!glassUnavailable && config?.general?.vibrancy !== false}
            disabled={glassUnavailable}
            onChange={async (on) => {
              const result = await runAction({
                key: 'vibrancy',
                global: true,
                successToast: false,
                run: async () => {
                  await envkit.settings.save({ general: { vibrancy: on } });
                  trackSettingChange('vibrancy');
                  // Live — the material is swapped on the open window.
                  const applied = await envkit.window.setVibrancy(on);
                  await refresh();
                  return { applied };
                },
              });
              // A Windows window created opaque can't turn glass in place: offer the relaunch
              // that settles it (asked after the save, not inside the running action).
              if (on && (result as { applied?: boolean } | undefined)?.applied === false && envkit.platform === 'win32') {
                if (await confirmRestart()) await envkit.window.relaunch();
              }
            }}
          />
          <Hint>
            {glass?.reason === 'windows-version'
              ? t('settings.performance.vibrancyUnavailableWindows', { build: glass.windowsBuild })
              : glass?.reason === 'reduced-transparency'
                ? t('settings.performance.vibrancyUnavailableReduced')
                : t('settings.performance.vibrancyHint')}
          </Hint>
        </>
      )}
      <SleepSuggestDaysField />
      <Button
        busy={isBusy('app-restart')}
        size="sm"
        className="w-fit"
        onClick={() =>
          runAction({
            key: 'app-restart',
            successToast: false,
            run: () => envkit.window.relaunch(),
          })
        }
      >
        {t('settings.performance.restartNow')}
      </Button>
      {confirmDialog}
    </SettingsBody>
  );
}

type BlueprintDraft = {
  id?: string;
  name: string;
  zipPath: string;
  kind: 'wordpress' | 'laravel' | 'generic';
  createDatabase: boolean;
  dbNameTemplate: string;
  postCreate: string;
  stripNote?: string;
  hasSql?: boolean;
};

const emptyBlueprintDraft = (): BlueprintDraft => ({
  name: '',
  zipPath: '',
  kind: 'generic',
  createDatabase: true,
  dbNameTemplate: '{{name}}',
  postCreate: '',
});

function BlueprintsSection() {
  const { t } = useTranslation();
  const toast = useToast();
  const { runAction } = useAction();
  const { confirm, dialog: confirmDialog } = useConfirm();
  const [list, setList] = useState<
    Awaited<ReturnType<typeof envkit.blueprints.list>>
  >([]);
  const [draft, setDraft] = useState<BlueprintDraft | null>(null);
  const [busy, setBusy] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  // Said at the form, not as a toast: what is still missing before the blueprint can be saved.
  const [draftError, setDraftError] = useState(false);

  const reload = async () => {
    setList(await envkit.blueprints.list());
    setLoadError(null);
  };
  const firstLoad = () => void reload().catch((err) => setLoadError(prettifyError(err)));

  useEffect(() => {
    firstLoad();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const kindLabel = (kind: BlueprintDraft['kind']) =>
    kind === 'wordpress'
      ? t('settings.blueprints.kindWordPress')
      : kind === 'laravel'
        ? t('settings.blueprints.kindLaravel')
        : t('settings.blueprints.kindGeneric');

  const pickZip = async () => {
    const zipPath = await envkit.dialog.pickFile({ name: 'Zip', extensions: ['zip'] });
    if (!zipPath || !draft) return;
    setBusy(true);
    try {
      const info = await envkit.blueprints.inspect(zipPath);
      const base = pathBasename(zipPath).replace(/\.zip$/i, '') || 'Blueprint';
      setDraft({
        ...draft,
        zipPath,
        name: draft.name.trim() || base,
        kind: info.kind,
        createDatabase: info.kind !== 'generic' ? true : draft.createDatabase,
        stripNote: info.stripTopLevelFolder
          ? t('settings.blueprints.stripNote')
          : undefined,
        hasSql: info.hasSqlDump,
      });
    } catch (err) {
      toast.error(prettifyError(err));
    } finally {
      setBusy(false);
    }
  };

  const saveDraft = () => {
    if (!draft) return;
    const name = draft.name.trim();
    if (!name || !draft.zipPath) {
      setDraftError(true);
      return;
    }
    setDraftError(false);
    void runAction({
      key: 'blueprint-save',
      global: true,
      successToast: false,
      run: async () => {
        const payload = {
          name,
          zipPath: draft.zipPath,
          kind: draft.kind,
          createDatabase: draft.createDatabase,
          dbNameTemplate: draft.dbNameTemplate.trim() || undefined,
          postCreate: draft.postCreate.trim() || undefined,
        };
        if (draft.id) await envkit.blueprints.update({ id: draft.id, ...payload });
        else await envkit.blueprints.add(payload);
        setDraft(null);
        await reload();
        toast.success(t('settings.blueprints.saved'));
      },
    });
  };

  return (
    <SettingsBody className="max-w-2xl">
      {loadError ? (
        <LoadFailed error={loadError} onRetry={firstLoad} align="start" />
      ) : list.length === 0 && !draft ? (
        <p className="text-sm text-text-muted">{t('settings.blueprints.empty')}</p>
      ) : (
        <ul className="flex flex-col gap-2">
          {list.map((bp) => (
            <li
              key={bp.id}
              className="flex items-center gap-2 rounded-lg border border-border bg-surface-raised/60 px-3 py-2"
            >
              <div className="min-w-0 flex-1">
                <div className="truncate text-sm font-medium text-foreground">{bp.name}</div>
                <div className="truncate font-mono text-xs text-text-muted" title={bp.zipPath}>
                  {bp.zipPath}
                </div>
                <div className="mt-0.5 text-xs text-text-secondary">{kindLabel(bp.kind)}</div>
              </div>
              <Button
                size="sm"
                className="shrink-0"
                onClick={() =>
                  setDraft({
                    id: bp.id,
                    name: bp.name,
                    zipPath: bp.zipPath,
                    kind: bp.kind,
                    createDatabase: bp.createDatabase,
                    dbNameTemplate: bp.dbNameTemplate ?? '{{name}}',
                    postCreate: bp.postCreate ?? '',
                  })
                }
              >
                {t('settings.blueprints.edit')}
              </Button>
              <Button
                size="sm"
                variant="danger"
                className="shrink-0"
                onClick={async () => {
                  const ok = await confirm({
                    title: t('confirm2.blueprintRemoveTitle'),
                    message: t('settings.blueprints.confirmRemove'),
                    confirmLabel: t('common.remove'),
                  });
                  if (!ok) return;
                  void runAction({
                    key: `blueprint-remove-${bp.id}`,
                    global: true,
                    successToast: false,
                    run: async () => {
                      await envkit.blueprints.remove(bp.id);
                      await reload();
                      toast.success(t('settings.blueprints.removed'));
                    },
                  });
                }}
              >
                {t('settings.blueprints.remove')}
              </Button>
            </li>
          ))}
        </ul>
      )}

      {!draft ? (
        <Button
          size="sm"
          variant="primary"
          className="w-fit"
          onClick={() => {
            setDraftError(false);
            setDraft(emptyBlueprintDraft());
          }}
        >
          {t('settings.blueprints.add')}
        </Button>
      ) : (
        <div className="flex flex-col gap-3 rounded-xl border border-border bg-surface-raised/40 p-4">
          <Field label={t('settings.blueprints.name')}>
            <Input
              value={draft.name}
              onChange={(e) => setDraft({ ...draft, name: e.target.value })}
              autoComplete="off"
              spellCheck={false}
            />
          </Field>
          <Field group label={t('settings.blueprints.zip')}>
            <div className="flex items-center gap-2">
              <Button size="sm" className="shrink-0" disabled={busy} onClick={() => void pickZip()}>
                {busy ? t('settings.blueprints.inspecting') : t('settings.blueprints.pickZip')}
              </Button>
              <span className="min-w-0 flex-1 truncate font-mono text-xs text-text-muted" title={draft.zipPath}>
                {draft.zipPath || '—'}
              </span>
            </div>
          </Field>
          {(draft.stripNote || draft.hasSql) && (
            <p className="text-xs text-text-muted">
              {[draft.stripNote, draft.hasSql ? t('settings.blueprints.hasSql') : null]
                .filter(Boolean)
                .join(' · ')}
            </p>
          )}
          <Field label={t('settings.blueprints.kind')}>
            <Dropdown
              ariaLabel={t('settings.blueprints.kind')}
              value={draft.kind}
              onChange={(v) =>
                setDraft({ ...draft, kind: v as BlueprintDraft['kind'] })
              }
              options={[
                { value: 'wordpress', label: t('settings.blueprints.kindWordPress') },
                { value: 'laravel', label: t('settings.blueprints.kindLaravel') },
                { value: 'generic', label: t('settings.blueprints.kindGeneric') },
              ]}
            />
          </Field>
          <Toggle
            label={t('settings.blueprints.createDatabase')}
            checked={draft.createDatabase}
            onChange={(on) => setDraft({ ...draft, createDatabase: on })}
          />
          {draft.createDatabase && (
            <Field label={t('settings.blueprints.dbNameTemplate')}>
              <Input
                value={draft.dbNameTemplate}
                onChange={(e) => setDraft({ ...draft, dbNameTemplate: e.target.value })}
                placeholder="{{name}}"
                autoComplete="off"
                spellCheck={false}
              />
              <Hint>{t('settings.blueprints.dbNameTemplateHint')}</Hint>
            </Field>
          )}
          <Field label={t('settings.blueprints.postCreate')}>
            <Input
              value={draft.postCreate}
              onChange={(e) => setDraft({ ...draft, postCreate: e.target.value })}
              placeholder="composer install"
              autoComplete="off"
              spellCheck={false}
            />
            <Hint>{t('settings.blueprints.postCreateHint')}</Hint>
          </Field>
          {draftError && (!draft.name.trim() || !draft.zipPath) && (
            <p role="alert" data-blueprint-incomplete className="text-xs text-danger">
              {t('ux3.blueprintIncomplete')}
            </p>
          )}
          <div className="flex flex-wrap justify-end gap-2">
            <Button type="button" size="sm" onClick={() => setDraft(null)}>
              {t('common.cancel')}
            </Button>
            <Button type="button" size="sm" variant="primary" onClick={saveDraft}>
              {t('settings.blueprints.save')}
            </Button>
          </div>
        </div>
      )}
      {confirmDialog}
    </SettingsBody>
  );
}

function pathBasename(p: string): string {
  const parts = p.replace(/\\/g, '/').split('/');
  return parts[parts.length - 1] ?? p;
}

function ResetSection() {
  const { t } = useTranslation();

  // Nothing is reset and nothing restarts: the wizard opens in place (the same event the
  // Dashboard's "Run setup again" uses), and services, sites and settings are untouched.
  return (
    <SettingsBody>
      <Button size="sm" className="w-fit" onClick={() => window.dispatchEvent(new Event(OPEN_ONBOARDING_EVENT))}>
        <Icon name="refresh" size={14} />
        {t('ux3.setupWizardRun')}
      </Button>
    </SettingsBody>
  );
}

/** HTTPS trust — own SSL fetch on mount, not tied to the global status poll. */
function HttpsSection() {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const toast = useToast();
  const { refresh } = useStore();
  // null until the first answer: "Not trusted" is only said once the check has said so.
  const [ssl, setSsl] = useState<{ trusted: boolean; caCertPath: string } | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const { confirm, dialog } = useConfirm();

  const load = useCallback(() => {
    setLoadError(null);
    void envkit.ssl
      .status()
      .then(setSsl)
      .catch((err) => setLoadError(prettifyError(err)));
  }, []);
  useEffect(load, [load]);

  const untrust = async () => {
    const ok = await confirm({
      title: t('settings.https.untrustTitle'),
      message: t('settings.https.untrustBody'),
      confirmLabel: t('settings.https.untrust'),
      variant: 'danger',
    });
    if (!ok) return;
    await runAction({
      key: 'ssl-untrust',
      label: t('settings.https.untrust'),
      global: true,
      successToast: false,
      errorToast: false,
      run: async () => {
        const result = await envkit.ssl.untrust();
        if (result.ok) toast.success(t('settings.https.untrustedToast'));
        else toast.error(result.message);
        setSsl(await envkit.ssl.status());
        await refresh();
      },
    });
  };

  if (!ssl) {
    return (
      <SettingsBody>
        {loadError ? (
          <LoadFailed error={loadError} onRetry={load} align="start" />
        ) : (
          <SkeletonGroup label={t('common.loading')} className="flex flex-col gap-2">
            <Skeleton className="h-10" />
          </SkeletonGroup>
        )}
      </SettingsBody>
    );
  }

  return (
    <SettingsBody>
      <Callout tone={ssl.trusted ? 'success' : 'warning'} role="status">
        {ssl.trusted ? t('settings.https.trusted') : t('settings.https.notTrusted')}
      </Callout>
      {ssl.caCertPath && (
        <p dir="ltr" className="selectable break-all text-start rtl:text-right font-mono text-xs text-text-muted">{ssl.caCertPath}</p>
      )}
      <HttpsTrustActions
        trusted={ssl.trusted}
        onTrust={() =>
          runAction({
            key: 'ssl-trust',
            label: t('settings.https.trust'),
            global: true,
            successToast: false,
            errorToast: false,
            run: async () => {
              const result = await envkit.ssl.trust();
              if (result.ok) {
                toast.success(t('settings.https.trustedToast'));
                setSsl(await envkit.ssl.status());
                await refresh();
              } else {
                toast.error(result.message);
              }
            },
          })
        }
        onUntrust={() => void untrust()}
      />
      {dialog}
    </SettingsBody>
  );
}

/**
 * Local DNS — what actually resolves `.test` on this machine.
 *
 * EnvKit has no DNS server: names resolve through the hosts file. On macOS
 * another dev tool can drop an `/etc/resolver/<tld>` file that hands the whole
 * TLD to a nameserver of its own, and when that tool is gone the file stays
 * behind pointing at a dead port — sites stop resolving and nothing says why
 * (issue #111). Report the conflict, explain the fix, never touch the file.
 */
function DnsSection() {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const toast = useToast();
  const [dns, setDns] = useState<DnsStatus | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);

  const load = () => {
    void envkit.dns
      .status()
      .then((s) => {
        setDns(s);
        setLoadError(null);
      })
      .catch((err) => setLoadError(prettifyError(err)));
  };
  useEffect(load, []);

  const tld = dns?.tld ?? 'test';
  const isMac = dns?.platform === 'darwin';
  const isWindows = dns?.platform === 'win32';
  const conflicts = dns?.conflicts ?? [];
  const resolver = dns?.resolver ?? null;
  const [savingMode, setSavingMode] = useState(false);

  const resolverModeOptions = useMemo(
    () => [
      { value: 'auto' as const, label: t('settings.dns.resolver.modeAuto') },
      { value: 'on' as const, label: t('settings.dns.resolver.modeOn') },
      { value: 'off' as const, label: t('settings.dns.resolver.modeOff') },
    ],
    [t],
  );

  const setResolverMode = (mode: 'auto' | 'on' | 'off') => {
    setSavingMode(true);
    void runAction({
      key: 'dns-resolver-mode',
      label: t('settings.dns.resolver.title'),
      global: true,
      successToast: false,
      run: async () => {
        await envkit.settings.save({ general: { dns_resolver: mode } });
        trackSettingChange('dns_resolver');
        load();
      },
    }).finally(() => setSavingMode(false));
  };

  // One line that says what the resolver is doing right now — honest state, no
  // spinner theatre: "listening" only when the OS is really pointed at it.
  const resolverStatus = (): { tone: 'ok' | 'muted' | 'warn' | 'danger'; text: string } | null => {
    if (!resolver) return null;
    const port = resolver.port;
    if (resolver.listening && resolver.osConfigured) {
      return { tone: 'ok', text: t('settings.dns.resolver.statusListening', { tld, port }) };
    }
    switch (resolver.error) {
      case 'needs-elevation':
        // Windows asks for the administrator only when the mode is set (no waiting helper).
        return isWindows
          ? { tone: 'muted', text: t('settings.dns.resolver.statusNeedsElevationWindows', { tld }) }
          : { tone: 'muted', text: t('settings.dns.resolver.statusNeedsElevation') };
      case 'port-taken':
        return resolver.detail
          ? { tone: 'danger', text: t('settings.dns.resolver.statusPortTakenBy', { port, detail: resolver.detail }) }
          : { tone: 'danger', text: t('settings.dns.resolver.statusPortTaken', { port }) };
      case 'bind-failed':
        return { tone: 'danger', text: t('settings.dns.resolver.statusBindFailed', { port, detail: resolver.detail ?? '' }) };
      case 'helper-unsupported':
        return { tone: 'warn', text: t('settings.dns.resolver.statusHelperUnsupported') };
      case 'helper-failed':
        return { tone: 'warn', text: t('settings.dns.resolver.statusHelperFailed', { detail: resolver.detail ?? '' }) };
      case 'foreign-resolver':
        return isWindows
          ? { tone: 'warn', text: t('settings.dns.resolver.statusForeignWindows', { tld }) }
          : { tone: 'warn', text: t('settings.dns.resolver.statusForeign', { tld }) };
      // Windows: Group Policy NRPT rules make Windows ignore EnvKit's local rule.
      case 'policy-nrpt':
        return { tone: 'warn', text: t('settings.dns.resolver.statusPolicyNrpt', { tld }) };
      case 'unsupported-platform':
        return { tone: 'muted', text: t('settings.dns.resolver.statusUnsupportedPlatform') };
      // The new app saves the mode but has no resolver yet (#224).
      case 'not-available':
        return { tone: 'muted', text: t('settings.dns.resolver.statusNotAvailable') };
      default:
        return { tone: 'muted', text: t('settings.dns.resolver.statusOff', { tld }) };
    }
  };
  const status = resolverStatus();
  const calloutTone = { ok: 'success', muted: 'info', warn: 'warning', danger: 'danger' } as const;

  return (
    <SettingsBody>
      <Hint>{t('settings.dns.hostsOnly', { tld })}</Hint>

      <Field label={t('settings.dns.resolver.title')}>
        <Dropdown
          value={resolver?.mode ?? 'auto'}
          options={resolverModeOptions}
          onChange={setResolverMode}
          disabled={dns === null || savingMode}
          ariaLabel={t('settings.dns.resolver.title')}
          className="w-fit min-w-48"
        />
      </Field>
      <Hint>{t(isMac ? 'settings.dns.resolver.hintMac' : 'settings.dns.resolver.hint', { tld })}</Hint>
      {status ? (
        <Callout tone={calloutTone[status.tone]} role="status">
          {status.text}
        </Callout>
      ) : null}
      {isWindows ? <Hint>{t('settings.dns.resolver.windowsNote', { tld })}</Hint> : null}
      {/* envkit-releases#224: the classic app's NRPT rule with the resolver off. Removed only on
          this click (one UAC prompt), never on its own. */}
      {isWindows && resolver?.leftover ? (
        <Callout tone="warning" title={t('settings.dns.leftoverRuleTitle')}>
          <p>{t('settings.dns.leftoverRuleBody', { tld })}</p>
          <Button
            busy={isBusy('dns-leftover')}
            size="sm"
            className="mt-2 w-fit"
            onClick={() =>
              runAction({
                key: 'dns-leftover',
                label: t('settings.dns.leftoverRuleRemove'),
                successToast: false,
                run: async () => {
                  await envkit.dns.cleanLeftover();
                  load();
                },
              })
            }
          >
            {t('settings.dns.leftoverRuleRemove')}
          </Button>
        </Callout>
      ) : null}

      <SettingsDivider />

      {dns === null && loadError ? (
        <LoadFailed error={loadError} onRetry={load} align="start" />
      ) : dns === null ? (
        <p className="text-sm text-text-muted">{t('settings.dns.checking')}</p>
      ) : isMac && conflicts.length === 0 ? (
        <Callout tone="success" role="status">
          {t('settings.dns.clear', { tld })}
        </Callout>
      ) : null}

      {conflicts.map((conflict) => {
        const servers = conflict.nameservers
          .map((ns) => `${ns.address}:${ns.port}`)
          .join(', ');
        return (
          <Callout
            key={conflict.path}
            tone={conflict.dead ? 'danger' : 'warning'}
            title={
              conflict.ours
                ? t('settings.dns.ownStaleTitle', { domain: conflict.domain })
                : t('settings.dns.conflictTitle', { domain: conflict.domain })
            }
          >
            <p>
              {t('settings.dns.conflictBody', {
                path: conflict.path,
                domain: conflict.domain,
                servers,
              })}
            </p>
            {conflict.ours ? (
              <p>{t('settings.dns.ownStale', { domain: conflict.domain })}</p>
            ) : (
              <>
                <p>
                  {conflict.dead
                    ? t('settings.dns.conflictDead', { domain: conflict.domain })
                    : t('settings.dns.conflictLive', { domain: conflict.domain })}
                </p>
                <p>{t('settings.dns.notOurs')}</p>
              </>
            )}
            {/* A shell command is LTR regardless of the UI language. */}
            <code
              dir="ltr"
              className="block select-all break-all rounded bg-surface px-2 py-1 text-start font-mono text-xs"
            >
              sudo rm {conflict.path}
            </code>
          </Callout>
        );
      })}

      {/* Linux has no one resolver cache to flush (the engine answers "not flushed" there, as
          Electron's flushDns does for anything but Windows and macOS): the offer is left out. */}
      {envkit.platform !== 'linux' && (
      <>
      {(isMac || dns === null || conflicts.length > 0) && <SettingsDivider />}
      <Hint>{t(isMac ? 'settings.dns.flushHintMac' : 'settings.dns.flushHint')}</Hint>
      <Button
        busy={isBusy('dns-flush')}
        size="sm"
        className="w-fit"
        onClick={() =>
          runAction({
            key: 'dns-flush',
            label: t('settings.dns.flush'),
            global: true,
            successToast: false,
            errorToast: false,
            run: async () => {
              const result = await envkit.dns.flush();
              if (result.flushed) toast.success(t('settings.dns.flushedToast'));
              else toast.error(t('settings.dns.flushFailed'), { reported: false });
              load();
            },
          })
        }
      >
        {t('settings.dns.flush')}
      </Button>
      </>
      )}
    </SettingsBody>
  );
}

/** Service enable toggles — isolated local state so toggling one doesn't re-render siblings. */
function ServicesToggleSection() {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const { config, refresh } = useStore();
  // What is saved; re-synced only when a saved value changes (not on every refresh(), which
  // dropped switches the user had not saved yet).
  const savedKey = JSON.stringify(
    Object.fromEntries(SETTINGS_SERVICES.map(({ key }) => [key, config?.services?.[key]?.enabled !== false])),
  );
  const [serviceEnabled, setServiceEnabled, switchesStored] = useSavedDraft(JSON.parse(savedKey) as Record<string, boolean>);
  const switches = JSON.stringify(serviceEnabled);
  const dirty = switches !== savedKey;
  const stored = useDirtyFlag(dirty, undefined, switches);

  return (
    <SettingsBody className="max-w-2xl">
      <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
        {SETTINGS_SERVICES.map(({ key, label }) => (
          <Toggle
            key={key}
            label={label}
            checked={serviceEnabled[key] ?? true}
            onChange={(checked) => setServiceEnabled((prev) => ({ ...prev, [key]: checked }))}
          />
        ))}
      </div>
      <div className="flex flex-wrap items-center gap-3">
      <Button
        busy={isBusy('settings-save')}
        variant={dirty ? 'primary' : 'ghost'}
        disabled={!dirty}
        size="sm"
        className="w-fit"
        onClick={() =>
          runAction({
            key: 'settings-save',
            label: t('settings.servicesPanel.save'),
            successMessage: t('settings.servicesPanel.saved'),
            global: true,
            run: async () => {
              const services: Record<string, { enabled: boolean }> = {};
              for (const { key } of SETTINGS_SERVICES) {
                services[key] = { enabled: serviceEnabled[key] ?? true };
              }
              await envkit.settings.save({ services });
              stored();
              switchesStored();
              trackSettingChange('services');
              await refresh();
            },
          })
        }
      >
        {t('settings.servicesPanel.save')}
      </Button>
      {dirty && (
        <span data-unsaved role="status" className="text-xs text-text-muted">
          {t('ux3.unsaved')}
        </span>
      )}
      </div>
    </SettingsBody>
  );
}

/** Web server switch + default site — site list loaded once on mount. */
function WebServerSettingsSection() {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const { config, refresh } = useStore();
  const defaultSite = config?.general?.default_site ?? '';
  const [siteNames, setSiteNames] = useState<string[]>([]);

  useEffect(() => {
    void envkit
      .sites()
      .then((sites) => {
        setSiteNames(
          (sites as { name: string }[]).map((s) => s.name).sort((a, b) => a.localeCompare(b)),
        );
      })
      // The picker keeps "None" (always valid) when the site list can't be read.
      .catch(() => undefined);
  }, []);

  const siteOptions = useMemo(
    () => [
      { value: '', label: t('settings.webServer.noDefaultSiteOption') },
      ...siteNames.map((n) => ({ value: n, label: n })),
    ],
    [siteNames, t],
  );

  return (
    <SettingsBody className="max-w-lg">
      <WebServerSwitch />

      <SettingsDivider />

      <Field label={t('settings.webServer.defaultSite')}>
        <Dropdown
          className="max-w-sm"
          ariaLabel={t('settings.webServer.defaultSite')}
          value={defaultSite}
          options={siteOptions}
          onChange={(v) =>
            runAction({
              key: 'set-default-site',
              label: t('settings.webServer.defaultSite'),
              global: true,
              run: async () => {
                await envkit.settings.save({ general: { default_site: v } });
                trackSettingChange('default_site');
                await refresh();
              },
            })
          }
        />
      </Field>
      <Hint>{t('settings.webServer.defaultSiteHint')}</Hint>

      <SettingsDivider />

      <TldField />
    </SettingsBody>
  );
}

function formatMB(bytes: number): string {
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

/**
 * The `.test` TLD field, isolated into its own component so typing in it only
 * re-renders this subtree — not the whole (large) Settings page and its sibling
 * sections. Mirrors how UpdatesSection/PortsSection keep their own local state.
 */
function TldField() {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const { config, refresh } = useStore();
  const configuredTld = config?.general?.tld ?? 'test';
  const [tldInput, setTldInput, tldStored] = useSavedDraft(configuredTld);
  const { confirm, dialog: confirmDialog } = useConfirm();
  // A leading dot is forgiven; the rest must be a plain DNS label.
  const wanted = tldInput.trim().replace(/^\./, '').toLowerCase();
  const valid = /^[a-z0-9]([a-z0-9-]*[a-z0-9])?$/.test(wanted);
  const changed = wanted !== configuredTld;

  return (
    <>
      <Field group label={t('settings.webServer.tld')}>
        <div className="flex items-center gap-2">
          <div dir="ltr" className="flex items-center gap-2">
            <span className="text-text-muted">.</span>
            <Input
              className="max-w-32"
              aria-label={t('settings.webServer.tld')}
              aria-invalid={changed && !valid ? true : undefined}
              autoComplete="off"
              spellCheck={false}
              value={tldInput}
              onChange={(e) => setTldInput(e.target.value)}
              placeholder="test"
            />
          </div>
          <Button
            busy={isBusy('set-tld')}
            size="sm"
            variant={changed && valid ? 'primary' : 'ghost'}
            disabled={!changed || !valid}
            onClick={async () => {
              // Every site's address, hosts entry and certificate changes: asked first.
              const ok = await confirm({
                title: t('ux3.tldConfirmTitle'),
                message: t('ux3.tldConfirmBody', { from: configuredTld, to: wanted }),
                confirmLabel: t('settings.webServer.saveTld'),
                variant: 'primary',
              });
              if (!ok) return;
              void runAction({
                key: 'set-tld',
                label: t('settings.webServer.saveTld'),
                global: true,
                run: async () => {
                  await envkit.setTld(wanted);
                  tldStored();
                  trackSettingChange('tld');
                  await refresh();
                },
              });
            }}
          >
            {t('settings.webServer.saveTld')}
          </Button>
        </div>
      </Field>
      {changed && !valid && (
        <p role="alert" className="text-xs text-danger">
          {t('ux3.tldInvalid')}
        </p>
      )}
      <Hint>{t(envkit.platform === 'win32' ? 'settings.webServer.tldHint' : 'ux3.os.tldHint')}</Hint>
      {confirmDialog}
    </>
  );
}


/**
 * Edit service listen ports. Valkey/Typesense have no Windows build, so no port to edit there.
 * `labelKey`: a label with ordinary words in it, in the user's language.
 */
const ALL_PORT_FIELDS: ({ key: keyof ServicePorts } & ({ label: string } | { labelKey: string }))[] = [
  { key: 'nginxHttp', label: 'Nginx HTTP' },
  { key: 'nginxSsl', label: 'Nginx HTTPS' },
  { key: 'apacheHttp', label: 'Apache HTTP' },
  { key: 'apacheSsl', label: 'Apache HTTPS' },
  { key: 'caddyHttp', label: 'Caddy HTTP' },
  { key: 'caddySsl', label: 'Caddy HTTPS' },
  { key: 'frankenphpHttp', label: 'FrankenPHP HTTP' },
  { key: 'frankenphpSsl', label: 'FrankenPHP HTTPS' },
  { key: 'mysql', label: 'MySQL / MariaDB' },
  { key: 'postgres', label: 'PostgreSQL' },
  { key: 'redis', label: 'Redis' },
  { key: 'memcached', label: 'Memcached' },
  { key: 'valkey', label: 'Valkey' },
  { key: 'typesense', label: 'Typesense API' },
  { key: 'typesensePeering', labelKey: 'settings.ports.names.typesensePeering' },
  { key: 'mailpitSmtp', label: 'Mailpit SMTP' },
  { key: 'mailpitUi', labelKey: 'settings.ports.names.mailpitUi' },
  { key: 'mongodb', label: 'MongoDB' },
  { key: 'mercure', label: 'Mercure' },
  { key: 'rustfs', label: 'RustFS S3 API' },
  { key: 'rustfsConsole', labelKey: 'settings.ports.names.rustfsConsole' },
  { key: 'opensearch', label: 'OpenSearch' },
  { key: 'opensearchTransport', labelKey: 'settings.ports.names.opensearchTransport' },
  { key: 'rabbitmq', label: 'RabbitMQ AMQP' },
  { key: 'rabbitmqManagement', labelKey: 'settings.ports.names.rabbitmqManagement' },
  { key: 'tomcat', label: 'Tomcat HTTP' },
  { key: 'php', label: 'PHP FastCGI' },
];
// The same platform rule as the switches in Settings → Services (SETTINGS_SERVICES): no Apache
// off Windows, so no port boxes for services that can't be installed there.
const NOT_OFF_WINDOWS = new Set<keyof ServicePorts>([
  'apacheHttp',
  'apacheSsl',
  'opensearch',
  'opensearchTransport',
  'rabbitmq',
  'rabbitmqManagement',
]);
const PORT_FIELDS =
  envkit.platform === 'win32'
    ? ALL_PORT_FIELDS.filter((f) => !MAC_ONLY_SERVICES.has(f.key) && f.key !== 'typesensePeering')
    : ALL_PORT_FIELDS.filter((f) => !NOT_OFF_WINDOWS.has(f.key));

/** Rows only the new EnvKit's engine answers (#106): hidden when ports.get has no value for them. */
const ENGINE_ONLY_PORTS = new Set<keyof ServicePorts>([
  'typesensePeering',
  'opensearch',
  'opensearchTransport',
  'rabbitmq',
  'rabbitmqManagement',
  'tomcat',
]);

/** Manage the listen port of each service. */
function PortsSection() {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const { refresh, clearPortErrors } = useStore();
  const toast = useToast();
  const [ports, setPorts] = useState<ServicePorts | null>(null);
  const [edited, setEdited] = useState<Record<string, string>>({});
  // Read now: the switch mounts after the ports load, and Settings marks it seen on opening this tab.
  const [lanAccessFirstLook] = useState(() => !isFeatureSeen(LAN_ACCESS_FEATURE_ID));

  const [loadError, setLoadError] = useState<string | null>(null);
  // Boxes that failed the last Save attempt; cleared as the user corrects them.
  const [checked, setChecked] = useState(false);

  /** `from`: the boxes as they are known to the engine; a box typed in since keeps its text. */
  const load = async (from: Record<string, string> = {}) => {
    const p = await envkit.ports.get();
    setPorts(p);
    const read = Object.fromEntries(Object.entries(p).map(([k, v]) => [k, String(v)]));
    setEdited((now) => keepTyped(now, from, read));
    setLoadError(null);
  };
  const firstLoad = () => void load().catch((err) => setLoadError(prettifyError(err)));
  const stored = useDirtyFlag(ports !== null && PORT_FIELDS.some(({ key }) => (edited[key] ?? '').trim() !== String(ports[key] ?? '').trim()), undefined, JSON.stringify(edited));

  useEffect(() => {
    firstLoad();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  if (!ports && loadError) {
    return (
      <SettingsBody>
        <LoadFailed error={loadError} onRetry={firstLoad} />
      </SettingsBody>
    );
  }
  if (!ports) {
    return (
      <SettingsBody>
        <SkeletonGroup label={t('common.loading')} className="flex flex-col gap-3">
          {[0, 1, 2, 3].map((i) => (
            <Skeleton key={i} className="h-14 rounded-lg" />
          ))}
        </SkeletonGroup>
      </SettingsBody>
    );
  }

  // Only a box the user changed can be wrong: one still holding what the engine gave (whatever
  // that is) or left empty where the engine gave no port is never marked, so it can't block Save.
  const boxBad = (key: keyof ServicePorts) => {
    const text = (edited[key] ?? '').trim();
    if (text === String(ports[key] ?? '').trim()) return false;
    return !portBoxValid(text);
  };

  return (
    <SettingsBody className="max-w-2xl">
      <LanAccessControl firstLook={lanAccessFirstLook} />
      <LanShareButton />
      {/* Label above the box: one column edge for every label, however long the service name. */}
      <div className="grid grid-cols-2 gap-x-6 gap-y-3 xl:grid-cols-3">
        {PORT_FIELDS.filter((f) => !ENGINE_ONLY_PORTS.has(f.key) || ports[f.key] != null).map((f) => (
          <Field key={f.key} label={'labelKey' in f ? t(f.labelKey) : f.label}>
            <Input
              className={cn('max-w-28', checked && boxBad(f.key) && 'border-danger/60')}
              inputMode="numeric"
              aria-invalid={checked && boxBad(f.key) ? true : undefined}
              value={edited[f.key] ?? ''}
              onChange={(e) => setEdited((prev) => ({ ...prev, [f.key]: e.target.value }))}
            />
            {checked && boxBad(f.key) && (
              <span role="alert" data-port-invalid={f.key} className="text-xs text-danger">
                {t('ux3.portInvalid')}
              </span>
            )}
          </Field>
        ))}
      </div>
      <Button
        busy={isBusy('save-ports')}
        variant="primary"
        size="sm"
        className="w-fit"
        onClick={() => {
          // A box that is not a port is marked and nothing is saved (it used to be skipped
          // without a word, next to a "completed" toast).
          setChecked(true);
          if (PORT_FIELDS.some((f) => boxBad(f.key))) return;
          void runAction({
            key: 'save-ports',
            label: t('settings.ports.save'),
            global: true,
            // One outcome: "No port changes to save." or "Ports saved…", said below.
            successToast: false,
            run: async () => {
              const patch: Partial<ServicePorts> = {};
              for (const f of PORT_FIELDS) {
                const text = (edited[f.key] ?? '').trim();
                if (portBoxValid(text) && Number(text) !== ports[f.key]) patch[f.key] = Number(text);
              }
              if (Object.keys(patch).length === 0) {
                toast.info(t('settings.ports.noChanges'));
                return;
              }
              let result: { status?: Status } | null;
              // What failed on a taken port is started on its new one, or says so anew.
              clearPortErrors();
              try {
                result = (await envkit.ports.set(patch)) as { status?: Status } | null;
                stored();
              } catch (err) {
                // Saved, but a service that ran before is stopped now: say which one and why.
                const down = portsNotStarted(err instanceof Error ? err.message : String(err));
                if (down.length === 0) throw err;
                await load(edited);
                await refresh();
                setChecked(false);
                toast.error(
                  down
                    .map(({ name, port, reason }) => {
                      const held = portConflict(reason);
                      return t('settings.ports.savedNotStarted', { name, port, reason: held ? heldSentence(held, t) : prettifyError(reason) });
                    })
                    .join('\n'),
                  { reported: errorWasReported(err) && down.some((d) => errorToastIsReported(d.reason)) },
                );
                return;
              }
              trackSettingChange('ports');
              await load(edited);
              await refresh();
              setChecked(false);
              // A stopped service: nothing was started on its new port, so look who is on it.
              const taken: string[] = [];
              for (const { name, port } of untriedPorts(patch, result?.status ?? null)) {
                const report = await envkit.ports.holder?.(port).catch(() => null);
                if (!report || report.keep === 'envkit' || (report.holders.length === 0 && report.keep !== 'system')) continue;
                const exe = report.holders[0]?.exe;
                const reason = heldSentence({ port, holder: exe && report.keep !== 'system' ? holderName(exe) : null, system: report.keep === 'system' }, t);
                taken.push(t('settings.ports.savedPortTaken', { name, port, reason }));
              }
              if (taken.length > 0) toast.warning(taken.join('\n'));
              else toast.success(t('settings.ports.saved'));
            },
          });
        }}
      >
        {t('settings.ports.save')}
      </Button>
    </SettingsBody>
  );
}
