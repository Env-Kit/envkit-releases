import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Modal } from '@/components/ui/Modal';
import { Button, Checkbox, Empty, Hint, Spinner } from '@/components/ui/primitives';
import { useAction } from '@/lib/action';
import { ltr } from '@/lib/bidi';
import { envkit } from '@/lib/envkit';
import { freedBytes, freeOptions, type FreeOption } from '@/lib/process-monitor-view';
import { formatBytes, relativeFrom } from '@/lib/site-usage';
import { useStore } from '@/lib/store';
import { SLEEP_SUGGEST_DAYS_DEFAULT, clampSleepSuggestDays } from '@shared/site-sleep-rules';
import type { ProcessMonitorReport } from '@shared/process-monitor-types';
import { restartServiceById } from './use-monitor-actions';

/** A stopped process is gone at once, a restarted one needs a moment to be back at its size. */
const SETTLE_MS = 2_000;

const KINDS: { kind: FreeOption['kind']; title: string; hint: string }[] = [
  { kind: 'sleep', title: 'monitor.free.sleep', hint: 'monitor.free.sleepHint' },
  { kind: 'php-unused', title: 'monitor.free.unused', hint: 'monitor.free.unusedHint' },
  { kind: 'dev', title: 'monitor.free.dev', hint: 'monitor.free.devHint' },
  { kind: 'php', title: 'monitor.free.php', hint: 'monitor.free.phpHint' },
];

function release(o: FreeOption): Promise<unknown> {
  switch (o.kind) {
    case 'sleep':
      return envkit.sitesActions.sleep(o.name);
    case 'dev':
      return envkit.site.stopDevServer(o.name);
    case 'php-unused':
      return envkit.service.stop(o.service ?? '');
    case 'php':
      return restartServiceById(o.service ?? '');
  }
}

type Phase = { at: 'choose' } | { at: 'working'; name: string; current: number; total: number } | { at: 'measuring' } | { at: 'done'; freed: number | null };

/**
 * What can really be given back, with what each uses now. Mounted while open: the list is the
 * reading it opened on and doesn't move under the pointer.
 */
