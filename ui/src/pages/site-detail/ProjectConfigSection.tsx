import { useCallback, useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Badge, Button, Hint, NewDot, Section, type BadgeTone } from '@/components/ui/primitives';
import { ConfirmModal } from '@/components/ConfirmModal';
import { Modal } from '@/components/ui/Modal';
import { Icon } from '@/components/Icon';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { useSeenAfterVisit } from '@/lib/seen-feature';
import { useToast } from '@/lib/toast';
import type { ProjectConfigPlan, ProjectConfigPlanItem, ProjectConfigTaskInfo } from '../../../../shared/ipc';
import { ProjectTaskModal } from './ProjectTaskModal';

const STATE_BADGE: Record<ProjectConfigPlanItem['state'], BadgeTone> = {
  same: 'primary',
  change: 'accent',
  blocked: 'warning',
  differs: 'neutral',
  remove: 'danger',
  adopt: 'neutral',
};

/** Kinds whose "current" is a thing that may simply not exist yet. */
const ENTITY_KINDS = new Set<ProjectConfigPlanItem['kind']>(['database', 'queue_worker', 'process']);
/** Kinds whose row title carries the item's name (the part of the key after the kind). */
const NAMED_KINDS = new Set<ProjectConfigPlanItem['kind']>([...ENTITY_KINDS, 'service', 'php_extension', 'php_ini', 'alias']);
/** Changes that reach other sites (php.ini / ext/ of a PHP version they share). */
const isShared = (item: ProjectConfigPlanItem) => item.state === 'change' && Boolean(item.sharedWith?.length);
/** A domain/aliases change adding a real internet name (shop.com): applied only on its own button. */
const isPublic = (item: ProjectConfigPlanItem) => item.state === 'change' && Boolean(item.publicNames?.length);
/** A process the file would start (#265): its own button and a confirm with the exact command. */
const startsCommand = (item: ProjectConfigPlanItem) => item.state === 'change' && Boolean(item.command);

/** A service this machine does not have: a download every site shares, so on its own button. */
const installsService = (item: ProjectConfigPlanItem) => item.state === 'change' && Boolean(item.install);

/**
 * What confirms a process command (#265): the engine's `confirm` text, which covers the command,
 * its folder and its variables, so a changed env or cwd needs a new confirm. Falls back to the
 * same shape for an engine that sends only the fields.
 */
export function commandConfirmText(item: ProjectConfigPlanItem | null | undefined): string | null {
  if (!item?.command) return null;
  if (item.confirm) return item.confirm;
  const lines = [item.command];
  if (item.cwd) lines.push(`cwd: ${item.cwd}`);
  for (const k of Object.keys(item.env ?? {}).sort()) lines.push(`env: ${k}=${item.env![k]}`);
  return lines.join('\n');
}

/** "database:mysql:shop" -> "shop", "php_ini:date.timezone" -> "date.timezone". */
function itemName(item: ProjectConfigPlanItem): string {
  return item.kind === 'php_ini' || item.kind === 'php_extension'
    ? item.key.slice(item.key.indexOf(':') + 1)
    : item.key.slice(item.key.lastIndexOf(':') + 1);
}

/**
 * The project's committed envkit.json on the site page: what it asks for vs
 * the current setup, one explicit Apply, and Export of the current setup.
 * Loads once per site (and after each action) — no polling.
 */
