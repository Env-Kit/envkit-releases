import { useConfirm } from '@/lib/use-confirm';
import { useCallback, useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Field, Hint, Input, Panel, StatusDot, Toggle } from '@/components/ui/primitives';
import { Icon } from '@/components/Icon';
import { Dropdown } from '@/components/ui/Dropdown';
import { ActionBar } from '@/components/ui/ActionBar';
import { envkit } from '@/lib/envkit';
import { prettifyError } from '@/lib/pretty-error';
import { openLogById } from '@/lib/logs-helpers';
import { useToast } from '@/lib/toast';
import { useVisibilityPausedInterval } from '@/lib/use-visibility-paused-interval';
import { nextSiteProcessLabel } from '../../../../shared/site-process-labels';
import type { SiteDetail as SiteDetailData } from '@/lib/types';

type ProcessDraft = NonNullable<SiteDetailData['processes']>[number];

function newProcessDraft(existing: ProcessDraft[]): ProcessDraft {
  return {
    id: crypto.randomUUID().slice(0, 8),
    label: nextSiteProcessLabel(existing.map((p) => p.label)),
    enabled: true,
    command: '',
    cwd: '',
    restart: 'always',
  };
}

/** Per-site custom processes: add/edit/remove, start/stop/restart, view logs. */
export function ProcessesSection({
  name,
  detail,
  onSaved,
}: {
  name: string;
  detail: SiteDetailData;
  onSaved: () => Promise<void> | void;
}) {
  const { t } = useTranslation();
  const toast = useToast();
  const [busy, setBusy] = useState(false);
  const [list, setList] = useState<ProcessDraft[]>(
    (detail.processes ?? []).filter((p): p is ProcessDraft =>
      Boolean(p?.id && p?.label && p?.command !== undefined),
    ),
  );
  const [editingId, setEditingId] = useState<string | null>(null);
  const [draft, setDraft] = useState<ProcessDraft | null>(null);
  const [liveStatus, setLiveStatus] = useState(detail.workersStatus);

  useEffect(() => {
    setList(
      (detail.processes ?? []).filter((p): p is ProcessDraft =>
        Boolean(p?.id && p?.label && p?.command !== undefined),
      ),
    );
  }, [detail.processes]);

  useEffect(() => {
    setLiveStatus(detail.workersStatus);
  }, [detail.workersStatus]);

  const poll = useCallback(async () => {
    try {
      setLiveStatus((await envkit.site.workersStatus(name)) as SiteDetailData['workersStatus']);
    } catch {
      // ignore polling errors
    }
  }, [name]);
  useEffect(() => {
    void poll();
  }, [poll]);
  useVisibilityPausedInterval(() => void poll(), 4000);

  const { confirm, dialog: confirmDialog } = useConfirm();
  /** Saves the list; false when the engine refused it (the caller keeps what the user typed). */
  const saveList = async (next: ProcessDraft[]): Promise<boolean> => {
    setBusy(true);
    try {
      const result = (await envkit.sitesActions.setProcesses(name, next)) as {
        detail?: SiteDetailData;
      };
      const saved = (result.detail?.processes ?? []).filter((p): p is ProcessDraft =>
        Boolean(p?.id && p?.label),
      );
      setList(saved.length > 0 ? saved : next);
      await onSaved();
      toast.success(t('siteDetail.processes.saved'));
      return true;
    } catch (e) {
      toast.error(prettifyError(e));
      // The list may be saved even though a process then failed to start or
      // stop. Reload it, so the next add/remove edits what is really saved and
      // doesn't resend an entry that was already removed (#170 item 4).
      try {
        await onSaved();
      } catch {
        // keep the local list
      }
      return false;
    } finally {
      setBusy(false);
    }
  };

  const processStatus = (id: string) => liveStatus?.processes?.find((p) => p.id === id);

  const startEdit = (proc: ProcessDraft) => {
    setEditingId(proc.id);
    setDraft({ ...proc, cwd: proc.cwd ?? '' });
  };

  const startAdd = () => {
    const p = newProcessDraft(list);
    setEditingId(p.id);
    setDraft(p);
  };

  const cancelEdit = () => {
    setEditingId(null);
    setDraft(null);
  };

  const commitDraft = async () => {
    if (!draft) return;
    const command = draft.command.trim();
    if (!command) {
      toast.error(t('siteDetail.processes.commandRequired'), { reported: false });
      return;
    }
    const exists = list.some((p) => p.id === draft.id);
    const payload: ProcessDraft = {
      ...draft,
      command,
      label: draft.label.trim() || nextSiteProcessLabel(list.map((p) => p.label)),
      cwd: draft.cwd?.trim() || undefined,
      restart: draft.restart ?? 'always',
    };
    const next = exists
      ? list.map((p) => (p.id === draft.id ? payload : p))
      : [...list, payload];
    // A refused save keeps the form open with the typed command.
    if (await saveList(next)) cancelEdit();
  };

  const removeProcess = async (id: string) => {
    const proc = list.find((p) => p.id === id);
    const ok = await confirm({
      title: t('siteDetail.processes.removeTitle'),
      message: t('siteDetail.processes.removeBody', { label: proc?.label ?? id }),
      confirmLabel: t('siteDetail.processes.remove'),
      variant: 'danger',
    });
    if (!ok) return;
    await saveList(list.filter((p) => p.id !== id));
    if (editingId === id) cancelEdit();
  };

  const toggleEnabled = async (id: string, enabled: boolean) => {
    await saveList(list.map((p) => (p.id === id ? { ...p, enabled } : p)));
  };

  const restart = async (id: string) => {
    setBusy(true);
    try {
      await envkit.site.restartProcess(name, id);
      await onSaved();
      toast.success(t('siteDetail.processes.restarted'));
    } catch (e) {
      toast.error(prettifyError(e));
    } finally {
      setBusy(false);
    }
  };

  const stop = async (id: string) => {
    setBusy(true);
    try {
      await envkit.site.stopProcess(name, id);
      await onSaved();
      toast.success(t('siteDetail.processes.stoppedToast'));
    } catch (e) {
      toast.error(prettifyError(e));
    } finally {
      setBusy(false);
    }
  };

  const start = async (id: string) => {
    setBusy(true);
    try {
      await envkit.site.startProcess(name, id);
      await onSaved();
      toast.success(t('siteDetail.processes.startedToast'));
    } catch (e) {
      toast.error(prettifyError(e));
    } finally {
      setBusy(false);
    }
  };

  // The Reverb tab's switch already runs it: a process with the same command is a second server.
  const startsReverbAgain = (p: ProcessDraft) => detail.reverb?.enabled === true && p.enabled === true && /artisan\s+reverb:start/.test(p.command);

  const restartOptions = [
    { value: 'always', label: t('siteDetail.processes.restartAlways') },
    { value: 'on-failure', label: t('siteDetail.processes.restartOnFailure') },
    { value: 'never', label: t('siteDetail.processes.restartNever') },
  ];

  const startAddWith = (command: string, label: string) => {
    const p = newProcessDraft(list);
    setEditingId(p.id);
    setDraft({ ...p, command, label });
  };
  // One-click starting points that fit the stack (no artisan on a Node site). Not Reverb: it has
  // its own switch on the Reverb tab.
  const examples =
    detail.framework === 'laravel'
      ? [
          { label: 'Pulse', command: 'php artisan pulse:check' },
          { label: 'Vite', command: 'npm run dev' },
        ]
      : [
          { label: 'Worker', command: 'npm run worker' },
          { label: 'Watcher', command: 'npm run watch' },
          { label: 'Node', command: 'node worker.js' },
        ];

  return (
    <Panel flush>
      {confirmDialog}
      <div className="flex items-center gap-3 p-4">
        <span className="flex size-10 shrink-0 items-center justify-center rounded-xl bg-surface-raised text-text-secondary ring-1 ring-inset ring-border">
          <Icon name="layers" size={18} />
        </span>
        <div className="min-w-0 flex-1">
          <h2 className="text-base font-semibold text-foreground">{t('siteDetail.processes.title')}</h2>
          <p className="mt-0.5 truncate text-xs text-text-muted" title={t('siteDetail.processes.hint')}>
            {t('siteDetail.processes.short')}
          </p>
        </div>
        {(list.length > 0 || editingId) && (
          <Button size="sm" disabled={busy || editingId !== null} onClick={startAdd}>
            <Icon name="plus" size={13} />
            {t('siteDetail.processes.add')}
          </Button>
        )}
      </div>

      {list.length === 0 && editingId === null && (
        <div className="flex flex-col items-center gap-3 border-t border-border/60 px-6 py-8 text-center">
          <p className="text-sm font-medium text-foreground">{t('siteDetail.processes.emptyTitle')}</p>
          <p className="max-w-md text-xs leading-relaxed text-text-muted">{t('siteDetail.processes.emptyBody')}</p>
          <div className="mt-1 flex flex-wrap justify-center gap-2">
            {examples.map((ex) => (
              <button
                key={ex.command}
                type="button"
                onClick={() => startAddWith(ex.command, ex.label)}
                className="inline-flex items-center gap-1.5 rounded-full bg-background/50 px-3 py-1 font-mono text-2xs text-text-secondary ring-1 ring-inset ring-border transition-colors hover:text-foreground hover:ring-primary/50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
              >
                <Icon name="plus" size={11} />
                {ex.command}
              </button>
            ))}
          </div>
          <Button size="sm" variant="primary" className="mt-2" onClick={startAdd}>
            {t('siteDetail.processes.add')}
          </Button>
        </div>
      )}

      {list.length > 0 && (
        <ul className="divide-y divide-border/60 border-t border-border/60">
          {list.map((proc) => {
            if (!proc?.id) return null;
            const st = processStatus(proc.id);
            const running = st?.running === true;
            const enabled = proc.enabled === true;
            return (
              <li key={proc.id} className="flex flex-wrap items-center gap-3 px-4 py-3">
                <StatusDot state={running ? 'running' : enabled ? 'stopped' : 'muted'} />
                <div className="min-w-0 flex-1">
                  <div className="flex min-w-0 items-center gap-2">
                    <span className="truncate text-sm font-medium text-foreground">{proc.label}</span>
                    <span className="shrink-0 text-xs text-text-muted">
                      {running
                        ? t('siteDetail.processes.running')
                        : enabled
                          ? t('siteDetail.processes.stopped')
                          : t('siteDetail.processes.disabled')}
                    </span>
                  </div>
                  <code dir="ltr" className="block truncate font-mono text-xs text-text-muted" title={proc.command}>
                    {proc.command}
                  </code>
                  {startsReverbAgain(proc) && <Hint className="mt-1 text-warning">{t('siteDetail.processes.reverbTwice')}</Hint>}
                </div>
                <Toggle
                  label={t('siteDetail.processes.enable')}
                  checked={enabled}
                  disabled={busy}
                  onChange={(c) => void toggleEnabled(proc.id, c)}
                />
                <ActionBar
                  label={proc.label}
                  align="end"
                  items={[
                    running
                      ? { id: 'stop', label: t('siteDetail.processes.stop'), icon: 'stop', priority: 4, variant: 'ghost', disabled: busy || !enabled, onSelect: () => void stop(proc.id) }
                      : { id: 'start', label: t('siteDetail.processes.start'), icon: 'play', priority: 4, variant: 'ghost', disabled: busy || !enabled, onSelect: () => void start(proc.id) },
                    { id: 'restart', label: t('siteDetail.processes.restart'), icon: 'refresh', priority: 3, variant: 'ghost', disabled: busy || !enabled, onSelect: () => void restart(proc.id) },
                    { id: 'log', label: t('siteDetail.processes.viewLog'), icon: 'log', priority: 2, variant: 'ghost', disabled: busy, onSelect: () => void openLogById(`process:${name}:${proc.id}`, `${proc.label} log`) },
                    { id: 'edit', label: t('siteDetail.processes.edit'), icon: 'edit', priority: 1, variant: 'ghost', disabled: busy, onSelect: () => startEdit(proc) },
                    { id: 'remove', label: t('siteDetail.processes.remove'), icon: 'trash', variant: 'danger', disabled: busy, onSelect: () => void removeProcess(proc.id) },
                  ]}
                />
              </li>
            );
          })}
        </ul>
      )}

      {draft && editingId && (
        <div className="border-t border-border/60 bg-background/20 p-4">
          <div className="grid gap-3 sm:grid-cols-[minmax(0,1fr)_12rem]">
            <Field label={t('siteDetail.processes.command')}>
              <Input dir="ltr"
                className="font-mono"
                placeholder="node worker.js"
                value={draft.command}
                autoFocus
                onChange={(e) => setDraft({ ...draft, command: e.target.value })}
              />
            </Field>
            <Field label={t('siteDetail.processes.label')}>
              <Input value={draft.label} maxLength={40} onChange={(e) => setDraft({ ...draft, label: e.target.value })} />
            </Field>
            <Field label={t('siteDetail.processes.cwd')}>
              <Input dir="ltr" className="font-mono" placeholder="." value={draft.cwd ?? ''} onChange={(e) => setDraft({ ...draft, cwd: e.target.value })} />
            </Field>
            <Field label={t('siteDetail.processes.restartPolicy')}>
              <Dropdown
                ariaLabel={t('siteDetail.processes.restartPolicy')}
                value={draft.restart ?? 'always'}
                options={restartOptions}
                onChange={(v) => setDraft({ ...draft, restart: v as ProcessDraft['restart'] })}
              />
            </Field>
          </div>
          <div className="mt-4 flex flex-wrap items-center gap-3">
            <Toggle
              label={t('siteDetail.processes.enable')}
              checked={draft.enabled === true}
              disabled={busy}
              onChange={(c) => setDraft({ ...draft, enabled: c })}
            />
            <div className="ms-auto flex items-center gap-2">
              <Button size="sm" variant="ghost" disabled={busy} onClick={cancelEdit}>
                {t('common.cancel')}
              </Button>
              <Button size="sm" variant="primary" busy={busy} disabled={busy} onClick={() => void commitDraft()}>
                {t('siteDetail.processes.save')}
              </Button>
            </div>
          </div>
        </div>
      )}
    </Panel>
  );
}
