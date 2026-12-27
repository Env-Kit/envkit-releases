import { prettifyError } from '@/lib/pretty-error';
import { retryOnDisconnect } from '@/lib/retry-on-disconnect';
import { withoutPortErrors } from '@/lib/port-conflict';
import { BUNDLED_RUNTIME } from '@/lib/constants';
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from 'react';
import i18n from 'i18next';
import { envkit } from '@/lib/envkit';
import { serviceDisplay } from '@/lib/mysql-engine';
import { bootSnapshot } from '@/lib/boot-snapshot';
import { prefetchDatabasesDetails } from '@/lib/databases-cache';
import { useToast } from '@/lib/toast';
import { useVisibilityPausedInterval } from '@/lib/use-visibility-paused-interval';
import type {
  AppConfig,
  BundledService,
  RuntimeService,
  Site,
  Status,
} from '@/lib/types';
import type { InstallProgressPayload } from '@shared/ipc';
import { calmNoticeTone } from '@shared/environment-errors';
import { installDoneText } from '@/lib/install-done';
import { forgetPrepareRuns } from '@/lib/prepare-runs';
import { StatusOrder, removedSites, withLiveOf } from '@/lib/status-order';

const RUNTIME_TO_BUNDLED: Record<string, string> = {
  nginx: 'nginx',
  apache: 'apache',
  'php-fpm': 'php',
  mysql: 'mysql',
  postgres: 'postgres',
  redis: 'redis',
  mailpit: 'mailpit',
  mongodb: 'mongodb',
};

export function bundledIdForRuntime(runtime: string): string {
  return RUNTIME_TO_BUNDLED[runtime] ?? runtime;
}

/** How often the store refreshes live service state, on every route. */
const GLOBAL_POLL_MS = 4000;

/**
 * A statusLive bundled entry: everything in BundledService except the heavy
 * `versions` catalog (omitted from the 4s poll payload), plus the runtime
 * fields the engine attaches.
 */
type LiveBundledEntry = Omit<BundledService, 'versions'> & {
  versions?: BundledService['versions'];
  runtimeState?: string;
  runtimeMessage?: string;
  pid?: number;
  hasUpdate?: boolean;
};

// Compact change-detection signatures for the 4s live poll: only the fields
// that actually change at runtime, so an unchanged tick costs a short string
// compare instead of JSON.stringify over the whole payload.
function liveServicesSignature(list: RuntimeService[]): string {
  let sig = '';
  for (const s of list) {
    sig += `${s.name}|${s.state}|${s.pid ?? ''}|${s.port ?? ''}|${s.message ?? ''}\n`;
  }
  return sig;
}

function liveBundledSignature(list: LiveBundledEntry[]): string {
  let sig = '';
  for (const b of list) {
    sig += `${b.id}|${b.runtimeState ?? ''}|${b.pid ?? ''}|${b.installed}|${
      b.installedVersion ?? ''
    }|${b.hasUpdate ?? ''}|${b.runtimeMessage ?? ''}\n`;
  }
  return sig;
}

export function runtimeStatus(status: Status | null, name: string): RuntimeService {
  return status?.services?.find((s) => s.name === name) ?? { name, state: 'stopped' };
}

export function bundledById(status: Status | null, id: string): BundledService | undefined {
  return status?.bundledServices?.find((s) => s.id === id);
}

export interface InstallProgressState {
  percent: number;
  message: string;
  phase: string;
}

interface StoreApi {
  status: Status | null;
  config: AppConfig | null;
  bootError: string | null;
  bootstrapping: boolean;
  autostart: string;
  starting: ReadonlySet<string>;
  rowErrors: ReadonlyMap<string, string>;
  globalError: string | null;
  installProgress: Record<string, InstallProgressState>;
  setStatus: (s: Status) => void;
  setConfig: (c: AppConfig) => void;
  refresh: () => Promise<void>;
  refreshLive: () => Promise<void>;
  /** Runs `work` (a web server switch) without showing the states it passes through. Refresh after it. */
  holdStatus: <T>(work: () => Promise<T>) => Promise<T>;
  setRowError: (id: string, msg: string) => void;
  clearRowError: (id: string) => void;
  clearRowErrors: () => void;
  /** The ports changed: start errors about a taken port are out of date. */
  clearPortErrors: () => void;
  setGlobalError: (msg: string | null) => void;
}