export function ProjectConfigSection({
  name,
  onApplied,
}: {
  name: string;
  onApplied: () => Promise<void>;
}) {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const toast = useToast();
  const [plan, setPlan] = useState<ProjectConfigPlan | null>(null);
  const [busy, setBusy] = useState(false);
  const [confirmOverwrite, setConfirmOverwrite] = useState(false);
  /** The process item whose command confirm is open (nothing starts before the user agrees). */
  const [confirmCommand, setConfirmCommand] = useState<ProjectConfigPlanItem | null>(null);
  /** The task whose Run dialog is open (it shows the commands before anything runs). */
  const [runTask, setRunTask] = useState<ProjectConfigTaskInfo | null>(null);
  /** hooks.post-setup tasks the last Apply suggested — shown, never run on their own. */
  const [suggested, setSuggested] = useState<string[]>([]);

  /** The step of a service install in progress. */
  const [progress, setProgress] = useState('');

  useEffect(
    () => envkit.projectConfig.onApplyProgress?.((event) => event.site === name && setProgress(event.message)),
    [name],
  );

  const reload = useCallback(async () => {
    try {
      setPlan(await envkit.projectConfig.plan(name));
    } catch {
      setPlan(null);
    }
  }, [name]);

  useEffect(() => {
    void reload();
  }, [reload]);

  const exportFile = (overwrite: boolean) =>
    runAction({
      key: `project-config-export-${name}`,
      label: t('siteDetail.projectConfig.export'),
      successToast: false,
      run: async () => {
        setBusy(true);
        try {
          const result = await envkit.projectConfig.export(name, overwrite ? { overwrite: true } : undefined);
          toast.success(t('siteDetail.projectConfig.exported', { path: result.path }));
          await reload();
        } catch (err) {
          // The file appeared since the plan was loaded — ask instead of failing.
          if (!overwrite && err instanceof Error && err.message.includes('already exists')) {
            setConfirmOverwrite(true);
            return;
          }
          throw err;
        } finally {
          setBusy(false);
        }
      },
    });

  const onExport = () => {
    if (plan?.present) setConfirmOverwrite(true);
    else void exportFile(false);
  };

  /** No `items`: the default set (every change except the global web server, shared PHP changes and service installs). */
  const applyChanges = (items?: string[], commands?: string[]) =>
    runAction({
      key: `project-config-apply-${name}`,
      label: t('siteDetail.projectConfig.applying'),
      successToast: false,
      run: async () => {
        setBusy(true);
        try {
          const result = await envkit.projectConfig.apply(name, items ? { items, ...(commands ? { commands } : {}) } : undefined);
          if (result.errors.length > 0) {
            toast.error(
              t('siteDetail.projectConfig.appliedWithErrors', {
                count: result.applied.length,
                errors: result.errors.join(' · '),
              }),
            );
          } else {
            toast.success(t('siteDetail.projectConfig.applied', { count: result.applied.length }));
          }
          setSuggested(result.suggestedTasks ?? []);
          await onApplied();
          await reload();
        } finally {
          setProgress('');
          setBusy(false);
        }
      },
    });

  const openFile = () =>
    runAction({
      key: `project-config-open-${name}`,
      successToast: false,
      run: () => envkit.projectConfig.openFile(name),
    });

  // New in 0.33.0-beta.50 — remove after beta.52: named envkit.json tasks
  // (Run task). A dot on the Tasks heading, only when this file has tasks;
  // gone after this visit or once a task is run.
  const tasksShown = Boolean(plan?.present && plan.errors.length === 0 && (plan.tasks?.length ?? 0) > 0);
  const tasksMarker = useSeenAfterVisit('feat-site-envkit-tasks', tasksShown);

  // New in 1.0.16 (remove after 1.0.18): `services` in envkit.json. One dot, on the first service
  // the file lists, else on Export, which now writes them.
  const servicesMarker = useSeenAfterVisit('feat-site-envkit-services', Boolean(plan && plan.errors.length === 0));

  if (!plan) return null;

  // remove / adopt rows are opt-in: each removal has its own button, adoption one shared button.
  const adoptItems = plan.items.filter((i) => i.state === 'adopt');
  const rows = plan.items.filter((i) => i.state !== 'adopt');
  const tasks = plan.tasks ?? [];
  // The global web server switch is never part of "Apply changes"; it has its own button.
  // A real internet name from the file is never applied by default: a cloned project must not pick one.
  // A process command from the file is never started by "Apply changes" either (#265).
  const defaultChanges = plan.items.filter((i) => i.state === 'change' && !i.global && !isShared(i) && !isPublic(i) && !startsCommand(i) && !installsService(i)).length;
  const installKeys = plan.items.filter(installsService).map((i) => i.key);
  const firstService = plan.items.find((i) => i.kind === 'service');
  // PHP extension / php.ini changes on a version other sites use: their own button, never part of Apply changes.
  const sharedKeys = plan.items.filter(isShared).map((i) => i.key);
  const reasonText = (item: Pick<ProjectConfigPlanItem, 'reason' | 'reasonCode' | 'reasonParams'>) =>
    item.reasonCode ? t(`siteDetail.projectConfig.reason.${item.reasonCode}`, item.reasonParams ?? {}) : item.reason;

  const showValue = (item: ProjectConfigPlanItem, value: string | null) => {
    if (value === null) {
      if (item.kind === 'service') return t('siteDetail.projectConfig.notInstalled');
      return ENTITY_KINDS.has(item.kind) ? t('siteDetail.projectConfig.missing') : t('siteDetail.projectConfig.none');
    }
    if (item.state === 'remove' && value === '') return t('siteDetail.projectConfig.removed');
    if (item.kind === 'scheduler' || item.kind === 'php_extension') {
      return t(`siteDetail.projectConfig.${value === 'on' ? 'on' : 'off'}`);
    }
    return value;
  };
  /** A version, port or command keeps its order in right-to-left text (":6390", not "6390:"). */
  const shown = (item: ProjectConfigPlanItem, value: string | null) => {
    const text = showValue(item, value);
    return text === value ? <bdi dir="ltr">{text}</bdi> : text;
  };

  const exportButton = (
    <Button size="sm" variant="ghost" disabled={busy} onClick={onExport}>
      <Icon name="download" size={13} />
      {t('siteDetail.projectConfig.export')}
      {!firstService && !servicesMarker.seen && <NewDot title={t('nav.newFeature')} />}
    </Button>
  );
  const openButton = (
    <Button size="sm" variant="ghost" disabled={busy} onClick={() => void openFile()}>
      <Icon name="edit" size={13} />
      {t('siteDetail.projectConfig.openFile')}
    </Button>
  );

  let actions = exportButton;
  let body;
  if (!plan.present) {
    body = <Hint>{t('siteDetail.projectConfig.hint')}</Hint>;
  } else if (plan.errors.length > 0) {
    actions = (
      <>
        {openButton}
        {exportButton}
      </>
    );
    body = (
      <>
        <Hint>{t('siteDetail.projectConfig.invalid')}</Hint>
        <ul className="mt-3 flex flex-col gap-1.5">
          {plan.errors.map((error) => (
            <li key={error} className="font-mono text-xs text-warning">
              {error}
            </li>
          ))}
        </ul>
      </>
    );
  } else {
    actions = (
      <>
        {openButton}
        {exportButton}
        {installKeys.length > 1 && (
          <Button size="sm" variant="ghost" disabled={busy} onClick={() => void applyChanges(installKeys)}>
            {t('siteDetail.projectConfig.installServices', { count: installKeys.length })}
          </Button>
        )}
        {sharedKeys.length > 0 && (
          <Button size="sm" variant="ghost" disabled={busy} onClick={() => void applyChanges(sharedKeys)}>
            {t('siteDetail.projectConfig.applyShared', { count: sharedKeys.length })}
          </Button>
        )}
        <Button size="sm" variant="primary" disabled={busy || defaultChanges === 0} onClick={() => void applyChanges()}>
          <Icon name="check" size={13} />
          {defaultChanges === 0 ? t('siteDetail.projectConfig.applyNone') : t('siteDetail.projectConfig.apply', { count: defaultChanges })}
        </Button>
      </>
    );
    body = (
      <>
        <div className="flex flex-wrap items-center gap-2">
          <Hint>{t('siteDetail.projectConfig.found')}</Hint>
          {plan.changes === 0 && !plan.removals && !plan.items.some((i) => i.state === 'blocked' || i.state === 'differs') ? (
            <Badge tone="primary">{t('siteDetail.projectConfig.allMatch')}</Badge>
          ) : plan.changes > 0 ? (
            <Badge tone="accent">{t('siteDetail.projectConfig.pending', { count: plan.changes })}</Badge>
          ) : null}
          {Boolean(plan.removals) && (
            <Badge tone="danger">{t('siteDetail.projectConfig.removals', { count: plan.removals })}</Badge>
          )}
        </div>
        {progress && (
          <p className="mt-2 break-all text-xs text-muted-foreground" role="status">
            {progress}
          </p>
        )}
        {plan.localPresent && <Hint className="mt-2">{t('siteDetail.projectConfig.localFound')}</Hint>}
        {plan.notes?.map((note) => (
          <Hint key={note.text} className="mt-2 break-all">
            {reasonText({ reason: note.text, reasonCode: note.code, reasonParams: note.params })}
          </Hint>
        ))}
        {plan.items.length === 0 && tasks.length === 0 ? (
          <p className="mt-3 text-sm text-muted-foreground">{t('siteDetail.projectConfig.empty')}</p>
        ) : (
          <ul className="mt-3 flex flex-col divide-y divide-border/60">
            {rows.map((item) => (
              <li
                key={item.key}
                className="flex items-start justify-between gap-3 px-1 py-2"
              >
                <div className="min-w-0 flex-1 text-start">
                  <div className="text-sm font-medium text-foreground">
                    {t(`siteDetail.projectConfig.kind.${item.kind}`)}
                    {NAMED_KINDS.has(item.kind) && (
                      <span className="ms-1.5 font-mono text-xs text-muted-foreground">{itemName(item)}</span>
                    )}
                    {item === firstService && !servicesMarker.seen && (
                      <NewDot className="ms-1.5" title={t('nav.newFeature')} />
                    )}
                    {item.phpVersion && (
                      <span className="ms-1.5 text-xs text-muted-foreground">
                        {t('siteDetail.projectConfig.phpVersion', { version: item.phpVersion })}
                      </span>
                    )}
                  </div>
                  <div className="mt-0.5 flex flex-wrap items-center gap-1.5 break-all font-mono text-xs text-muted-foreground">
                    {item.state !== 'same' && (
                      <>
                        <span>{shown(item, item.current)}</span>
                        <span aria-hidden className="inline-block rtl:rotate-180">
                          →
                        </span>
                      </>
                    )}
                    <span className="text-foreground">{shown(item, item.wanted)}</span>
                  </div>
                  {item.reason && (
                    <p className={item.state === 'blocked' ? 'mt-1 text-xs text-warning' : 'mt-1 text-xs text-muted-foreground'}>
                      {reasonText(item)}
                    </p>
                  )}
                  {item.global && (
                    <p className="mt-1 text-xs text-muted-foreground">{t('siteDetail.projectConfig.global')}</p>
                  )}
                  {installsService(item) && (
                    <p className="mt-1 text-xs text-muted-foreground">{t('siteDetail.projectConfig.installNote')}</p>
                  )}
                  {isShared(item) && (
                    <p className="mt-1 text-xs text-muted-foreground">
                      {t('siteDetail.projectConfig.shared', {
                        version: item.phpVersion ?? '',
                        sites: (item.sharedWith ?? []).join(', '),
                      })}
                    </p>
                  )}
                </div>
                <div className="flex shrink-0 items-center gap-2">
                  {item.origin === 'local' && (
                    <Badge tone="neutral">{t('siteDetail.projectConfig.fromLocal')}</Badge>
                  )}
                  {item.global && item.state === 'change' && (
                    <Button size="sm" variant="ghost" disabled={busy} onClick={() => void applyChanges([item.key])}>
                      {t('siteDetail.projectConfig.applyGlobal')}
                    </Button>
                  )}
                  {installsService(item) && (
                    <Button size="sm" variant="ghost" disabled={busy} onClick={() => void applyChanges([item.key])}>
                      <Icon name="download" size={13} />
                      {t('siteDetail.projectConfig.installOne')}
                    </Button>
                  )}
                  {startsCommand(item) && (
                    <Button size="sm" variant="ghost" disabled={busy} onClick={() => setConfirmCommand(item)}>
                      {t('siteDetail.projectConfig.applyCommand')}
                    </Button>
                  )}
                  {isPublic(item) && (
                    <Button size="sm" variant="ghost" disabled={busy} onClick={() => void applyChanges([item.key])}>
                      {t('siteDetail.projectConfig.applyPublic')}
                    </Button>
                  )}
                  {item.state === 'remove' && (
                    <Button size="sm" variant="ghost" disabled={busy} onClick={() => void applyChanges([item.key])}>
                      <Icon name="trash" size={13} />
                      {t('siteDetail.projectConfig.removeOne')}
                    </Button>
                  )}
                  <Badge tone={STATE_BADGE[item.state]}>{t(`siteDetail.projectConfig.state.${item.state}`)}</Badge>
                </div>
              </li>
            ))}
          </ul>
        )}
        {adoptItems.length > 0 && (
          <div className="mt-3 flex flex-wrap items-center justify-between gap-2 dash-frame rounded-lg border-border/70 px-3 py-2">
            <p className="min-w-0 flex-1 text-xs text-muted-foreground">
              {t('siteDetail.projectConfig.adoptHint', {
                items: adoptItems.map((i) => itemName(i)).join(', '),
              })}
            </p>
            <Button
              size="sm"
              variant="ghost"
              disabled={busy}
              onClick={() => void applyChanges(adoptItems.map((i) => i.key))}
            >
              {t('siteDetail.projectConfig.adoptAction', { count: adoptItems.length })}
            </Button>
          </div>
        )}
        {tasks.length > 0 && (
          <div className="mt-5">
            <h3 className="flex items-center gap-1.5 text-sm font-medium text-foreground">
              {t('siteDetail.projectConfig.tasks.title')}
              {!tasksMarker.seen && <NewDot title={t('nav.newFeature')} />}
            </h3>
            <Hint className="mt-1">{t('siteDetail.projectConfig.tasks.hint')}</Hint>
            {suggested.length > 0 && (
              <p className="mt-2 rounded-lg border border-primary/40 bg-primary/5 px-3 py-2 text-xs text-foreground">
                {t('siteDetail.projectConfig.tasks.suggestedAfterApply', { tasks: suggested.join(', ') })}
              </p>
            )}
            <ul className="mt-2 flex flex-col gap-2">
              {tasks.map((task) => (
                <li
                  key={task.name}
                  className="flex items-start justify-between gap-3 px-1 py-2"
                >
                  <div className="min-w-0 flex-1 text-start">
                    <div className="text-sm font-medium text-foreground">
                      <span className="font-mono">{task.name}</span>
                      {task.description && (
                        <span className="ms-1.5 text-xs font-normal text-muted-foreground">{task.description}</span>
                      )}
                    </div>
                    <ul className="mt-1 flex flex-col gap-0.5" dir="ltr">
                      {task.commands.map((command, i) => (
                        <li key={i} className="break-all text-start font-mono text-xs text-muted-foreground">
                          $ {command}
                        </li>
                      ))}
                    </ul>
                  </div>
                  <div className="flex shrink-0 items-center gap-2">
                    {task.origin === 'local' && <Badge tone="neutral">{t('siteDetail.projectConfig.fromLocal')}</Badge>}
                    {task.hooks.includes('post-setup') && (
                      <Badge tone="accent">{t('siteDetail.projectConfig.tasks.suggested')}</Badge>
                    )}
                    <Button size="sm" variant="ghost" disabled={busy} onClick={() => {
                        tasksMarker.markSeen();
                        setRunTask(task);
                      }}
                    >
                      <Icon name="play" size={13} />
                      {t('siteDetail.projectConfig.tasks.run')}
                    </Button>
                  </div>
                </li>
              ))}
            </ul>
          </div>
        )}
      </>
    );
  }

  return (
    <>
      <Section title={t('siteDetail.projectConfig.title')} actions={actions} wrapActions>
        {body}
      </Section>

      {runTask && (
        <ProjectTaskModal
          site={name}
          task={runTask}
          root={plan.path.slice(0, Math.max(plan.path.lastIndexOf('/'), plan.path.lastIndexOf('\\')))}
          onClose={() => setRunTask(null)}
        />
      )}

      <CommandConfirmModal
        item={confirmCommand}
        onClose={() => setConfirmCommand(null)}
        onConfirm={(item, confirmed) => {
          setConfirmCommand(null);
          void applyChanges([item.key], [confirmed]);
        }}
      />
      <ExportOverwriteModal open={confirmOverwrite} onClose={() => setConfirmOverwrite(false)} onConfirm={() => void exportFile(true)} />
    </>
  );
}

