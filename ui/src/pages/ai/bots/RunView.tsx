import { useEffect, useRef, useState } from 'react';
import { Panel, Spinner } from '@/components/ui/primitives';
import { useTranslation } from 'react-i18next';
import type { RunRecord, RunStep } from '@shared/ai-ops';
import { Icon } from '@/components/Icon';
import { cn } from '@/lib/utils';

/** The run's stages with live detail lines. */
export function StepList({ run }: { run: RunRecord }) {
  const { t } = useTranslation();
  return (
    <Panel as="ol" className="py-1.5">
      {run.steps.map((s) => (
        <li key={s.id} className="flex items-start gap-3.5 px-4 py-3">
          <StepMark status={s.status} />
          <span className={cn('w-24 shrink-0 text-sm font-semibold', s.status === 'todo' || s.status === 'skipped' ? 'text-text-muted' : 'text-foreground')}>
            {t(`ai.bots.step.${s.id}`)}
          </span>
          <p className={cn('min-w-0 flex-1 break-words text-sm', s.status === 'failed' ? 'text-danger' : 'text-text-secondary')}>
            {s.detail ?? (s.status === 'skipped' ? t('ai.bots.stepSkipped') : s.status === 'todo' ? t('ai.bots.stepWaiting') : '')}
          </p>
          <StepTime step={s} />
        </li>
      ))}
    </Panel>
  );
}

function StepTime({ step }: { step: RunStep }) {
  const [, tick] = useState(0);
  useEffect(() => {
    if (step.status !== 'running') return;
    const id = setInterval(() => {
      if (!document.hidden) tick((n) => n + 1);
    }, 1000);
    return () => clearInterval(id);
  }, [step.status]);
  if (!step.startedAt) return null;
  const end = step.finishedAt ?? Date.now();
  const s = Math.max(0, Math.round((end - step.startedAt) / 1000));
  return <span className="shrink-0 font-mono text-xs text-text-muted">{s >= 60 ? `${Math.floor(s / 60)}m ${s % 60}s` : `${s}s`}</span>;
}

function StepMark({ status }: { status: RunStep['status'] }) {
  if (status === 'done') {
    return (
      <span className="mt-0.5 flex size-5 shrink-0 items-center justify-center rounded-full bg-success/15 text-success">
        <Icon name="check" size={12} />
      </span>
    );
  }
  if (status === 'failed') {
    return (
      <span className="mt-0.5 flex size-5 shrink-0 items-center justify-center rounded-full bg-danger/15 text-danger">
        <Icon name="dismiss" size={11} />
      </span>
    );
  }
  if (status === 'running') {
    return <Spinner className="mt-0.5 size-5 shrink-0 text-primary" />;
  }
  return <span className={cn('mt-0.5 size-5 shrink-0 rounded-full border border-dashed', status === 'skipped' ? 'border-border' : 'border-text-muted/60')} />;
}

/** What the agent (or docker build) is doing, newest at the bottom. */
export function ActivityLog({ run, defaultOpen = true }: { run: RunRecord; defaultOpen?: boolean }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(defaultOpen);
  const boxRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const el = boxRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [run.activity.length, open]);
  if (run.activity.length === 0 && run.status !== 'running') return null;
  return (
    <Panel flush>
      <button
        type="button"
        onClick={() => setOpen((v) => !v)}
        aria-expanded={open}
        className="flex w-full items-center justify-between px-4 py-3 text-sm font-semibold text-foreground"
      >
        {t('ai.bots.activity')}
        <Icon name="chevronDown" size={14} className={cn('text-text-muted transition-transform', !open && '-rotate-90 rtl:rotate-90')} />
      </button>
      {open && (
        <div ref={boxRef} dir="ltr" className="max-h-72 min-h-16 overflow-y-auto border-t border-border bg-background px-4 py-3 font-mono text-xs leading-6 text-text-secondary">
          {run.activity.length === 0 ? (
            <span className="text-text-muted">{t('ai.bots.activityWaiting')}</span>
          ) : (
            run.activity.map((l, i) => (
              <div key={i} className="truncate">
                <span className="inline-block w-14 text-primary">{l.verb}</span>
                {l.text}
              </div>
            ))
          )}
        </div>
      )}
    </Panel>
  );
}
