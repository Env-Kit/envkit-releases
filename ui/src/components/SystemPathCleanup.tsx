import { useCallback, useEffect, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { envkit } from '@/lib/envkit';
import { useToast } from '@/lib/toast';
import { useSeenFeature } from '@/lib/seen-feature';
import { Modal } from '@/components/ui/Modal';
import { Button, Callout, Checkbox, NewDot } from '@/components/ui/primitives';

/**
 * The classic EnvKit's folders left in the Windows SYSTEM Path (env.machinePath). Windows reads
 * the System Path before the user Path, so an old `services\php\8.5.12` there keeps winning over
 * the default PHP picked in the app. The user removes them once, through the elevated helper (one
 * administrator prompt); the exact lines are always shown first. Never silent, never automatic.
 *
 * New in 1.0.3: NewDot `feat-env-system-path-cleanup`.
 */
export const SYSTEM_PATH_FEATURE_ID = 'feat-env-system-path-cleanup';
const CHECK_EVENT = 'envkit:system-path-check';
/** After a cleanup, with the lines that are left: the list on the Tools page follows the dialog. */
const CLEANED_EVENT = 'envkit:system-path-cleaned';

type Leftover = { entry: string; path: string; exists: boolean };

/** Ask the app-wide dialog to look at the System Path (after a default PHP change or Reapply). */
export function requestSystemPathCheck(): void {
  if (envkit.platform !== 'win32') return;
  window.dispatchEvent(new CustomEvent(CHECK_EVENT));
}

async function loadLeftovers(): Promise<Leftover[]> {
  try {
    const r = await envkit.env.machinePath();
    return r.supported ? r.entries : [];
  } catch {
    return [];
  }
}

/** The list of lines (each one can be left out) and the one-click cleanup. */
export function SystemPathCleanupPanel({
  entries,
  onDone,
  extraActions,
}: {
  entries: Leftover[];
  onDone: (left: Leftover[]) => void;
  extraActions?: ReactNode;
}) {
  const { t } = useTranslation();
  const toast = useToast();
  const { seen, markSeen } = useSeenFeature(SYSTEM_PATH_FEATURE_ID);
  const [picked, setPicked] = useState<Set<string>>(() => new Set(entries.map((e) => e.entry)));
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    setPicked(new Set(entries.map((e) => e.entry)));
  }, [entries]);

  const clean = async () => {
    markSeen();
    const chosen = entries.map((e) => e.entry).filter((e) => picked.has(e));
    if (chosen.length === 0) return;
    setBusy(true);
    try {
      const r = await envkit.env.cleanMachinePath(chosen);
      // None removed: the lines were gone already, and the list now shows what is left.
      if (r.removed.length > 0) toast.success(t('settings.environment.systemPath.cleaned', { n: r.removed.length }));
      onDone(r.entries);
      window.dispatchEvent(new CustomEvent<Leftover[]>(CLEANED_EVENT, { detail: r.entries }));
    } catch (err) {
      toast.error(t('settings.environment.systemPath.failed', { reason: err instanceof Error ? err.message : String(err) }));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Callout
      tone="warning"
      title={
        <span className="inline-flex items-center gap-2">
          {t('settings.environment.systemPath.title')}
          {!seen && <NewDot title={t('nav.newFeature')} />}
        </span>
      }
    >
      <p>{t('settings.environment.systemPath.body')}</p>
      <ul className="mt-2 flex flex-col gap-1.5" aria-label={t('settings.environment.systemPath.listLabel')}>
        {entries.map((e) => (
          <li key={e.entry}>
            <label className="flex min-w-0 items-start gap-2">
              <Checkbox
                className="mt-0.5"
                checked={picked.has(e.entry)}
                disabled={busy}
                onChange={(ev) =>
                  setPicked((prev) => {
                    const next = new Set(prev);
                    if (ev.target.checked) next.add(e.entry);
                    else next.delete(e.entry);
                    return next;
                  })
                }
              />
              <span className="flex min-w-0 flex-col">
                <span dir="ltr" className="font-mono text-xs text-foreground [overflow-wrap:anywhere]">
                  {e.entry}
                </span>
                {!e.exists && (
                  <span className="text-xs text-text-muted">{t('settings.environment.systemPath.missing')}</span>
                )}
              </span>
            </label>
          </li>
        ))}
      </ul>
      <p className="mt-2 text-xs text-text-muted">{t('settings.environment.systemPath.manual')}</p>
      <div className="mt-3 flex flex-wrap items-center gap-2">
        <Button variant="primary" size="sm" busy={busy} disabled={picked.size === 0} onClick={() => void clean()}>
          {t('settings.environment.systemPath.cleanUp')}
        </Button>
        {extraActions}
      </div>
    </Callout>
  );
}

/** Tools → Environment Path: shown while the System Path has old EnvKit lines. */
export function SystemPathCleanupSection() {
  const [entries, setEntries] = useState<Leftover[]>([]);
  useEffect(() => {
    if (envkit.platform !== 'win32') return;
    let cancelled = false;
    void loadLeftovers().then((e) => {
      if (!cancelled) setEntries(e);
    });
    const onCheck = () => void loadLeftovers().then(setEntries);
    // The cleanup's own answer, not a second read: one that failed would look like an empty list.
    const onCleaned = (e: Event) => setEntries((e as CustomEvent<Leftover[]>).detail);
    window.addEventListener(CHECK_EVENT, onCheck);
    window.addEventListener(CLEANED_EVENT, onCleaned);
    return () => {
      cancelled = true;
      window.removeEventListener(CHECK_EVENT, onCheck);
      window.removeEventListener(CLEANED_EVENT, onCleaned);
    };
  }, []);
  if (entries.length === 0) return null;
  return <SystemPathCleanupPanel entries={entries} onDone={setEntries} />;
}

/**
 * App-wide: after a default PHP change or Reapply ({@link requestSystemPathCheck}), opens when
 * the System Path still has old EnvKit lines. "Not now" closes it until the next such change.
 */
export function SystemPathCleanupDialog() {
  const { t } = useTranslation();
  const [entries, setEntries] = useState<Leftover[]>([]);
  const [open, setOpen] = useState(false);

  const check = useCallback(async () => {
    const found = await loadLeftovers();
    setEntries(found);
    if (found.length > 0) setOpen(true);
  }, []);

  useEffect(() => {
    if (envkit.platform !== 'win32') return;
    const onCheck = () => void check();
    window.addEventListener(CHECK_EVENT, onCheck);
    return () => window.removeEventListener(CHECK_EVENT, onCheck);
  }, [check]);

  return (
    <Modal open={open} onClose={() => setOpen(false)} title={t('settings.environment.systemPath.dialogTitle')} className="max-w-xl" guardChanges={false}>
      <SystemPathCleanupPanel
        entries={entries}
        onDone={(left) => {
          setEntries(left);
          if (left.length === 0) setOpen(false);
        }}
        extraActions={
          <Button size="sm" onClick={() => setOpen(false)}>
            {t('settings.environment.systemPath.later')}
          </Button>
        }
      />
    </Modal>
  );
}