/** "Replace envkit.json?": the app's own confirm, which opens on Cancel, so Enter replaces nothing. */
export function ExportOverwriteModal({ open, onClose, onConfirm }: { open: boolean; onClose: () => void; onConfirm: () => void }) {
  const { t } = useTranslation();
  return (
    <ConfirmModal
      open={open}
      onClose={onClose}
      onConfirm={onConfirm}
      title={t('siteDetail.projectConfig.exportOverwriteTitle')}
      message={t('siteDetail.projectConfig.exportOverwriteConfirm')}
      confirmLabel={t('siteDetail.projectConfig.overwrite')}
    />
  );
}

/**
 * The confirm before a process command from envkit.json is saved and started (#265): it shows the
 * command, the folder it runs in and its variables, and confirms with the text covering all three.
 */
export function CommandConfirmModal({
  item,
  onClose,
  onConfirm,
}: {
  item: ProjectConfigPlanItem | null;
  onClose: () => void;
  onConfirm: (item: ProjectConfigPlanItem, confirmed: string) => void;
}) {
  const { t } = useTranslation();
  const env = Object.entries(item?.env ?? {});
  return (
    <Modal open={item !== null} onClose={onClose} title={t('siteDetail.projectConfig.applyCommandTitle')}>
      <p className="mb-3 text-sm text-muted-foreground">{t('siteDetail.projectConfig.applyCommandConfirm')}</p>
      <pre className="mb-3 whitespace-pre-wrap break-all rounded-md bg-muted px-3 py-2 font-mono text-xs text-foreground">
        {item?.command}
      </pre>
      {item?.cwd && (
        <p className="mb-3 text-xs text-muted-foreground">
          {t('siteDetail.projectConfig.applyCommandCwd')}{' '}
          <code className="break-all font-mono text-foreground">{item.cwd}</code>
        </p>
      )}
      {env.length > 0 && (
        <div className="mb-3">
          <p className="mb-1 text-xs text-muted-foreground">{t('siteDetail.projectConfig.applyCommandEnv')}</p>
          <pre className="whitespace-pre-wrap break-all rounded-md bg-muted px-3 py-2 font-mono text-xs text-foreground">
            {env.map(([k, v]) => `${k}=${v}`).join('\n')}
          </pre>
        </div>
      )}
      <div className="flex flex-wrap justify-end gap-2">
        <Button variant="ghost" onClick={onClose} autoFocus>
          {t('siteDetail.projectConfig.cancel')}
        </Button>
        <Button
          variant="danger"
          onClick={() => {
            const confirmed = commandConfirmText(item);
            if (item && confirmed) onConfirm(item, confirmed);
          }}
        >
          {t('siteDetail.projectConfig.applyCommand')}
        </Button>
      </div>
    </Modal>
  );
}
