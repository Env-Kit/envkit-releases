/**
 * Files → the transfer queue (envkit-core vfs/transfer.rs, kept in <data>/files/queue.json so it
 * survives a restart): a one-line summary that opens a drawer with every job, its progress and
 * Pause / Resume / Retry / Cancel, plus Pause all / Resume all / Clear finished. Resume and Retry
 * open the job's server again by themselves (the engine signs in); a job that needs the user
 * (a password, a host key) gets Sign in, which shows the server's prompt.
 */
import { useTranslation } from 'react-i18next';
import type { XferJob } from '@shared/files';
import { Icon } from '@/components/Icon';
import { Button, IconButton, ProgressBar } from '@/components/ui/primitives';
import { envkit } from '@/lib/envkit';
import { activeJob, jobStatus, needsSignIn, queueSummary, queueSummaryParts } from '@/lib/files';
import { formatSize } from '@/lib/ssh';
import { useToast } from '@/lib/toast';
import { cn } from '@/lib/utils';

const errText = (e: unknown) => (e instanceof Error ? e.message : e && typeof e === 'object' && 'message' in e ? String((e as { message?: unknown }).message ?? '') : String(e));

export function QueueDrawer({
  jobs,
  open,
  onToggle,
  connName,
  onChanged,
  onContinue,
  onSignIn,
}: {
  jobs: XferJob[];
  open: boolean;
  onToggle: () => void;
  connName: (conn: string) => string;
  onChanged: () => void;
  /** The user pressed Resume or Retry on this job (a sign-in it then needs is asked for). */
  onContinue: (job: XferJob) => void;
  /** Shows the prompt of the job's server (its password, its host key). */
  onSignIn: (job: XferJob) => void;
}) {
  const { t } = useTranslation();
  const toast = useToast();
  const api = envkit.files;
  const sum = queueSummary(jobs);
  if (!api || jobs.length === 0) return null;
  const run = async (f: () => Promise<unknown>) => {
    try {
      await f();
    } catch (e) {
      toast.error(errText(e));
    }
    onChanged();
  };
  const summary = queueSummaryParts(sum)
    .map((p) => t(p.key, { count: p.count }))
    .join(' · ');
  return (
    <section className={cn('fv-queue', open && 'open')} aria-label={t('files.queue.title')}>
      <div className="fv-qbar">
        <button type="button" className="fv-qtoggle" aria-expanded={open} aria-controls="fv-qlist" onClick={onToggle}>
          <Icon name="layers" size={14} />
          <span className="font-medium">{t('files.queue.title')}</span>
          <span className="text-text-secondary">{summary}</span>
          <Icon name="chevronDown" size={12} className={open ? undefined : 'rotate-180'} aria-hidden />
        </button>
        {sum.progress !== null && <ProgressBar percent={sum.progress * 100} className="fv-qprog" />}
        <div className="ms-auto flex items-center gap-1">
          {sum.active > 0 && (
            <Button size="sm" variant="ghost" onClick={() => run(() => api.pauseAll())}>
              <Icon name="pause" size={13} />
              {t('files.queue.pauseAll')}
            </Button>
          )}
          {sum.paused > 0 && (
            <Button size="sm" variant="ghost" onClick={() => run(() => api.resumeAll())}>
              <Icon name="play" size={13} />
              {t('files.queue.resumeAll')}
            </Button>
          )}
          {jobs.some((j) => !activeJob(j) && j.state !== 'paused') && (
            <Button size="sm" variant="ghost" onClick={() => run(() => api.clear())}>
              {t('files.queue.clear')}
            </Button>
          )}
        </div>
      </div>
      {open && (
        <ul id="fv-qlist" className="fv-qlist">
          {jobs.map((j) => {
            const pct = j.size > 0 ? Math.min(100, (j.done / j.size) * 100) : j.state === 'done' ? 100 : 0;
            return (
              <li key={j.id} className={cn('fv-qrow', j.state)}>
                <Icon name={j.dst.conn === 'local' ? 'download' : 'upload'} size={14} className="text-text-muted" aria-hidden />
                <div className="min-w-0 flex-1">
                  <div className="flex items-baseline gap-2">
                    <span className="ssh-trunc text-sm" dir="ltr" title={j.src.path}>
                      {j.name}
                    </span>
                    <span className="ssh-trunc text-xs text-text-muted" title={j.dst.path}>
                      {t('files.queue.to', { name: connName(j.dst.conn) })}
                    </span>
                  </div>
                  {(activeJob(j) || j.state === 'paused') && <ProgressBar percent={pct} className="mt-1" />}
                  {j.state === 'failed' && j.error && <div className="text-xs text-danger">{j.error}</div>}
                </div>
                <span className="fv-qstate text-xs text-text-secondary tabular-nums" dir="ltr">
                  {(() => {
                    const st = jobStatus(j);
                    return st.kind === 'speed' ? `${formatSize(st.speed)}/s` : st.kind === 'reconnecting' ? t('files.queue.reconnecting') : t(`files.queue.state.${j.state}`);
                  })()}
                </span>
                <div className="flex items-center">
                  {activeJob(j) && (
                    <IconButton size="sm" label={t('files.queue.pause')} onClick={() => run(() => api.pause(j.id))}>
                      <Icon name="pause" size={13} />
                    </IconButton>
                  )}
                  {j.state === 'paused' && (
                    <IconButton
                      size="sm"
                      label={t('files.queue.resume')}
                      onClick={() => {
                        onContinue(j);
                        void run(() => api.resume(j.id));
                      }}
                    >
                      <Icon name="play" size={13} />
                    </IconButton>
                  )}
                  {needsSignIn(j) && (
                    <Button size="sm" variant="ghost" onClick={() => onSignIn(j)}>
                      {t('files.queue.signIn')}
                    </Button>
                  )}
                  {(j.state === 'failed' || j.state === 'canceled') && (
                    <IconButton
                      size="sm"
                      label={t('files.queue.retry')}
                      onClick={() => {
                        onContinue(j);
                        void run(() => api.retry(j.id));
                      }}
                    >
                      <Icon name="refresh" size={13} />
                    </IconButton>
                  )}
                  {(activeJob(j) || j.state === 'paused') && (
                    <IconButton size="sm" label={t('files.queue.cancel')} onClick={() => run(() => api.cancel(j.id))}>
                      <Icon name="dismiss" size={13} />
                    </IconButton>
                  )}
                </div>
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}
