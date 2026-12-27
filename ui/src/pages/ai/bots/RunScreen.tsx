import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { Finding, RunRecord } from '@shared/ai-ops';
import { Icon, type IconName } from '@/components/Icon';
import { InlineMarkdown } from '@/components/Markdown';
import { OverflowMenu } from '@/components/ui/OverflowMenu';
import { Button, Panel } from '@/components/ui/primitives';
import { envkit } from '@/lib/envkit';
import { useToast } from '@/lib/toast';
import { useConfirm } from '@/lib/use-confirm';
import { cn } from '@/lib/utils';
import { botDef } from './bots';
import { BotAvatar, Chip, errorMessage, runState, type RunState } from './parts';
import { ActivityLog, StepList } from './RunView';
import { useRunDelete } from './useRunDelete';

/** One run: live stages while it works, then the report with the decision. */
export function RunScreen({ run, onBack }: { run: RunRecord; onBack: () => void }) {
  const { t } = useTranslation();
  const toast = useToast();
  const bot = botDef(run.bot);
  const [busy, setBusy] = useState<string | null>(null);
  const { confirm, dialog: confirmDialog } = useConfirm();
  const del = useRunDelete();
  const deleteBlocked = del.blockedReason(run);
  const running = run.status === 'running';
  const canMerge = Boolean(
    run.worktree &&
      !run.resolution &&
      (run.outcome === 'verified' || run.outcome === 'unverified' || (run.bot === 'packer' && run.outcome === 'failed' && run.diff)),
  );

  const act = async (key: string, fn: () => Promise<unknown>, ok?: string) => {
    setBusy(key);
    try {
      await fn();
      if (ok) toast.success(ok);
    } catch (err) {
      toast.error(errorMessage(err), { reported: false });
    } finally {
      setBusy(null);
    }
  };

  const menu = [
    ...(run.worktree && !run.resolution
      ? [
          { id: 'editor', label: t('ai.bots.report.openEditor'), icon: 'code' as IconName, onSelect: () => void act('editor', () => envkit.aiops.openWorktree(run.id)) },
          {
            id: 'discard',
            label: t('ai.bots.report.discard'),
            icon: 'trash' as IconName,
            danger: true,
            // Deletes the bot's worktree with its changes: asked first.
            onSelect: () =>
              void confirm({
                title: t('ux3.aiDiscardTitle'),
                message: t('ux3.aiDiscardBody'),
                confirmLabel: t('ai.bots.report.discard'),
                variant: 'danger',
              }).then((ok) => {
                if (ok) void act('discard', () => envkit.aiops.discard(run.id), t('ai.bots.report.discarded'));
              }),
          },
        ]
      : []),
    {
      id: 'delete',
      label: t('ai.bots.manage.delete'),
      icon: 'trash' as IconName,
      danger: true,
      // A run whose changes still wait in the sandbox: Merge or Discard first (the hint says so).
      disabled: deleteBlocked !== null,
      hint: deleteBlocked ?? undefined,
      newDot: del.seen ? undefined : t('nav.newFeature'),
      onSelect: () => del.remove(run, onBack),
    },
  ];

  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-wrap items-center gap-3">
        <button type="button" onClick={onBack} className="inline-flex items-center gap-1 text-sm text-text-secondary hover:text-foreground">
          <Icon name="chevronLeft" size={14} className="rtl:rotate-180" />
          {t('ai.bots.back')}
        </button>
        <BotAvatar bot={bot} size="sm" />
        <h2 className="text-base font-semibold text-foreground">
          {bot.name} · <span dir="ltr">{run.hostname}</span>
        </h2>
        {run.baseBranch && (
          <Chip className="font-mono">
            <Icon name="gitBranch" size={11} />
            <span dir="ltr">{run.baseBranch}</span>
          </Chip>
        )}
        <div className="ms-auto flex items-center gap-2">
          {running ? (
            <Button size="sm" busy={busy === 'cancel'} onClick={() => void act('cancel', () => envkit.aiops.cancel(run.id))}>
              {t('ai.bots.cancelRun')}
            </Button>
          ) : (
            <>
              {canMerge && (
                <Button
                  size="sm"
                  variant="primary"
                  busy={busy === 'merge'}
                  // Changes the project's own branch: asked first, the branch named.
                  onClick={() =>
                    void confirm({
                      title: t('ux3.aiMergeTitle'),
                      message: t('ux3.aiMergeBody', { branch: run.baseBranch ?? '' }),
                      confirmLabel: run.baseBranch ? t('ai.bots.report.merge', { branch: run.baseBranch }) : t('ai.bots.report.mergeHere'),
                      variant: 'primary',
                    }).then((ok) => {
                      if (ok) void act('merge', () => envkit.aiops.merge(run.id), t('ai.bots.report.merged', { branch: run.baseBranch ?? '' }));
                    })
                  }
                >
                  <Icon name="gitBranch" size={13} />
                  {run.baseBranch ? t('ai.bots.report.merge', { branch: run.baseBranch }) : t('ai.bots.report.mergeHere')}
                </Button>
              )}
              {run.resolution && (
                <Chip className={run.resolution === 'merged' ? 'border-success/40 text-success' : ''}>{t(`ai.bots.report.${run.resolution}`, { branch: run.baseBranch ?? '' })}</Chip>
              )}
              {menu.length > 0 && <OverflowMenu label={t('ai.bots.report.more')} items={menu} />}
            </>
          )}
        </div>
      </div>

      {running ? (
        <>
          <StepList run={run} />
          <ActivityLog run={run} />
          <p className="text-xs text-text-muted">{t('ai.bots.closeHint')}</p>
        </>
      ) : (
        <Report run={run} busy={busy} onAction={(id) => void act(id, () => envkit.aiops.applyAction(run.id, id))} />
      )}
      {confirmDialog}
      {del.dialog}
    </div>
  );
}