export function FreeMemoryDialog({ report, onClose, onMeasured }: { report: ProcessMonitorReport; onClose: () => void; onMeasured: (after: ProcessMonitorReport) => void }) {
  const { t, i18n } = useTranslation();
  const { runAction } = useAction();
  const { status, config, refresh } = useStore();
  const [options] = useState(() =>
    freeOptions(report, status?.sites ?? [], new Date(), clampSleepSuggestDays(config?.general?.sleep_suggest_days) ?? SLEEP_SUGGEST_DAYS_DEFAULT),
  );
  const [chosen, setChosen] = useState<ReadonlySet<string>>(() => new Set(options.filter((o) => o.preselected).map((o) => o.id)));
  const [phase, setPhase] = useState<Phase>({ at: 'choose' });
  const closeRef = useRef<HTMLButtonElement>(null);
  const busy = phase.at === 'working' || phase.at === 'measuring';
  const picked = options.filter((o) => chosen.has(o.id));
  const now = new Date();

  // The button that started it is gone: the answer's Close takes the focus.
  const finished = phase.at === 'done';
  useEffect(() => {
    if (finished) closeRef.current?.focus();
  }, [finished]);

  const toggle = (id: string, on: boolean) =>
    setChosen((prev) => {
      const next = new Set(prev);
      if (on) next.add(id);
      else next.delete(id);
      return next;
    });

  const apply = async () => {
    const targets = [...picked];
    setPhase({ at: 'working', name: targets[0].name, current: 1, total: targets.length });
    const measure = () => envkit.monitor.processes().catch(() => null);
    const before = await measure();
    const done: FreeOption[] = [];
    // One at a time: each failure gets its own message and never stops the rest.
    for (const [i, o] of targets.entries()) {
      setPhase({ at: 'working', name: o.name, current: i + 1, total: targets.length });
      const ok = await runAction({
        key: `monitor-free-${o.id}`,
        successToast: false,
        run: async () => {
          await release(o);
          return true;
        },
      });
      if (ok === true) done.push(o);
    }
    if (done.length === 0) {
      setPhase({ at: 'choose' });
      return;
    }
    setPhase({ at: 'measuring' });
    await new Promise((resolve) => window.setTimeout(resolve, SETTLE_MS));
    const after = await measure();
    setPhase({ at: 'done', freed: before && after ? freedBytes(before, after, done) : null });
    if (after) onMeasured(after);
    void refresh();
  };

  return (
    <Modal open onClose={busy ? () => undefined : onClose} title={t('monitor.free.title')} className="max-w-lg" guardChanges={false}>
      {phase.at === 'done' ? (
        <p role="status" className="py-2 text-sm text-foreground">
          {phase.freed === null ? (
            t('monitor.free.unmeasured')
          ) : phase.freed > 0 ? (
            <span className="text-base font-semibold tabular-nums">{t('monitor.free.freed', { size: ltr(formatBytes(phase.freed)) })}</span>
          ) : (
            t('monitor.free.freedNone')
          )}
        </p>
      ) : options.length === 0 ? (
        <Empty>{t('monitor.free.nothing')}</Empty>
      ) : (
        <>
          <Hint>{t('monitor.free.intro')}</Hint>
          <div className="mt-4 flex max-h-[min(34rem,55vh)] flex-col gap-5 overflow-y-auto pe-1">
            {KINDS.map(({ kind, title, hint }) => {
              const rows = options.filter((o) => o.kind === kind);
              if (rows.length === 0) return null;
              const hintId = `monitor-free-${kind}`;
              return (
                <fieldset key={kind} aria-describedby={hintId} disabled={busy} className="min-w-0">
                  <legend className="text-sm font-medium text-foreground">{t(title)}</legend>
                  <p id={hintId} className="mt-0.5 text-xs text-text-secondary">{t(hint)}</p>
                  <ul className="mt-1.5 flex flex-col">
                    {rows.map((o) => {
                      const when = o.lastVisit ? relativeFrom(o.lastVisit, now, i18n.language || 'en') : null;
                      const size = formatBytes(o.bytes);
                      return (
                        <li key={o.id} className="border-t border-border/60 first:border-t-0">
                          <label className="flex min-h-9 cursor-pointer items-center gap-3 py-1.5">
                            <Checkbox checked={chosen.has(o.id)} onChange={(e) => toggle(o.id, e.target.checked)} />
                            <span className="min-w-0 flex-1">
                              <span className="block truncate text-sm text-foreground">{o.name}</span>
                              {when && <span className="block truncate text-xs text-text-muted">{t('monitor.free.lastVisit', { when })}</span>}
                            </span>
                            <span className="shrink-0 text-sm tabular-nums text-text-secondary">
                              <bdi>{kind === 'php' ? t('monitor.free.upTo', { size: ltr(size) }) : size}</bdi>
                            </span>
                          </label>
                        </li>
                      );
                    })}
                  </ul>
                </fieldset>
              );
            })}
          </div>
        </>
      )}
      <div className="mt-6 flex flex-wrap items-center justify-end gap-2">
        {phase.at !== 'done' && options.length > 0 && (
          <span role="status" className="me-auto inline-flex min-w-0 items-center gap-2 text-xs text-text-secondary">
            {busy && <Spinner />}
            <span className="truncate">
              {phase.at === 'working'
                ? t('monitor.free.working', phase)
                : phase.at === 'measuring'
                  ? t('monitor.free.measuring')
                  : picked.length > 0
                    ? t('monitor.free.selected', { size: ltr(formatBytes(picked.reduce((n, o) => n + o.bytes, 0))) })
                    : ''}
            </span>
          </span>
        )}
        <Button ref={closeRef} variant={phase.at === 'done' ? 'primary' : 'ghost'} onClick={onClose} disabled={busy}>
          {phase.at === 'done' || options.length === 0 ? t('titlebar.close') : t('common.cancel')}
        </Button>
        {phase.at !== 'done' && options.length > 0 && (
          <Button variant="primary" busy={busy} disabled={!busy && picked.length === 0} onClick={() => void apply()}>
            {t('monitor.free.apply')}
          </Button>
        )}
      </div>
    </Modal>
  );
}
