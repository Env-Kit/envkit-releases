import { portConflict } from '@/lib/port-conflict';
import {
  createContext,
  useCallback,
  useContext,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from 'react';
import { useTranslation } from 'react-i18next';
import { useToast, type ToastAction } from '@/lib/toast';
import { envkit } from '@/lib/envkit';
import { prettifyError } from '@/lib/pretty-error';
import { errorToastIsReported } from '@shared/environment-errors';
import { errorWasReported } from '@/lib/reported-errors';
import { Modal } from '@/components/ui/Modal';
import { Button } from '@/components/ui/primitives';
import { RuntimeInstallProgress } from '@/components/RuntimeInstallProgress';
import {
  FTP_USERS_HASH,
  isFtpNoUsers,
  isPhpNoDefault,
  phpNoDefaultPick,
  vcFixDefaultVersion,
  vcRedistFix,
} from '@/lib/guided-errors';

/** Microsoft's link to the latest x64 Visual C++ Redistributable (php_runs::VC_REDIST_URL). */
const VC_REDIST_URL = 'https://aka.ms/vc14/vc_redist.x64.exe';

/** A service crash whose message points at a missing/outdated MSVC runtime. */
export function isVcppRuntimeError(msg: string): boolean {
  // A message that already names Microsoft's current redistributable (the engine's PHP
  // can't-start check: PHP 8.6 needs runtime 14.50+, which the All-in-One Runtimes 2.5.0
  // bundle isn't known to carry) points there itself: no AIO prompt on top of it.
  if (/aka\.ms\/vc14\//i.test(msg)) return false;
  return /visual c\+\+|vcruntime140|msvcp140/i.test(msg);
}

export interface RunActionOptions {
  /** Unique key — concurrent calls with the same key are ignored. */
  key: string;
  run: () => Promise<unknown>;
  /** Human-readable action name for toasts. */
  label?: string;
  /** Drive the top-bar-wide busy indicator. */
  global?: boolean;
  /** Info toast when the action starts (default: true if label set). */
  startToast?: boolean;
  /** Success toast when done (default: true if label or successMessage). */
  successToast?: boolean;
  /** Override success text (default: "{label} completed"). */
  successMessage?: string;
  /** Error toast on failure (default: true). */
  errorToast?: boolean;
  /** A taken port needs no toast: the page that ran this shows who has it, with the buttons. */
  portShownOnPage?: boolean;
  rethrow?: boolean;
  /**
   * Live detail for the pending toast: called once with a setter, returns its unsubscribe. The
   * newest line shows as one small line under the title (a download's progress).
   */
  detailFeed?: (set: (line: string) => void) => () => void;
}

interface ActionApi {
  runAction: (opts: RunActionOptions) => Promise<unknown>;
  isBusy: (key: string) => boolean;
  globalBusy: boolean;
  /** True while ANY action (global or not) is in flight — drives the top progress bar. */
  anyBusy: boolean;
}

const ActionContext = createContext<ActionApi | null>(null);

export function ActionProvider({ children }: { children: ReactNode }) {
  const toast = useToast();
  const { t } = useTranslation();
  const [busyKeys, setBusyKeys] = useState<ReadonlySet<string>>(new Set());
  const [globalCount, setGlobalCount] = useState(0);
  // When a service action fails on a C++ runtime error, offer All-in-One Runtimes.
  const [aioOpen, setAioOpen] = useState(false);
  // Synchronous dedupe guard (state updates are async).
  const inFlight = useRef<Set<string>>(new Set());
  // The guided fixes below run the failed action again after their own step.
  const runRef = useRef<(opts: RunActionOptions) => Promise<unknown>>(async () => undefined);

  /**
   * A next step for an error that has one (lib/guided-errors.ts), as the toast's button: install
   * the Visual C++ runtime the failure names, or make the newest installed PHP the default when
   * none is. Each runs the failed action again afterwards.
   */
  const guidedAction = useCallback(
    (raw: string, retry: () => Promise<unknown>): ToastAction | undefined => {
      const installVc = envkit.runtime?.installVcRedist;
      const vc = envkit.platform === 'win32' && installVc ? vcRedistFix(raw) : null;
      if (vc && installVc) {
        return {
          label: t('runtime.installVcRedist'),
          onClick: () =>
            void runRef.current({
              key: 'install-vc-redist',
              global: true,
              successToast: false,
              // Its steps show on the runtime card (RuntimeInstallProgress).
              run: async () => {
                let r;
                try {
                  r = await installVc(vc.min);
                } catch (e) {
                  void envkit.shell.openExternal(VC_REDIST_URL).catch(() => {});
                  throw e;
                }
                if (r.outcome === 'restart') {
                  toast.info(r.note);
                  return;
                }
                if (r.outcome === 'declined' || r.outcome === 'failed') {
                  // A failed install: Microsoft's download page, to install it by hand.
                  if (r.outcome === 'failed') void envkit.shell.openExternal(VC_REDIST_URL).catch(() => {});
                  throw new Error(r.note);
                }
                const version = vcFixDefaultVersion(raw);
                if (version) {
                  await envkit.php.setDefault(version);
                  toast.success(t('runtime.phpDefaultNow', { version }));
                }
                // A start (or anything that isn't "make it the default again") runs again.
                if (!version || isPhpNoDefault(raw)) await retry();
              },
            }),
        };
      }
      const pick = phpNoDefaultPick(raw);
      if (pick) {
        return {
          label: t('runtime.makePhpDefault', { version: pick }),
          onClick: () =>
            void runRef.current({
              key: 'php-default-pick',
              global: true,
              successToast: false,
              run: async () => {
                await envkit.php.setDefault(pick);
                toast.success(t('runtime.phpDefaultNow', { version: pick }));
                await retry();
              },
            }),
        };
      }
      return undefined;
    },
    [t, toast],
  );

  const setBusy = useCallback((key: string, busy: boolean) => {
    setBusyKeys((prev) => {
      const next = new Set(prev);
      if (busy) next.add(key);
      else next.delete(key);
      return next;
    });
  }, []);

  const runAction = useCallback(
    async (opts: RunActionOptions) => {
      const {
        key,
        run,
        label,
        global = false,
        startToast = Boolean(label),
        successToast,
        successMessage,
        errorToast = true,
        portShownOnPage = false,
        rethrow = false,
        detailFeed,
      } = opts;

      if (inFlight.current.has(key)) return undefined;
      inFlight.current.add(key);

      // Default ON: any finished action shows a "done" toast, unless a caller
      // explicitly opts out with successToast: false.
      const showSuccess = successToast !== undefined ? successToast : true;

      setBusy(key, true);
      if (global) setGlobalCount((c) => c + 1);
      // The start toast turns into the outcome in place (one toast per action, not two).
      const progress = startToast && label ? toast.pending(label) : null;
      const stopFeed = progress && detailFeed ? detailFeed((line) => progress.detail(line)) : null;

      try {
        const result = await run();
        if (showSuccess) {
          const msg = successMessage ?? (label ? t('ux.action.completed', { label }) : t('ux.action.done'));
          if (progress) progress.success(msg);
          else toast.success(msg);
        } else {
          progress?.dismiss();
        }
        return result;
      } catch (err) {
        const raw = err instanceof Error ? err.message : String(err);
        const msg = prettifyError(err);
        // Only an error envkitd reported to us gets the "notified" line, and an environment
        // problem (AutoRun, a foreign port holder, permissions, `[diag]` facts) is
        // the user's machine, not a bug we fix — no "notified" line for it either.
        // Judged on the RAW message: prettifyError drops the `[diag]` line.
        // Start on FTP with no user: the Users list opens (its add-user form focused, with a
        // line saying why) instead of a toast pointing there.
        if (isFtpNoUsers(raw)) {
          progress?.dismiss();
          window.location.hash = FTP_USERS_HASH;
          if (rethrow) throw err;
          return undefined;
        }
        // A taken port: the page shows who has it with buttons to fix it, so the toast is one line.
        const held = portConflict(raw);
        const failure = held?.holder
          ? t('serviceDetail.portHeld.held', { app: held.holder, port: held.port })
          : label
            ? `${label}: ${msg}`
            : msg;
        // The retry shows its own outcome; nobody awaits a rethrow from a button.
        const action = guidedAction(raw, () => runRef.current({ ...opts, rethrow: false }));
        const reported = errorWasReported(err) && errorToastIsReported(raw);
        if (held && portShownOnPage) progress?.dismiss();
        else if (errorToast && progress) progress.error(failure, { reported, action });
        else if (errorToast) toast.error(failure, { reported, action });
        else progress?.dismiss();
        // A persistent C++ runtime failure → offer the All-in-One Runtimes installer
        // (the targeted vc_redist self-heal already ran in the engine and didn't fix it).
        // Match on the RAW message — the friendly text drops the technical marker.
        if (envkit.platform === 'win32' && isVcppRuntimeError(raw)) setAioOpen(true);
        if (rethrow) throw err;
        return undefined;
      } finally {
        stopFeed?.();
        inFlight.current.delete(key);
        setBusy(key, false);
        if (global) setGlobalCount((c) => Math.max(0, c - 1));
      }
    },
    [toast, setBusy, t, guidedAction],
  );
  runRef.current = runAction;

  const api = useMemo<ActionApi>(
    () => ({
      runAction,
      isBusy: (key: string) => busyKeys.has(key),
      globalBusy: globalCount > 0,
      anyBusy: busyKeys.size > 0 || globalCount > 0,
    }),
    [runAction, busyKeys, globalCount],
  );

  return (
    <ActionContext.Provider value={api}>
      {children}
      <AioRuntimePrompt open={aioOpen} onClose={() => setAioOpen(false)} />
      <RuntimeInstallProgress />
    </ActionContext.Provider>
  );
}

/**
 * Offered when a service keeps failing on a missing/outdated Microsoft C++ runtime:
 * asks the user before downloading + launching the All-in-One Runtimes installer.
 */
function AioRuntimePrompt({ open, onClose }: { open: boolean; onClose: () => void }) {
  const { t } = useTranslation();
  const toast = useToast();
  const [busy, setBusy] = useState(false);

  const install = async () => {
    setBusy(true);
    const progress = toast.pending(t('runtime.aioDownloading'));
    try {
      await envkit.runtime.installAioRuntimes();
      progress.success(t('runtime.aioLaunched'));
      onClose();
    } catch (err) {
      progress.error(prettifyError(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal open={open} onClose={busy ? () => {} : onClose} title={t('runtime.aioTitle')}>
      <p className="text-sm text-text-secondary">{t('runtime.aioBody')}</p>
      <div className="mt-6 flex flex-wrap justify-end gap-2">
        <Button variant="ghost" onClick={onClose} disabled={busy}>
          {t('runtime.aioNotNow')}
        </Button>
        <Button variant="primary" onClick={() => void install()} busy={busy}>
          {t('runtime.aioInstall')}
        </Button>
      </div>
    </Modal>
  );
}

export function useAction(): ActionApi {
  const ctx = useContext(ActionContext);
  if (!ctx) throw new Error('useAction must be used within ActionProvider');
  return ctx;
}
