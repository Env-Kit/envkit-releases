import { memo, useCallback, useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Link } from 'react-router-dom';
import { Button, Field, FieldError, IconButton, Input, NewDot, Panel, StatusDot, statusPillClass, Toggle } from '@/components/ui/primitives';
import type { StatusState } from '@/components/ui/primitives';
import { Dropdown } from '@/components/ui/Dropdown';
import { OverflowMenu } from '@/components/ui/OverflowMenu';
import { Icon } from '@/components/Icon';
import { ConfirmModal } from '@/components/ConfirmModal';
import { LoadFailed } from '@/components/ui/LoadFailed';
import { useConfirm } from '@/lib/use-confirm';
import { prettifyError } from '@/lib/pretty-error';
import { useAction } from '@/lib/action';
import { describeCron, relativeTime, upcomingRuns } from '@/lib/cron-describe';
import { useVisibilityPausedInterval } from '@/lib/use-visibility-paused-interval';
import { useSeenFeature } from '@/lib/seen-feature';
import { useStore } from '@/lib/store';
import { useToast } from '@/lib/toast';
import { envkit } from '@/lib/envkit';
import { newestFirstText } from '@shared/log-order';
import { stripAnsi } from '@shared/log-parse';
import { cn } from '@/lib/utils';
import {
  cronSiteKind,
  cronSiteOptions,
  cronTemplatesFor,
  isLaravelSchedulerCommand,
  isNodeCronKind,
  isOverwritingBackup,
  runnableCronScripts,
  scriptForCommand,
  type CronScriptEntry,
  type CronTemplate,
  templateDraft,
  withSnapshotCommand,
} from '@/lib/cron-templates';
import type { CronJobView } from '@shared/ipc';

const PRESETS = [
  { value: '* * * * *', key: 'everyMinute' },
  { value: '*/5 * * * *', key: 'every5' },
  { value: '0 * * * *', key: 'hourly' },
  { value: '0 0 * * *', key: 'daily' },
  { value: '0 0 * * 0', key: 'weekly' },
  { value: '0 0 1 * *', key: 'monthly' },
] as const;

interface Draft {
  id?: string;
  name: string;
  schedule: string;
  command: string;
  cwd: string;
  /** Linked site name; '' = none. */
  site: string;
  enabled: boolean;
}
const emptyDraft = (site = ''): Draft => ({ name: '', schedule: '* * * * *', command: '', cwd: '', site, enabled: true });

const isPaused = (job: CronJobView) => job.enabled && job.siteState !== undefined && job.siteState !== 'active';

/** The schedule in words when a phrase fits, else null (the expression speaks for itself). */
function usePhrase() {
  const { t, i18n } = useTranslation();
  return useCallback(
    (expr: string) => {
      const p = describeCron(expr, i18n.language);
      return p ? t(`cron.describe.${p.key}`, p.params) : null;
    },
    [t, i18n.language],
  );
}

type Tone = 'ok' | 'fail' | 'running' | 'idle' | 'paused' | 'invalid';

function jobTone(job: CronJobView): Tone {
  if (!job.valid) return 'invalid';
  if (!job.enabled || isPaused(job)) return 'paused';
  if (job.lastStatus === 'running') return 'running';
  if (job.lastStatus === 'fail') return 'fail';
  if (job.lastStatus === 'ok') return 'ok';
  return 'idle';
}

const DOT: Record<Tone, { state: StatusState; pulse?: boolean }> = {
  ok: { state: 'running' },
  fail: { state: 'error' },
  invalid: { state: 'error' },
  running: { state: 'starting', pulse: true },
  paused: { state: 'stopped' },
  idle: { state: 'stopped' },
};

/**
 * Scheduled tasks (cron jobs): list, add/edit, enable, run now, logs.
 *
 * Without `site` it is the global Cron page — every job, a summary of what
 * runs next, a site chip on linked jobs and a site picker in the form. With
 * `site` it is the site page's section — only that site's jobs, and new jobs
 * are linked to it.
 */