const StoreContext = createContext<StoreApi | null>(null);

export function StoreProvider({ children }: { children: ReactNode }) {
  const toast = useToast();
  // A window rebuilt after an unload starts from the page's last snapshot (boot-snapshot.ts).
  const [status, setStatusState] = useState<Status | null>(() => (bootSnapshot()?.status as Status | undefined) ?? null);
  const [config, setConfigState] = useState<AppConfig | null>(() => (bootSnapshot()?.config as AppConfig | undefined) ?? null);
  const [bootError, setBootError] = useState<string | null>(null);
  const [bootstrapping, setBootstrapping] = useState(false);
  const [autostart, setAutostart] = useState('');
  const [starting, setStarting] = useState<ReadonlySet<string>>(new Set());
  const [rowErrors, setRowErrors] = useState<ReadonlyMap<string, string>>(new Map());
  const [globalError, setGlobalError] = useState<string | null>(null);
  const [installProgress, setInstallProgress] = useState<Record<string, InstallProgressState>>({});

  const statusRef = useRef<Status | null>(null);
  statusRef.current = status;
  const configRef = useRef<AppConfig | null>(null);
  configRef.current = config;
  // What a rebuilt window starts from (boot-snapshot.ts): asked by the Tauri shell right before
  // it unloads the hidden window.
  useEffect(() => {
    window.__envkitUnloadSnapshot = () => ({ status: statusRef.current, config: configRef.current });
    return () => {
      delete window.__envkitUnloadSnapshot;
    };
  }, []);

  // Which answer is newer when two are under way (status-order.ts).
  const order = useRef<StatusOrder | null>(null);
  order.current ??= new StatusOrder();
  const statusOrder = order.current;

  // A removed site's Prepare run goes with it, however it was removed (window, CLI, MCP): a new
  // site of the same name must not open on the old one's failure.
  const lastStatus = useRef<Status | null>(null);
  useEffect(() => {
    removedSites(lastStatus.current, status).forEach(forgetPrepareRuns);
    lastStatus.current = status;
  }, [status]);

  const setStatus = useCallback((s: Status) => {
    statusOrder.acceptFull(statusOrder.issue());
    setStatusState(s);
  }, [statusOrder]);
  const setConfig = useCallback((c: AppConfig) => setConfigState(c), []);

  const scheduleFullRefresh = useCallback((run: () => Promise<void>) => {
    const fire = () => void run().catch(() => {});
    window.setTimeout(() => {
      if (typeof window.requestIdleCallback === 'function') {
        window.requestIdleCallback(fire, { timeout: 12_000 });
      } else {
        fire();
      }
    }, 2500);
  }, []);

  const holdStatus = useCallback(async <T,>(work: () => Promise<T>): Promise<T> => {
    const release = statusOrder.hold();
    try {
      return await work();
    } finally {
      release();
    }
  }, [statusOrder]);

  const refresh = useCallback(async () => {
    const asked = statusOrder.issue();
    const [s, c] = await Promise.all([
      envkit.status() as Promise<Status>,
      envkit.config() as Promise<AppConfig>,
    ]);
    const accept = statusOrder.acceptFull(asked);
    if (accept !== 'drop') {
      setStatusState((prev) => (accept === 'keepLive' ? withLiveOf(prev, s) : s));
      setConfigState(c);
    }
    // The engine answers: a failed first load (bootError) is over.
    setBootError(null);
    // Warm the Databases page cache from THIS status snapshot — the store's
    // full refresh is the single owner of the expensive envkit.status() call
    // (prefetch-routes used to fire its own racing copy at startup).
    prefetchDatabasesDetails(s);
  }, [statusOrder]);

  const refreshLive = useCallback(async () => {
    try {
      const asked = statusOrder.issue();
      const live = await envkit.statusLive();
      if (!statusOrder.acceptLive(asked)) return;
      const nextServices = live.services as RuntimeService[];
      // statusLive omits the (static, heavy) per-service version catalogs —
      // carry them over from the previous snapshot below.
      const nextBundledLive = live.bundledServices as LiveBundledEntry[];
      setStatusState((prev) => {
        if (!prev) return prev;
        // The 4s poll returns freshly-allocated arrays every time. Bail out when
        // the runtime state is identical so we don't re-render every useStore()
        // consumer (sidebar, top bar, service rows…) on every tick. Compare a
        // compact signature of the fields that actually change at runtime, not
        // a JSON.stringify of the whole payload.
        if (
          liveServicesSignature(prev.services) === liveServicesSignature(nextServices) &&
          liveBundledSignature(prev.bundledServices) === liveBundledSignature(nextBundledLive)
        ) {
          return prev;
        }
        const prevById = new Map(prev.bundledServices.map((b) => [b.id, b]));
        const nextBundled: BundledService[] = nextBundledLive.map((b) => ({
          ...b,
          versions: b.versions ?? prevById.get(b.id)?.versions ?? [],
        }));
        return { ...prev, services: nextServices, bundledServices: nextBundled };
      });
      if (!statusRef.current) {
        setStatusState((await envkit.status()) as Status);
      }
      // The engine answers (it came up after a failed first load): the "failed to start" banner
      // and the Sites badge go away by themselves, without a restart.
      setBootError(null);
    } catch {
      // keep last good state
    }
  }, [statusOrder]);

  const setRowError = useCallback((id: string, msg: string) => {
    // An instruction ("Add an FTP user first") is not a failure: no Failed badge or banner.
    if (calmNoticeTone(msg) === 'info') return;
    setRowErrors((prev) => new Map(prev).set(id, msg));
  }, []);
  const clearRowError = useCallback((id: string) => {
    setRowErrors((prev) => {
      if (!prev.has(id)) return prev;
      const next = new Map(prev);
      next.delete(id);
      return next;
    });
  }, []);
  const clearRowErrors = useCallback(() => setRowErrors(new Map()), []);
  const clearPortErrors = useCallback(() => setRowErrors((prev) => withoutPortErrors(prev, () => true)), []);
  // However it came up (Start all, a port saved in Settings, the CLI), a running service has its
  // port: the page would still offer to close the program that was on the old one.
  useEffect(() => {
    const running = new Set(status?.services.filter((s) => s.state === 'running').map((s) => s.name));
    setRowErrors((prev) => withoutPortErrors(prev, (id) => running.has(BUNDLED_RUNTIME[id] ?? id)));
  }, [status]);

  // Bootstrap phase + install-progress wiring (subscribe once).
  useEffect(() => {
    const offProgress = envkit.services.onInstallProgress((p: InstallProgressPayload) => {
      setInstallProgress((prev) => ({
        ...prev,
        [p.serviceId]: { percent: p.percent, message: p.message, phase: p.phase },
      }));
      if (p.phase === 'done' || p.phase === 'error') {
        if (p.phase === 'done') {
          const svc = bundledById(statusRef.current, p.serviceId);
          toast.success(installDoneText(p, svc?.name));
        } else if (/cancel/i.test(p.message)) {
          // A cancelled install is a clean stop, not an error.
          toast.info(p.message);
        } else {
          // The button that ran it says the same with its name in front: tidied alike, one toast is left.
          toast.error(p.message ? prettifyError(p.message) : i18n.t('serviceDetail.installFailed'));
        }
        window.setTimeout(
          () => {
            setInstallProgress((prev) => {
              const next = { ...prev };
              delete next[p.serviceId];
              return next;
            });
            void refresh();
          },
          p.phase === 'done' ? 500 : 0,
        );
      }
    });

    const offPhase = envkit.bootstrap.onPhase((phase) => {
      if (phase === 'config') {
        setBootstrapping(true);
        setAutostart('Preparing…');
        void refreshLive();
        return;
      }
      if (phase === 'listed') {
        setAutostart('Starting services…');
        setStarting(new Set());
        return;
      }
      if (phase && typeof phase === 'object' && phase.kind === 'starting') {
        const id = bundledIdForRuntime(phase.service);
        setStarting((prev) => new Set(prev).add(id));
        const svc = bundledById(statusRef.current, id);
        setAutostart(i18n.t('serviceDetail.startingName', { name: serviceDisplay(id, svc?.name ?? phase.service, id, svc?.installedVersion).name }));
        return;
      }
      if (phase && typeof phase === 'object' && phase.kind === 'started') {
        const id = bundledIdForRuntime(phase.service);
        setStarting((prev) => {
          const next = new Set(prev);
          next.delete(id);
          return next;
        });
        void refreshLive();
        return;
      }
      if (phase === 'finishing') {
        setAutostart('Finishing setup…');
        return;
      }
      if (phase === 'ready') {
        setStarting(new Set());
        setBootstrapping(false);
        setAutostart('');
      }
    });

    const offDone = envkit.bootstrap.onDone((payload) => {
      setStarting(new Set());
      setBootstrapping(false);
      setAutostart('');
      if (payload?.error) {
        toast.error(payload.error);
        setGlobalError(payload.error);
      }
      scheduleFullRefresh(refresh);
    });

    // An AI client (MCP) added/removed a site or toggled a service — re-pull so
    // the change shows live, without an app restart. The 4s poll only refreshes
    // runtime service state, not the sites list, so this is what keeps them in sync.
    const offExternal = envkit.onExternalChange(() => {
      void refresh();
    });

    // Fast first paint (no certutil / netstat); full status after idle.
    void (async () => {
      try {
        // Again when the engine connection dropped under these calls (an update's relaunch can
        // reach the previous daemon in its last second), before any "failed to start".
        const [live, sites, c] = await retryOnDisconnect(() =>
          Promise.all([envkit.statusLive(), envkit.sites() as Promise<Site[]>, envkit.config() as Promise<AppConfig>]),
        );
        setBootError(null);
        setConfigState(c);
        setStatusState((prev) => {
          // A rebuilt window's snapshot (boot-snapshot.ts) already has the catalogs: keep them.
          const prevById = new Map((prev?.bundledServices ?? []).map((b) => [b.id, b]));
          return {
            ...(prev ?? {}),
            services: live.services as RuntimeService[],
            // The live payload has no version catalogs — seed them empty; the
            // scheduled full status() below fills them in. Consumers already
            // treat versions as possibly-empty.
            bundledServices: (live.bundledServices as LiveBundledEntry[]).map((b) => ({
              ...b,
              versions: b.versions ?? prevById.get(b.id)?.versions ?? [],
            })),
            sites,
          };
        });
      } catch (err) {
        setBootError(prettifyError(err));
        return;
      }
      scheduleFullRefresh(refresh);
    })();

    return () => {
      offProgress();
      offPhase();
      offDone();
      offExternal();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Global live-status poll: keep service runtime state fresh on EVERY route,
  // not only the Dashboard. Without this, pages like Services/Settings froze on
  // the last snapshot (e.g. showing Apache "Stopped" after it had come back up).
  // Pause the whole netstat poll while the window is hidden (no timer wakeups at
  // all), and refresh once immediately on return so the snapshot is never stale.
  useVisibilityPausedInterval(() => void refreshLive(), GLOBAL_POLL_MS);

  const api = useMemo<StoreApi>(
    () => ({
      status,
      config,
      bootError,
      bootstrapping,
      autostart,
      starting,
      rowErrors,
      globalError,
      installProgress,
      setStatus,
      setConfig,
      refresh,
      refreshLive,
      holdStatus,
      setRowError,
      clearRowError,
      clearRowErrors,
      clearPortErrors,
      setGlobalError,
    }),
    [
      status,
      config,
      bootError,
      bootstrapping,
      autostart,
      starting,
      rowErrors,
      globalError,
      installProgress,
      setStatus,
      setConfig,
      refresh,
      refreshLive,
      holdStatus,
      setRowError,
      clearRowError,
      clearRowErrors,
      clearPortErrors,
    ],
  );

  return <StoreContext.Provider value={api}>{children}</StoreContext.Provider>;
}

export function useStore(): StoreApi {
  const ctx = useContext(StoreContext);
  if (!ctx) throw new Error('useStore must be used within StoreProvider');
  return ctx;
}