const VERDICT_TONE_FILES = 'border-primary/40 bg-primary/5 text-primary';

const VERDICT_TONE: Record<RunState, string> = {
  verified: 'border-success/40 bg-success/5 text-success',
  clean: 'border-success/40 bg-success/5 text-success',
  analyzed: 'border-border bg-surface/40 text-foreground',
  unverified: 'border-warning/40 bg-warning/5 text-warning',
  failed: 'border-danger/40 bg-danger/5 text-danger',
  running: 'border-border bg-surface/40 text-foreground',
  cancelled: 'border-border bg-surface/40 text-text-secondary',
};

const VERDICT_ICON: Record<RunState, IconName> = {
  verified: 'check',
  clean: 'check',
  analyzed: 'search',
  unverified: 'shield',
  failed: 'dismiss',
  running: 'clock',
  cancelled: 'stop',
};

/** Packer finished generating and nobody asked for a Docker test (yet). */
function filesOnly(run: RunRecord): boolean {
  return run.bot === 'packer' && run.outcome === 'unverified' && run.steps.find((s) => s.id === 'verify')?.status === 'skipped' && !run.resolution;
}

function Report({ run, busy, onAction }: { run: RunRecord; busy: string | null; onAction: (id: string) => void }) {
  const { t } = useTranslation();
  const state = runState(run);
  return (
    <>
      <div role="status" className={cn('flex items-start gap-3.5 rounded-xl border px-4 py-3.5', filesOnly(run) ? VERDICT_TONE_FILES : VERDICT_TONE[state])}>
        <span className="mt-0.5 flex size-8 shrink-0 items-center justify-center rounded-full bg-current/10">
          <Icon name={filesOnly(run) ? 'box' : VERDICT_ICON[state]} size={16} />
        </span>
        <div className="min-w-0 flex-1">
          <p className="text-base font-semibold">{t(filesOnly(run) ? 'ai.bots.outcome.filesReady' : `ai.bots.outcome.${state}`)}</p>
          <p className="mt-0.5 break-words text-sm text-text-secondary"><InlineMarkdown text={run.summary ?? run.error ?? ''} /></p>
          {run.error && run.summary && run.error !== run.summary && <p className="mt-1 break-words text-xs text-danger">{run.error}</p>}
        </div>
      </div>

      {run.actions.length > 0 && (
        <div className="flex flex-wrap gap-2">
          {run.actions.map((a) => (
            <Button key={a.id} size="sm" variant={a.kind === 'docker-verify' ? 'ghost' : 'primary'} busy={busy === a.id} onClick={() => onAction(a.id)}>
              <Icon name={a.kind === 'docker-verify' ? 'box' : 'play'} size={12} />
              {a.kind === 'docker-verify' ? t('ai.bots.report.testDocker') : a.label}
            </Button>
          ))}
        </div>
      )}

      <div className={cn('grid items-start gap-4', run.diff ? 'xl:grid-cols-2' : '')}>
        <div className="flex min-w-0 flex-col gap-4">
          {run.findings.length > 0 && <Findings findings={run.findings} />}
          {run.evidence.length > 0 && (
            <Panel className="px-4 py-3">
              <h3 className="text-sm font-semibold text-foreground">{t('ai.bots.report.evidence')}</h3>
              <div className="mt-2.5 flex flex-wrap gap-2">
                {run.evidence.map((e, i) => (
                  <Chip key={i} className={e.ok ? 'border-success/40 text-success' : 'border-warning/40 text-warning'}>
                    <span aria-hidden>{e.ok ? '✓' : '⚠'}</span>
                    {e.label}
                  </Chip>
                ))}
              </div>
            </Panel>
          )}
          <StepList run={run} />
        </div>
        {run.diff && <DiffView diff={run.diff} stat={run.diffStat} />}
      </div>

      <ActivityLog run={run} defaultOpen={false} />
    </>
  );
}