export function CronJobs({
  site,
  laravel = false,
  onOpenScheduler,
}: {
  site?: string;
  laravel?: boolean;
  /** Site page only: jump to the Laravel site's Scheduler toggle. */
  onOpenScheduler?: () => void;
}) {
  const { t, i18n } = useTranslation();
  const { runAction } = useAction();
  const { status } = useStore();
  const toast = useToast();
  const phrase = usePhrase();
  const scoped = site !== undefined;
  const [jobs, setJobs] = useState<CronJobView[] | null>(null);
  // Why the FIRST load failed (later polls keep the list they have).
  const [loadError, setLoadError] = useState<string | null>(null);
  const { confirm, dialog: confirmDialog } = useConfirm();
  // The form as it was opened: a draft that differs holds typed text worth asking about.
  const [draftBase, setDraftBase] = useState('');
  const [draft, setDraft] = useState<Draft>(emptyDraft(site));
  const [showForm, setShowForm] = useState(false);
  const [customSchedule, setCustomSchedule] = useState(false);
  const [logFor, setLogFor] = useState<string | null>(null);
  const [logText, setLogText] = useState('');
  const [deleteTarget, setDeleteTarget] = useState<CronJobView | null>(null);
  /** package.json scripts of the site the form links to (Node sites only). */
  const [scripts, setScripts] = useState<{ site: string; runner: string; list: CronScriptEntry[] } | null>(null);

  const siteKindOf = useCallback(
    (name: string) => {
      const found = name ? status?.sites.find((s) => s.name === name) : undefined;
      if (found) return cronSiteKind(found);
      // Before the status snapshot arrives, the site page still knows it's Laravel.
      return name && name === site && laravel ? 'laravel' : null;
    },
    [status?.sites, site, laravel],
  );
  const pageKind = scoped ? (siteKindOf(site ?? '') ?? 'other') : null;
  const draftKind = siteKindOf(draft.site);
  const templates = cronTemplatesFor(pageKind);

  // Load the linked Node site's scripts for the template card and the form picker.
  const scriptsSite = showForm ? (isNodeCronKind(draftKind) ? draft.site : '') : isNodeCronKind(pageKind) ? (site ?? '') : '';
  useEffect(() => {
    if (!scriptsSite) return;
    let live = true;
    envkit.site
      .scripts(scriptsSite)
      .then((info) => live && setScripts({ site: scriptsSite, runner: info.runner, list: info.valid ? info.scripts : [] }))
      .catch(() => live && setScripts({ site: scriptsSite, runner: 'npm', list: [] }));
    return () => {
      live = false;
    };
  }, [scriptsSite]);
  const siteScripts = scripts && scripts.site === scriptsSite ? runnableCronScripts(scripts.list) : [];

  const isPreset = (expr: string) => PRESETS.some((p) => p.value === expr);

  const load = useCallback(async () => {
    try {
      const all = await envkit.cron.list();
      setJobs(scoped ? all.filter((j) => j.site === site) : all);
      setLoadError(null);
    } catch (err) {
      // A later poll failing is transient (the list stays); the first one says why nothing shows.
      setLoadError(prettifyError(err));
    }
  }, [scoped, site]);

  useEffect(() => {
    void load();
  }, [load]);
  useVisibilityPausedInterval(() => void load(), 5000);

  const refreshLog = useCallback(async (id: string) => {
    try {
      setLogText((await envkit.cron.tailLog(id, 300)) || '');
    } catch {
      setLogText('');
    }
  }, []);

  /** The command a template card shows and prefills (scripts come from package.json). */
  const templateCommand = (tpl: CronTemplate) =>
    tpl.key === 'packageScript' ? (siteScripts[0]?.runCommand ?? `${scripts?.runner ?? 'npm'} run …`) : tpl.command;

  const snapshotNew = useSeenFeature('feat-cron-snapshot-template');

  const openForm = async (job?: CronJobView, template?: CronTemplate) => {
    // An open form with changes is not thrown away without asking.
    if (showForm && JSON.stringify(draft) !== draftBase) {
      const ok = await confirm({
        title: t('ux3.discardTitle'),
        message: t('ux3.discardBody'),
        confirmLabel: t('ux3.discard'),
        variant: 'danger',
      });
      if (!ok) return;
    }
    if (template?.key === 'backup') snapshotNew.markSeen();
    const next: Draft = job
      ? { id: job.id, name: job.name, schedule: job.schedule, command: job.command, cwd: job.cwd ?? '', site: job.site ?? '', enabled: job.enabled }
      : template
        ? {
            ...emptyDraft(site),
            name: t(`cron.template.${template.key}`),
            ...templateDraft(template, site ?? '', siteScripts[0]?.runCommand),
          }
        : emptyDraft(site);
    setDraft(next);
    setDraftBase(JSON.stringify(next));
    setCustomSchedule(!isPreset(next.schedule));
    setShowForm(true);
  };

  const save = () =>
    runAction({
      key: 'cron-save',
      successToast: false,
      run: async () => {
        await envkit.cron.save({
          id: draft.id,
          name: draft.name.trim(),
          schedule: draft.schedule.trim(),
          command: draft.command.trim(),
          cwd: draft.cwd.trim() || undefined,
          site: draft.site || null,
          enabled: draft.enabled,
        });
        setShowForm(false);
        setDraft(emptyDraft(site));
        await load();
        // A snapshot job made on a site's page is of every site, so it is not in this list.
        toast.success(t(scoped && !draft.site ? 'databases.scheduled.onCronPage' : 'cron.saved'));
      },
    });

  /** The old backup template's job, with the command that keeps copies. */
  const takeSnapshotCommand = (job: CronJobView) =>
    void runAction({
      key: `cron-snapshot-${job.id}`,
      successToast: false,
      run: async () => {
        await envkit.cron.save(withSnapshotCommand({ id: job.id, name: job.name, schedule: job.schedule, command: job.command, cwd: job.cwd, site: job.site, enabled: job.enabled }));
        await load();
        toast.success(t(scoped ? 'databases.scheduled.onCronPage' : 'cron.saved'));
      },
    });

  const list = jobs ?? [];
  const active = list.filter((j) => j.enabled && j.valid && !isPaused(j));
  const next = useMemo(
    () =>
      active
        .filter((j) => j.nextRunAt)
        .sort((a, b) => new Date(a.nextRunAt!).getTime() - new Date(b.nextRunAt!).getTime())[0],
    [active],
  );

  const siteOptions = () => {
    const known = cronSiteOptions(status?.sites ?? [], draft.site);
    if (draft.site && !known.some((o) => o.value === draft.site)) {
      known.push({ value: draft.site, label: draft.site, hint: t('cron.paused.missing') });
    }
    return [{ value: '', label: t('cron.noSite'), hint: '' }, ...known];
  };

  const runs = upcomingRuns(draft.schedule, 3);
  const draftPhrase = phrase(draft.schedule);
  const draftValid = runs.length > 0;

  return (
    <Panel flush className="flex flex-col">
      {/* Header: what this is, and what runs next */}
      <div className="flex flex-wrap items-center gap-3 px-5 py-4">
        <span className="flex size-10 shrink-0 items-center justify-center rounded-[11px] bg-surface-raised/60 ring-1 ring-inset ring-border">
          <Icon name="clock" size={18} className="text-primary" aria-hidden />
        </span>
        <div className="flex min-w-0 flex-1 flex-col">
          <h2 className="text-base font-semibold text-foreground">{scoped ? t('cron.siteTitle') : t('cron.title')}</h2>
          <p className="line-clamp-2 text-xs text-text-muted">
            {list.length === 0
              ? scoped
                ? t('cron.siteIntro')
                : t('cron.introShort')
              : t('cron.summary', { total: list.length, active: active.length })}
            {next && (
              <>
                {' · '}
                <span className="text-text-secondary">{t('cron.nextUp', { name: next.name, when: relativeTime(next.nextRunAt, i18n.language) })}</span>
              </>
            )}
          </p>
        </div>
        {/* One primary action at a time: while the form is open that is its Save. */}
        <Button variant={showForm ? 'ghost' : 'primary'} size="sm" onClick={() => void openForm()}>
          <Icon name="plus" size={14} />
          {t('cron.newJob')}
        </Button>
      </div>
      {scoped && pageKind === 'laravel' && (
        <p className="-mt-2 flex flex-wrap items-center gap-x-2 px-5 pb-3 text-xs text-text-muted">
          <span>{t('cron.siteLaravelHint')}</span>
          {onOpenScheduler && (
            <Button variant="link" size="sm" className="font-medium" onClick={onOpenScheduler}>
              {t('cron.openScheduler')}
            </Button>
          )}
        </p>
      )}
      {scoped && pageKind === 'nestjs' && !showForm && <p className="-mt-2 px-5 pb-3 text-xs text-text-muted">{t('cron.nestScheduleHint')}</p>}

      {showForm && (
        <div className="border-t border-border/60 bg-background/30 px-5 py-4">
          <div className="grid gap-5 lg:grid-cols-[minmax(0,1fr)_17rem]">
            <div className="flex flex-col gap-3">
              <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                <Field label={t('cron.name')}>
                  <Input value={draft.name} onChange={(e) => setDraft({ ...draft, name: e.target.value })} placeholder={t('cron.namePlaceholder')} autoComplete="off" />
                </Field>
                <Field label={t('cron.schedule')}>
                  <div className="flex flex-col gap-2">
                    <Dropdown
                      value={customSchedule ? 'custom' : draft.schedule}
                      ariaLabel={t('cron.schedule')}
                      className="w-full"
                      options={[
                        ...PRESETS.map((p) => ({ value: p.value, label: t(`cron.preset.${p.key}`), hint: p.value })),
                        { value: 'custom', label: t('cron.custom'), hint: t('ux3.cronFields') },
                      ]}
                      onChange={(v) => {
                        if (v === 'custom') setCustomSchedule(true);
                        else {
                          setCustomSchedule(false);
                          setDraft({ ...draft, schedule: v });
                        }
                      }}
                    />
                    {customSchedule && (
                      <Input
                        value={draft.schedule}
                        onChange={(e) => setDraft({ ...draft, schedule: e.target.value })}
                        placeholder="* * * * *"
                        className="font-mono"
                        dir="ltr"
                        autoComplete="off"
                        aria-invalid={!draftValid}
                      />
                    )}
                  </div>
                </Field>
              </div>
              {isNodeCronKind(draftKind) && (
                <Field label={t('cron.packageScript')}>
                  <div className="flex flex-col gap-1">
                    {siteScripts.length > 0 ? (
                      <Dropdown
                        value={scriptForCommand(siteScripts, draft.command)}
                        ariaLabel={t('cron.packageScript')}
                        placeholder={t('cron.packageScriptPick')}
                        className="w-full"
                        options={siteScripts.map((s) => ({ value: s.name, label: s.name, hint: s.command }))}
                        onChange={(v) => {
                          const picked = siteScripts.find((s) => s.name === v);
                          if (picked) setDraft({ ...draft, command: picked.runCommand, name: draft.name.trim() ? draft.name : v });
                        }}
                      />
                    ) : (
                      <p className="text-xs text-text-muted">{t('cron.packageScriptNone')}</p>
                    )}
                    <p className="text-xs text-text-muted">{t('cron.packageScriptHint', { runner: scripts?.runner ?? 'npm' })}</p>
                  </div>
                </Field>
              )}
              {draftKind === 'nestjs' && (
                <p className="rounded-lg bg-surface/60 px-3 py-2 text-xs text-text-secondary ring-1 ring-inset ring-border">{t('cron.nestScheduleHint')}</p>
              )}
              {draftKind === 'laravel' && isLaravelSchedulerCommand(draft.command) && (
                <p role="status" className="rounded-lg bg-warning/10 px-3 py-2 text-xs text-text-secondary ring-1 ring-inset ring-warning/25">
                  {t('cron.laravelSchedulerDuplicate')}
                </p>
              )}
              <Field label={t('cron.command')}>
                <Input
                  value={draft.command}
                  onChange={(e) => setDraft({ ...draft, command: e.target.value })}
                  placeholder="php artisan schedule:run"
                  className="font-mono"
                  dir="ltr"
                  autoComplete="off"
                />
              </Field>
              <div className={scoped ? '' : 'grid grid-cols-1 gap-3 sm:grid-cols-2'}>
                {!scoped && (
                  <Field label={t('cron.site')}>
                    <div className="flex flex-col gap-1">
                      <Dropdown value={draft.site} ariaLabel={t('cron.site')} className="w-full" options={siteOptions()} onChange={(v) => setDraft({ ...draft, site: v })} />
                      <p className="text-xs text-text-muted">{t('cron.siteHint')}</p>
                    </div>
                  </Field>
                )}
                <Field group label={t('cron.cwd')}>
                  <div className="flex gap-2">
                    <Input
                      aria-label={t('cron.cwd')}
                      value={draft.cwd}
                      onChange={(e) => setDraft({ ...draft, cwd: e.target.value })}
                      placeholder={draft.site ? t('cron.cwdSitePlaceholder') : t('cron.cwdPlaceholder')}
                      className="min-w-0 flex-1 font-mono"
                      autoComplete="off"
                    />
                    <IconButton
                      label={t('cron.browse')}
                      onClick={() => void envkit.dialog.pickDirectory(draft.cwd || undefined).then((dir) => dir && setDraft({ ...draft, cwd: dir }))}
                    >
                      <Icon name="folder" size={14} />
                    </IconButton>
                  </div>
                </Field>
              </div>
            </div>

            {/* Live preview of the schedule */}
            <div className="flex flex-col gap-3 rounded-lg bg-surface/60 p-4 ring-1 ring-inset ring-border">
              <span className="text-xs font-medium text-text-muted">{t('cron.preview')}</span>
              {draftValid ? (
                <>
                  <p className="text-sm font-semibold text-foreground">{draftPhrase ?? <span dir="ltr" className="font-mono">{draft.schedule}</span>}</p>
                  <ol className="flex flex-col gap-1.5">
                    {runs.map((d) => (
                      <li key={d.getTime()} className="flex items-center justify-between gap-2 text-xs">
                        <span className="text-text-secondary">{d.toLocaleString(i18n.language, { weekday: 'short', day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' })}</span>
                        <span className="tabular-nums text-text-muted">{relativeTime(d, i18n.language)}</span>
                      </li>
                    ))}
                  </ol>
                </>
              ) : (
                <FieldError className="text-sm">{t('cron.invalidLong')}</FieldError>
              )}
            </div>
          </div>
          <div className="mt-4 flex items-center justify-between gap-3">
            <Toggle label={t('cron.enabled')} checked={draft.enabled} onChange={(v) => setDraft({ ...draft, enabled: v })} />
            <div className="flex gap-2">
              <Button size="sm" onClick={() => setShowForm(false)}>
                {t('cron.cancel')}
              </Button>
              <Button size="sm" variant="primary" disabled={!draft.name.trim() || !draft.command.trim() || !draftValid} onClick={save}>
                {t('cron.save')}
              </Button>
            </div>
          </div>
        </div>
      )}

      {jobs === null && loadError ? (
        <div className="border-t border-border/60 px-5 py-6">
          <LoadFailed error={loadError} onRetry={() => void load()} />
        </div>
      ) : jobs !== null && list.length === 0 && !showForm ? (
        <div className="border-t border-border/60 px-5 py-6">
          <p className="mb-3 text-sm text-text-secondary">{scoped ? t('cron.siteNone') : t('cron.startWith')}</p>
          <div className="grid gap-2 sm:grid-cols-3">
            {/* Only the templates that fit this site (artisan for Laravel, scripts for Node). */}
            {templates.map((tpl) => (
              <button
                key={tpl.key}
                type="button"
                onClick={() => void openForm(undefined, tpl)}
                className="flex flex-col gap-1 rounded-lg bg-background/40 p-3 text-start ring-1 ring-inset ring-border transition-colors hover:bg-surface hover:ring-primary/40 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
              >
                <span className="flex items-center gap-1.5 text-sm font-medium text-foreground">
                  {t(`cron.template.${tpl.key}`)}
                  {tpl.key === 'backup' && !snapshotNew.seen && <NewDot title={t('nav.newFeature')} />}
                </span>
                <span className="text-xs text-text-muted">{phrase(tpl.schedule)}</span>
                <code dir="ltr" className="truncate text-start font-mono text-2xs text-text-secondary" title={templateCommand(tpl)}>{templateCommand(tpl)}</code>
                {tpl.key === 'nestCommand' && <span className="text-2xs leading-4 text-text-muted">{t('cron.nestCommandHint')}</span>}
                {tpl.key === 'backup' && <span className="text-2xs leading-4 text-text-muted">{t('databases.scheduled.hint')}</span>}
              </button>
            ))}
          </div>
        </div>
      ) : (
        list.length > 0 && (
          <ul className="flex flex-col divide-y divide-border/60 border-t border-border/60">
            {list.map((job) => (
              <JobRow
                key={job.id}
                job={job}
                scoped={scoped}
                logOpen={logFor === job.id}
                logText={logText}
                onEdit={() => void openForm(job)}
                onUseSnapshot={() => takeSnapshotCommand(job)}
                onToggle={(v) =>
                  void runAction({
                    key: `cron-toggle-${job.id}`,
                    successToast: false,
                    run: async () => {
                      await envkit.cron.setEnabled(job.id, v);
                      await load();
                    },
                  })
                }
                onRun={() =>
                  void runAction({
                    key: `cron-run-${job.id}`,
                    label: t('cron.running'),
                    successToast: false,
                    run: async () => {
                      await envkit.cron.run(job.id);
                      await load();
                      if (logFor === job.id) await refreshLog(job.id);
                    },
                  })
                }
                onLogs={() => {
                  if (logFor === job.id) setLogFor(null);
                  else {
                    setLogFor(job.id);
                    void refreshLog(job.id);
                  }
                }}
                onRefreshLog={() => void refreshLog(job.id)}
                onClearLog={async () => {
                  // Cannot be undone: asked first, like Clear in Logs; a failure is a toast.
                  const ok = await confirm({
                    title: t('ux3.cronClearTitle'),
                    message: t('ux3.cronClearBody', { name: job.name }),
                    confirmLabel: t('cron.clearLog'),
                    variant: 'danger',
                  });
                  if (!ok) return;
                  void runAction({
                    key: `cron-clear-${job.id}`,
                    successToast: false,
                    run: async () => {
                      await envkit.cron.clearLog(job.id);
                      await refreshLog(job.id);
                    },
                  });
                }}
                onDelete={() => setDeleteTarget(job)}
              />
            ))}
          </ul>
        )
      )}
      <ConfirmModal
        open={deleteTarget !== null}
        onClose={() => setDeleteTarget(null)}
        onConfirm={() => {
          if (!deleteTarget) return;
          const id = deleteTarget.id;
          void runAction({
            key: `cron-del-${id}`,
            successToast: false,
            run: async () => {
              await envkit.cron.remove(id);
              if (logFor === id) setLogFor(null);
              await load();
            },
          });
        }}
        title={t('confirm2.cronDeleteTitle')}
        message={t('cron.deleteConfirm', { name: deleteTarget?.name ?? '' })}
        confirmLabel={t('cron.delete')}
      />
      {confirmDialog}
    </Panel>
  );
}

const JobRow = memo(function JobRow({
  job,
  scoped,
  logOpen,
  logText,
  onEdit,
  onUseSnapshot,
  onToggle,
  onRun,
  onLogs,
  onRefreshLog,
  onClearLog,
  onDelete,
}: {
  job: CronJobView;
  scoped: boolean;
  logOpen: boolean;
  logText: string;
  onEdit: () => void;
  onUseSnapshot: () => void;
  onToggle: (v: boolean) => void;
  onRun: () => void;
  onLogs: () => void;
  onRefreshLog: () => void;
  onClearLog: () => void;
  onDelete: () => void;
}) {
  const { t, i18n } = useTranslation();
  const phrase = usePhrase();
  const tone = jobTone(job);
  const words = phrase(job.schedule);
  const statusLabel =
    tone === 'invalid'
      ? t('cron.invalid')
      : isPaused(job)
        ? t(`cron.paused.${job.siteState}`)
        : !job.enabled
          ? t('cron.off')
          : job.lastStatus === 'running'
            ? t('cron.running')
            : job.lastStatus === 'ok'
              ? t('cron.ok')
              : job.lastStatus === 'fail'
                ? t('cron.failed', { code: job.lastExitCode ?? '?' })
                : job.lastStatus === 'skipped'
                  ? t('cron.skipped')
                  : t('cron.never');

  return (
    <li className={cn('flex flex-col', !job.enabled && 'opacity-70')}>
      <div className="@container grid items-center gap-x-5 gap-y-2 px-5 py-3.5 lg:grid-cols-[minmax(0,1fr)_11rem_13rem_auto]">
        <div className="flex min-w-0 items-start gap-3">
          <StatusDot state={DOT[tone].state} pulse={DOT[tone].pulse} className="mt-1.5" />
          <div className="flex min-w-0 flex-col gap-1">
            <div className="flex min-w-0 items-center gap-2">
              <span className="truncate text-sm font-semibold text-foreground">{job.name}</span>
              {!scoped && job.site && (
                job.siteState === 'missing' ? (
                  <span className="shrink-0 rounded-md bg-surface-raised/60 px-1.5 py-0.5 font-mono text-2xs text-text-muted"><bdi>{job.site}</bdi></span>
                ) : (
                  <Link
                    to={`/sites/${encodeURIComponent(job.site)}`}
                    className="shrink-0 rounded-md bg-surface-raised/60 px-1.5 py-0.5 font-mono text-2xs text-text-secondary transition-colors hover:text-foreground"
                    title={t('cron.site')}
                  >
                    <bdi>{job.site}</bdi>
                  </Link>
                )
              )}
            </div>
            <code dir="ltr" className="truncate text-start font-mono text-xs text-text-muted" title={job.command}>
              {job.command}
            </code>
            {isOverwritingBackup(job.command) && (
              <p className="flex flex-wrap items-center gap-x-2 text-xs text-text-secondary">
                <span>{t('databases.scheduled.overwrites')}</span>
                <Button variant="link" size="sm" className="font-medium" onClick={onUseSnapshot}>
                  {t('databases.scheduled.useNew')}
                </Button>
                <span className="basis-full text-text-muted">{t('databases.scheduled.useNewNote')}</span>
              </p>
            )}
          </div>
        </div>

        <div className="flex min-w-0 flex-col gap-0.5 ps-5 lg:ps-0">
          <span className="truncate text-sm text-text-secondary">{words ?? t('cron.customSchedule')}</span>
          <span dir="ltr" className="text-start font-mono text-2xs text-text-muted">{job.schedule}</span>
        </div>

        <div className="flex min-w-0 flex-col gap-1 ps-5 lg:ps-0">
          <span className="truncate text-xs text-text-secondary" title={job.nextRunAt ? new Date(job.nextRunAt).toLocaleString(i18n.language) : undefined}>
            {job.nextRunAt && tone !== 'paused' && tone !== 'invalid' ? t('cron.nextIn', { when: relativeTime(job.nextRunAt, i18n.language) }) : '—'}
          </span>
          <span className="flex min-w-0 flex-wrap items-center gap-x-1.5 gap-y-1">
            <span title={statusLabel} className={cn(statusPillClass(DOT[tone].state), 'block max-w-full truncate px-2 py-0.5 text-2xs')}>{statusLabel}</span>
            {job.lastRunAt && (
              <span className="shrink-0 text-2xs text-text-muted" title={new Date(job.lastRunAt).toLocaleString(i18n.language)}>
                {relativeTime(job.lastRunAt, i18n.language)}
              </span>
            )}
          </span>
        </div>

        <div className="flex shrink-0 items-center justify-end gap-1 ps-5 lg:ps-0">
          {/* Each control carries the job's name, so a screen reader can tell the rows apart. */}
          <Toggle label={<span className="sr-only">{`${t('cron.enabled')}: ${job.name}`}</span>} checked={job.enabled} onChange={onToggle} />
          <IconButton size="sm" tone="primary" label={`${t('cron.runNow')}: ${job.name}`} onClick={onRun} disabled={job.lastStatus === 'running'}>
            <Icon name="play" size={14} />
          </IconButton>
          <IconButton size="sm" label={`${t('cron.logs')}: ${job.name}`} aria-expanded={logOpen} onClick={onLogs} className={cn(logOpen && 'text-primary')}>
            <Icon name="log" size={14} />
          </IconButton>
          <OverflowMenu
            size="sm"
            label={t('cron.more', { name: job.name })}
            items={[
              { id: 'edit', label: t('cron.edit'), icon: 'edit', onSelect: onEdit },
              { id: 'delete', label: t('cron.delete'), icon: 'trash', danger: true, onSelect: onDelete },
            ]}
          />
        </div>
      </div>

      {logOpen && (
        <div className="mx-5 mb-4 overflow-hidden rounded-lg ring-1 ring-inset ring-border">
          <div className="flex items-center justify-between gap-2 border-b border-border/60 bg-surface/60 px-3 py-1.5">
            <span className="text-xs font-medium text-text-secondary">{t('cron.output')}</span>
            <span className="flex items-center gap-1">
              <IconButton size="sm" className="size-7" label={t('cron.refresh')} onClick={onRefreshLog}>
                <Icon name="refresh" size={13} />
              </IconButton>
              <IconButton size="sm" className="size-7" label={t('cron.clearLog')} onClick={onClearLog}>
                <Icon name="clear" size={13} />
              </IconButton>
              <IconButton size="sm" className="size-7" label={t('cron.close')} onClick={onLogs}>
                <Icon name="dismiss" size={13} />
              </IconButton>
            </span>
          </div>
          <pre dir="ltr" className="max-h-64 overflow-auto whitespace-pre-wrap bg-background p-3 font-mono text-xs leading-5 text-text-secondary">
            {logText ? newestFirstText(stripAnsi(logText)) : t('cron.noLogs')}
          </pre>
        </div>
      )}
    </li>
  );
});