const KIND_CLASS: Record<Finding['kind'], string> = {
  'n+1': 'border-danger/40 text-danger',
  slow: 'border-warning/40 text-warning',
  error: 'border-danger/40 text-danger',
  env: 'border-warning/40 text-warning',
  info: '',
};

function Findings({ findings }: { findings: Finding[] }) {
  const { t } = useTranslation();
  return (
    <Panel flush>
      <h3 className="border-b border-border px-4 py-3 text-sm font-semibold text-foreground">{t('ai.bots.report.findings')}</h3>
      <ul className="divide-y divide-border">
        {findings.map((f, i) => (
          <li key={i} className="flex flex-col gap-1 px-4 py-2.5 text-sm">
            <div className="flex items-center gap-2.5">
              <Chip className={KIND_CLASS[f.kind]}>{t(`ai.bots.kind.${f.kind === 'n+1' ? 'nplus1' : f.kind}`)}</Chip>
              <span dir="ltr" className="min-w-0 flex-1 truncate text-start rtl:text-right font-mono text-foreground">
                {f.target}
              </span>
              {f.before !== undefined && f.after !== undefined && (
                <span dir="ltr" className="shrink-0 font-mono text-xs">
                  <s className="text-text-muted">{f.before}</s>
                  <span className="text-text-muted"> → </span>
                  <span className={cn('font-semibold', f.after < f.before ? 'text-success' : 'text-danger')}>{f.after}</span>
                </span>
              )}
            </div>
            <p className="text-text-secondary">
              <InlineMarkdown text={f.message} />
            </p>
            {f.source && (
              <p dir="ltr" className="truncate text-start rtl:text-right font-mono text-xs text-text-muted">
                {f.source}
              </p>
            )}
            {f.detail && (
              <p dir="ltr" className="line-clamp-2 break-all text-start rtl:text-right font-mono text-xs text-text-muted">
                {f.detail}
              </p>
            )}
          </li>
        ))}
      </ul>
    </Panel>
  );
}

const MAX_DIFF_LINES = 1500;

function DiffView({ diff, stat }: { diff: string; stat?: RunRecord['diffStat'] }) {
  const { t } = useTranslation();
  const lines = diff.split('\n');
  const shown = lines.slice(0, MAX_DIFF_LINES);
  // A report without its totals still shows the files: count them from the diff then.
  const files = stat?.files || lines.filter((l) => l.startsWith('diff --git')).length;
  return (
    <Panel flush className="min-w-0">
      <header className="flex items-center justify-between gap-3 border-b border-border px-4 py-3">
        <h3 className="text-sm font-semibold text-foreground">{t('ai.bots.report.changes', { count: files })}</h3>
        {stat && (
          <span dir="ltr" className="font-mono text-xs text-text-muted">
            +{stat.added} −{stat.removed}
          </span>
        )}
      </header>
      <div dir="ltr" className="max-h-[32rem] overflow-auto py-2 font-mono text-xs leading-5">
        {shown.map((l, i) => {
          if (l.startsWith('diff --git')) {
            const file = l.replace(/^diff --git a\/.+? b\//, '');
            return (
              <div key={i} className="mt-2 px-4 pb-1 pt-1 text-text-secondary first:mt-0">
                {file}
              </div>
            );
          }
          if (/^(index |--- |\+\+\+ |new file|deleted file|similarity|rename )/.test(l)) return null;
          const cls = l.startsWith('+')
            ? 'bg-success/10 text-success'
            : l.startsWith('-')
              ? 'bg-danger/10 text-danger'
              : l.startsWith('@@')
                ? 'text-text-muted'
                : 'text-text-secondary';
          return (
            <div key={i} className={cn('whitespace-pre px-4', cls)}>
              {l || ' '}
            </div>
          );
        })}
        {lines.length > MAX_DIFF_LINES && <div className="px-4 pt-2 text-text-muted">{t('ai.bots.report.diffTruncated')}</div>}
      </div>
    </Panel>
  );
}
