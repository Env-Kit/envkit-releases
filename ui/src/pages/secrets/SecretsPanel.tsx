import { memo, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Badge, Button, Callout, Checkbox, Empty, Field, IconButton, Input, PANEL_CLASS, SearchInput, SegmentedControl, Spinner, Textarea, Toggle } from '@/components/ui/primitives';
import { Dropdown } from '@/components/ui/Dropdown';
import { Modal } from '@/components/ui/Modal';
import { OverflowMenu } from '@/components/ui/OverflowMenu';
import { PasswordInput } from '@/components/ui/PasswordInput';
import { ProjectPicker } from './ProjectPicker';
import { SecretTypePicker } from './SecretTypePicker';
import { Icon } from '@/components/Icon';
import { envkit } from '@/lib/envkit';
import { relativeTime } from '@/lib/cron-describe';
import { prettifyError } from '@/lib/pretty-error';
import { useConfirm } from '@/lib/use-confirm';
import { useStore } from '@/lib/store';
import { useToast } from '@/lib/toast';
import { cn } from '@/lib/utils';
import {
  REVEAL_MS,
  SECRET_TYPE_ICON,
  SHARED_PROJECT,
  changeCounts,
  envTone,
  environmentChoices,
  environmentCounts,
  exportView,
  filterSecrets,
  groupSecrets,
  importCount,
  importView,
  isEnvKey,
  passphraseProblem,
  projectBuckets,
  projectChoices,
  scheduleClipboardClear,
  type EnvTone,
} from '@/lib/secrets';
import { SECRET_ENVIRONMENTS, type EnvExportPreview, type EnvImportPreview, type SecretInput, type SecretItem, type SecretsStatus, type SecretType } from '@shared/secrets';
const api = () => envkit.secrets;

/** A failed op's message; never a value (the engine builds errors from names and counts). */
const errText = (e: unknown) => prettifyError(e);

type Translate = (k: string, o?: Record<string, unknown>) => string;

function envLabel(t: Translate, env: string): string {
  return (SECRET_ENVIRONMENTS as readonly string[]).includes(env) ? t(`secrets.envs.${env}`) : env;
}

function projectLabel(t: Translate, project: string): string {
  return project === SHARED_PROJECT ? t('secrets.shared') : project;
}

/** Where the vault key lives, named for this OS. */
function storeName(t: Translate): string {
  const p = envkit.platform;
  return t(`secrets.stores.${p === 'win32' ? 'win32' : p === 'darwin' ? 'darwin' : 'linux'}`);
}

// Idle edges are the opaque pill tokens (globals.css `--pill-edge-*`), not `/40` alpha: a
// translucent 1px stroke on a round end blurs on Retina. Active = fill + full edge colour only.
const ENV_TONES: Record<EnvTone, { idle: string; active: string }> = {
  primary: { idle: 'border-pill-primary text-primary', active: 'border-primary bg-primary/15 text-primary' },
  warning: { idle: 'border-pill-warning text-warning', active: 'border-warning bg-warning/15 text-warning' },
  danger: { idle: 'border-pill-danger text-danger', active: 'border-danger bg-danger/15 text-danger' },
  neutral: { idle: 'border-pill-neutral text-text-secondary', active: 'border-text-secondary bg-surface-raised text-foreground' },
};

/** An environment's chip (a label, not a control). */
function EnvChip({ env }: { env: string }) {
  const { t } = useTranslation();
  return <span className={cn('inline-flex h-[22px] items-center rounded-full border px-2 text-xs font-medium leading-none', ENV_TONES[envTone(env)].idle)}>{envLabel(t, env)}</span>;
}

/** The environment filter: "All" then one toggle pill per environment, coloured by environment. */
function EnvPills({ envs, value, onChange, label }: { envs: { environment: string; count: number }[]; value: string | null; onChange: (v: string | null) => void; label: string }) {
  const { t } = useTranslation();
  // 28px, line-height 1: a whole-pixel height so the round ends' radius (14px) lands on the pixel grid.
  const pill =
    'pill-focus inline-flex h-7 items-center gap-1.5 rounded-full border px-2.5 text-xs font-medium leading-none transition-[background-color,border-color,color]';
  return (
    <div role="group" aria-label={label} className="flex flex-wrap gap-1.5">
      <button type="button" aria-pressed={value === null} className={cn(pill, value === null ? ENV_TONES.neutral.active : ENV_TONES.neutral.idle)} onClick={() => onChange(null)}>
        {t('secrets.allEnvs')}
      </button>
      {envs.map((e) => {
        const tone = ENV_TONES[envTone(e.environment)];
        const on = value === e.environment;
        return (
          <button key={e.environment} type="button" aria-pressed={on} className={cn(pill, on ? tone.active : tone.idle)} onClick={() => onChange(on ? null : e.environment)}>
            {envLabel(t, e.environment)}
            <span className="tabular-nums opacity-80">{e.count}</span>
          </button>
        );
      })}
    </div>
  );
}

/** The vault's status and items, reloaded after every change. */
function useSecrets(project?: string) {
  const [status, setStatus] = useState<SecretsStatus | null>(null);
  const [items, setItems] = useState<SecretItem[] | null>(null);
  const [loadError, setLoadError] = useState('');
  const load = useCallback(async () => {
    const s = api();
    if (!s) return;
    try {
      const [st, l] = await Promise.all([s.status(), s.list(project)]);
      setStatus(st);
      setItems(l.items);
      setLoadError('');
    } catch (e) {
      setLoadError(errText(e));
    }
  }, [project]);
  useEffect(() => {
    void load();
  }, [load]);
  return { status, items, loadError, load };
}

type DialogKind = 'import' | 'export' | 'backup' | 'restore';

/**
 * The secrets with their dialogs: the Secrets page (projects column, environment filter, a card
 * per project + environment) or a site's Secrets tab (`project` = the site's name).
 */
export function SecretsPanel({ project }: { project?: string }) {
  const { t, i18n } = useTranslation();
  const toast = useToast();
  const { status: stack } = useStore();
  const { confirm, dialog: confirmDialog } = useConfirm();
  const { status, items, loadError, load } = useSecrets(project);
  const [query, setQuery] = useState('');
  const [selected, setSelected] = useState<string | null>(null);
  const [env, setEnv] = useState<string | null>(null);
  const [editing, setEditing] = useState<SecretItem | 'new' | null>(null);
  const [dialog, setDialog] = useState<DialogKind | null>(null);

  const siteNames = useMemo(() => (stack?.sites ?? []).map((s) => s.name), [stack?.sites]);
  const buckets = useMemo(() => projectBuckets(items ?? []), [items]);
  // The page's project: the one picked, else the first with secrets, else Shared.
  const current = project ?? (selected !== null && buckets.some((b) => b.project === selected) ? selected : (buckets.find((b) => b.count > 0)?.project ?? SHARED_PROJECT));
  const envs = useMemo(() => environmentCounts(items ?? [], current), [items, current]);
  const shown = useMemo(() => filterSecrets(items ?? [], { project: current, environment: env, query: project ? '' : query }), [items, current, env, query, project]);
  const cards = useMemo(() => groupSecrets(shown)[0]?.environments ?? [], [shown]);
  const projects = useMemo(() => (project ? [project] : projectChoices(siteNames, items ?? [])), [project, siteNames, items]);
  const environments = useMemo(() => environmentChoices(items ?? []), [items]);
  const lang = i18n.language || 'en';

  if (!api()) return <Empty>{t('secrets.notAvailable')}</Empty>;
  if (loadError && !items) return <Empty tone="danger">{loadError}</Empty>;
  if (!items || !status) return <Spinner label={t('common.loading')} />;

  const unavailable = status.backend === 'none';
  const locked = unavailable || status.keyMissing;
  const remove = async (it: SecretItem) => {
    const ok = await confirm({
      title: t('secrets.deleteTitle', { name: it.name }),
      message: t('secrets.deleteBody', { project: projectLabel(t, it.project), environment: envLabel(t, it.environment) }),
      confirmLabel: t('secrets.delete'),
      variant: 'danger',
    });
    if (!ok) return;
    try {
      await api()!.delete(it.id);
      toast.success(t('secrets.deleted', { name: it.name }));
      await load();
    } catch (e) {
      toast.error(errText(e), { reported: false });
    }
  };

  const callouts = (
    <>
      {unavailable && (
        <Callout tone="danger" title={t('secrets.unavailableTitle')}>
          {t('secrets.unavailable')}
        </Callout>
      )}
      {status.keyMissing && (
        <Callout
          tone="warning"
          title={t('secrets.keyMissingTitle')}
          actions={
            <Button size="sm" variant="outline" onClick={() => setDialog('restore')}>
              {t('secrets.restore')}
            </Button>
          }
        >
          {t('secrets.keyMissing')}
        </Callout>
      )}
    </>
  );

  const table = (list: SecretItem[], compact: boolean) => (
    <SecretTable items={list} compact={compact} lang={lang} disabled={locked} onEdit={setEditing} onDelete={(it) => void remove(it)} />
  );

  const dialogs = (
    <>
      {editing && (
        <SecretEditor
          item={editing === 'new' ? null : editing}
          project={project}
          initialProject={current}
          initialEnvironment={env ?? 'local'}
          projects={projects}
          environments={environments}
          onClose={() => setEditing(null)}
          onSaved={() => {
            setEditing(null);
            void load();
          }}
        />
      )}
      {dialog === 'import' && <ImportDialog project={project} initialProject={current} initialEnvironment={env ?? 'local'} projects={projects} environments={environments} onClose={() => setDialog(null)} onDone={() => void load()} />}
      {dialog === 'export' && <ExportDialog project={project} initialProject={current} initialEnvironment={env ?? 'local'} projects={projectChoices([], items)} environments={environments} onClose={() => setDialog(null)} />}
      {dialog === 'backup' && <BackupDialog onClose={() => setDialog(null)} />}
      {dialog === 'restore' && <RestoreDialog onClose={() => setDialog(null)} onDone={() => void load()} />}
      {confirmDialog}
    </>
  );

  // ---- Site → Secrets: this site's secrets only.
  if (project !== undefined) {
    return (
      <div className="flex flex-col gap-3">
        {callouts}
        <div className="flex flex-wrap items-center gap-2">
          <EnvPills envs={envs} value={env} onChange={setEnv} label={t('secrets.environment')} />
          <span className="flex-1" />
          <Button variant="outline" size="sm" disabled={unavailable || items.length === 0} onClick={() => setDialog('export')}>
            <Icon name="download" size={13} aria-hidden />
            {t('secrets.writeEnv')}
          </Button>
          <Button variant="primary" size="sm" disabled={locked} onClick={() => setEditing('new')}>
            <Icon name="plus" size={13} aria-hidden />
            {t('secrets.add')}
          </Button>
          <OverflowMenu label={t('secrets.more')} items={[{ id: 'import', label: t('secrets.importEnv'), icon: 'upload', disabled: unavailable, onSelect: () => setDialog('import') }]} />
        </div>
        {items.length === 0 ? (
          <Empty>{t('secrets.emptySite')}</Empty>
        ) : shown.length === 0 ? (
          <Empty>{t('secrets.emptyEnv')}</Empty>
        ) : (
          <div className={cn(PANEL_CLASS, 'overflow-hidden')}>{table(shown, true)}</div>
        )}
        <p className="text-xs text-text-muted">{t('secrets.siteHint')}</p>
        {dialogs}
      </div>
    );
  }

  // ---- The Secrets page.
  return (
    <div className="grid gap-6 md:grid-cols-[14rem_minmax(0,1fr)]">
      <aside className="flex flex-col gap-5 md:sticky md:top-0 md:self-start">
        <nav aria-labelledby="secrets-projects-heading" className="flex flex-col gap-1.5">
          <h2 id="secrets-projects-heading" className="px-2.5 text-2xs font-semibold uppercase tracking-wide text-text-muted">
            {t('secrets.projects')}
          </h2>
          <ul className="flex flex-col gap-0.5">
            {buckets.map((b) => {
              const on = b.project === current;
              return (
                <li key={b.project || '\u0000shared'}>
                  <button
                    type="button"
                    aria-current={on ? 'true' : undefined}
                    onClick={() => setSelected(b.project)}
                    className={cn(
                      'flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-start text-sm transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring',
                      on ? 'bg-primary/10 font-medium text-foreground' : 'text-text-secondary hover:bg-surface-raised hover:text-foreground',
                    )}
                  >
                    <Icon name={b.project === SHARED_PROJECT ? 'layers' : 'folder'} size={14} className={on ? 'text-primary' : 'text-text-muted'} aria-hidden />
                    <span className={cn('min-w-0 flex-1 truncate', b.project === SHARED_PROJECT && 'italic')}>{projectLabel(t, b.project)}</span>
                    <span className="text-xs tabular-nums text-text-muted">{b.count}</span>
                  </button>
                </li>
              );
            })}
          </ul>
        </nav>
        <div className="flex flex-col gap-1.5">
          <h2 className="px-2.5 text-2xs font-semibold uppercase tracking-wide text-text-muted">{t('secrets.environment')}</h2>
          <div className="px-2.5">
            <EnvPills envs={envs} value={env} onChange={setEnv} label={t('secrets.environment')} />
          </div>
        </div>
        <p className="flex gap-2 rounded-lg border border-border/60 px-2.5 py-2 text-xs text-text-muted">
          <Icon name="lock" size={13} className="mt-0.5 shrink-0" aria-hidden />
          <span>{t('secrets.storeNote', { store: storeName(t) })}</span>
        </p>
      </aside>

      <div className="flex min-w-0 flex-col gap-4">
        <p className="text-sm text-text-secondary">{t('secrets.intro')}</p>
        {callouts}
        <div className="flex flex-wrap items-center gap-2">
          <Button variant="outline" size="sm" disabled={unavailable} onClick={() => setDialog('import')}>
            <Icon name="upload" size={13} aria-hidden />
            {t('secrets.importEnv')}
          </Button>
          <Button variant="outline" size="sm" disabled={unavailable || items.length === 0} onClick={() => setDialog('export')}>
            <Icon name="download" size={13} aria-hidden />
            {t('secrets.exportEnv')}
          </Button>
          <OverflowMenu
            label={t('secrets.backupMenu')}
            triggerText={t('secrets.backupMenu')}
            triggerIcon="lock"
            items={[
              { id: 'backup', label: t('secrets.backup'), icon: 'lock', disabled: unavailable || status.count === 0, onSelect: () => setDialog('backup') },
              { id: 'restore', label: t('secrets.restore'), icon: 'lockOpen', disabled: unavailable, onSelect: () => setDialog('restore') },
            ]}
          />
          <span className="flex-1" />
          <Button variant="primary" size="sm" disabled={locked} onClick={() => setEditing('new')}>
            <Icon name="plus" size={13} aria-hidden />
            {t('secrets.add')}
          </Button>
        </div>
        <SearchInput wrapperClassName="max-w-sm" placeholder={t('secrets.search')} aria-label={t('secrets.search')} value={query} onChange={(e) => setQuery(e.target.value)} />

        {items.length === 0 ? (
          <Empty>{t('secrets.empty')}</Empty>
        ) : cards.length === 0 ? (
          <Empty>{query.trim() ? t('secrets.noMatch', { q: query.trim() }) : t('secrets.emptyEnv')}</Empty>
        ) : (
          cards.map((c) => (
            <section key={c.environment} className={cn(PANEL_CLASS, 'flex flex-col overflow-hidden')} aria-label={`${projectLabel(t, current)} · ${envLabel(t, c.environment)}`}>
              <header className="flex flex-wrap items-center gap-2 border-b border-border/60 px-4 py-2.5">
                <h2 className="min-w-0 truncate text-sm font-semibold text-foreground">{projectLabel(t, current)}</h2>
                <EnvChip env={c.environment} />
                <span className="ms-auto text-xs text-text-muted">{t('secrets.count', { count: c.items.length })}</span>
              </header>
              {table(c.items, false)}
            </section>
          ))
        )}
        <p className="text-xs text-text-muted">{t('secrets.hint')}</p>
      </div>
      {dialogs}
    </div>
  );
}

/** The secrets as a table: name, type, the hidden value, when it changed, and its actions. */
function SecretTable({ items, compact, lang, disabled, onEdit, onDelete }: { items: SecretItem[]; compact: boolean; lang: string; disabled: boolean; onEdit: (it: SecretItem) => void; onDelete: (it: SecretItem) => void }) {
  const { t } = useTranslation();
  const th = 'px-4 py-2 text-start text-2xs font-semibold uppercase tracking-wide text-text-muted';
  return (
    <div className="overflow-x-auto">
      <table className="w-full table-fixed border-collapse text-sm">
        <colgroup>
          <col className={compact ? 'w-[34%]' : 'w-[28%]'} />
          {!compact && <col className="w-28" />}
          <col />
          <col className="w-28" />
          <col className="w-28" />
        </colgroup>
        <thead>
          <tr className="border-b border-border/60">
            <th scope="col" className={th}>
              {t('secrets.col.name')}
            </th>
            {!compact && (
              <th scope="col" className={th}>
                {t('secrets.col.type')}
              </th>
            )}
            <th scope="col" className={th}>
              {t('secrets.col.value')}
            </th>
            <th scope="col" className={th}>
              {t('secrets.col.updated')}
            </th>
            <th scope="col" className={th}>
              <span className="sr-only">{t('secrets.col.actions')}</span>
            </th>
          </tr>
        </thead>
        <tbody className="divide-y divide-border/50">
          {items.map((it) => (
            <SecretRow key={it.id} item={it} compact={compact} lang={lang} disabled={disabled} onEdit={onEdit} onDelete={onDelete} />
          ))}
        </tbody>
      </table>
    </div>
  );
}

/** One secret: the value hidden until asked for (then hidden again after 30 s). */
const SecretRow = memo(function SecretRow({ item, compact, lang, disabled, onEdit, onDelete }: { item: SecretItem; compact: boolean; lang: string; disabled: boolean; onEdit: (it: SecretItem) => void; onDelete: (it: SecretItem) => void }) {
  const { t } = useTranslation();
  const toast = useToast();
  const [shown, setShown] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const hideTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const cancelClear = useRef<(() => void) | null>(null);
  useEffect(
    () => () => {
      if (hideTimer.current) clearTimeout(hideTimer.current);
    },
    [],
  );
  const fetchValue = async () => {
    setBusy(true);
    try {
      return (await api()!.get(item.id)).value;
    } catch (e) {
      toast.error(errText(e), { reported: false });
      return null;
    } finally {
      setBusy(false);
    }
  };
  const toggleReveal = async () => {
    if (shown !== null) {
      setShown(null);
      return;
    }
    const v = await fetchValue();
    if (v === null) return;
    setShown(v);
    if (hideTimer.current) clearTimeout(hideTimer.current);
    hideTimer.current = setTimeout(() => setShown(null), REVEAL_MS);
  };
  const copy = async () => {
    const v = shown ?? (await fetchValue());
    if (v === null) return;
    try {
      await navigator.clipboard.writeText(v);
    } catch {
      toast.error(t('secrets.copyFailed'), { reported: false });
      return;
    }
    cancelClear.current?.();
    cancelClear.current = scheduleClipboardClear(v, navigator.clipboard);
    toast.success(t('secrets.copied'));
  };
  const td = 'px-4 py-2 align-middle';
  return (
    <tr>
      <td className={td}>
        <span dir="ltr" className="block truncate font-mono text-sm text-foreground" title={item.name}>
          {item.name}
        </span>
      </td>
      {!compact && (
        <td className={td}>
          <Badge tone="muted" className="gap-1 px-2 py-0.5">
            <Icon name={SECRET_TYPE_ICON[item.type]} size={12} aria-hidden />
            {t(`secrets.types.${item.type}`)}
          </Badge>
        </td>
      )}
      <td className={td}>
        <span dir="ltr" className={cn('block truncate font-mono text-xs', shown === null ? 'text-text-muted' : 'text-text-secondary')} aria-live="polite">
          {shown === null ? <span aria-label={t('secrets.hidden')}>••••••••••••</span> : item.type === 'note' ? shown.split('\n')[0] : shown}
        </span>
      </td>
      <td className={cn(td, 'whitespace-nowrap text-xs text-text-muted')}>
        <time dateTime={new Date(item.updatedAt).toISOString()} title={new Date(item.updatedAt).toLocaleString(lang)}>
          {relativeTime(new Date(item.updatedAt), lang)}
        </time>
      </td>
      <td className={td}>
        <span className="flex items-center justify-end gap-0.5">
          <IconButton size="sm" label={`${shown === null ? t('secrets.reveal') : t('secrets.hide')}: ${item.name}`} busy={busy} disabled={disabled} onClick={() => void toggleReveal()}>
            <Icon name={shown === null ? 'eye' : 'eyeOff'} size={14} />
          </IconButton>
          <IconButton size="sm" label={`${t('secrets.copy')}: ${item.name}`} disabled={disabled} onClick={() => void copy()}>
            <Icon name="copy" size={14} />
          </IconButton>
          <OverflowMenu
            label={t('secrets.actionsFor', { name: item.name })}
            items={[
              { id: 'edit', label: t('secrets.edit'), icon: 'edit', disabled, onSelect: () => onEdit(item) },
              { id: 'delete', label: t('secrets.delete'), icon: 'trash', danger: true, onSelect: () => onDelete(item) },
            ]}
          />
        </span>
      </td>
    </tr>
  );
});

/** Project + environment pickers shared by the dialogs (the project is fixed on a site's tab). */
function ScopeFields({
  project,
  fixedProject,
  projects,
  environment,
  environments,
  onProject,
  onEnvironment,
}: {
  project: string;
  fixedProject?: string;
  projects: string[];
  environment: string;
  environments: string[];
  onProject: (v: string) => void;
  onEnvironment: (v: string) => void;
}) {
  const { t } = useTranslation();
  const builtIn = (SECRET_ENVIRONMENTS as readonly string[]).includes(environment);
  const [custom, setCustom] = useState(!builtIn && environment !== '');
  const envOptions = [...environments.map((e) => ({ value: e, label: envLabel(t, e) })), { value: '__custom', label: t('secrets.envs.custom') }];
  return (
    <>
      {fixedProject === undefined && (
        <Field label={t('secrets.editor.project')}>
          <ProjectPicker value={project} projects={projects} onChange={onProject} />
        </Field>
      )}
      <Field label={t('secrets.editor.environment')} group>
        <Dropdown
          ariaLabel={t('secrets.editor.environment')}
          value={custom ? '__custom' : environment}
          options={envOptions}
          onChange={(v) => {
            if (v === '__custom') {
              setCustom(true);
              onEnvironment('');
            } else {
              setCustom(false);
              onEnvironment(v);
            }
          }}
        />
        {custom && <Input aria-label={t('secrets.editor.customEnv')} placeholder={t('secrets.editor.customEnv')} value={environment} maxLength={40} onChange={(e) => onEnvironment(e.target.value)} />}
      </Field>
    </>
  );
}

function SecretEditor({
  item,
  project: fixedProject,
  initialProject,
  initialEnvironment,
  projects,
  environments,
  onClose,
  onSaved,
}: {
  item: SecretItem | null;
  project?: string;
  initialProject?: string;
  initialEnvironment?: string;
  projects: string[];
  environments: string[];
  onClose: () => void;
  onSaved: () => void;
}) {
  const { t } = useTranslation();
  const toast = useToast();
  const [name, setName] = useState(item?.name ?? '');
  const [project, setProject] = useState(item?.project ?? fixedProject ?? initialProject ?? '');
  const [environment, setEnvironment] = useState(item?.environment ?? initialEnvironment ?? 'local');
  const [type, setType] = useState<SecretType>(item?.type ?? 'kv');
  const [value, setValue] = useState('');
  const [busy, setBusy] = useState(false);
  const isNew = item === null;
  // An empty project is Shared (no project).
  const ready = name.trim() !== '' && environment.trim() !== '' && (!isNew || value !== '');
  const save = async () => {
    const input: SecretInput = { name: name.trim(), project: project.trim(), environment: environment.trim(), type };
    if (item) input.id = item.id;
    setBusy(true);
    try {
      await api()!.set(input, value === '' && !isNew ? undefined : value);
      toast.success(t('secrets.editor.saved', { name: input.name }));
      onSaved();
    } catch (e) {
      toast.error(errText(e), { reported: false });
    } finally {
      setBusy(false);
    }
  };
  return (
    <Modal open onClose={onClose} title={isNew ? t('secrets.editor.addTitle') : t('secrets.editor.editTitle')}>
      <form
        className="flex flex-col gap-3"
        onSubmit={(e) => {
          e.preventDefault();
          if (ready && !busy) void save();
        }}
      >
        <Field label={t('secrets.editor.name')}>
          <Input dir="ltr" autoFocus value={name} placeholder={t('secrets.editor.namePlaceholder')} maxLength={200} onChange={(e) => setName(e.target.value)} />
        </Field>
        {type !== 'note' && name.trim() !== '' && !isEnvKey(name.trim()) && <p className="text-xs text-text-muted">{t('secrets.editor.notEnvKey')}</p>}
        <ScopeFields project={project} fixedProject={fixedProject} projects={projects} environment={environment} environments={environments} onProject={setProject} onEnvironment={setEnvironment} />
        <Field label={t('secrets.editor.type')} group>
          <SecretTypePicker label={t('secrets.editor.type')} value={type} onChange={setType} />
        </Field>
        <Field label={t('secrets.editor.value')}>
          {type === 'note' ? (
            <Textarea dir="ltr" rows={5} value={value} placeholder={isNew ? '' : t('secrets.editor.keepValue')} onChange={(e) => setValue(e.target.value)} />
          ) : (
            <PasswordInput dir="ltr" autoComplete="off" value={value} placeholder={isNew ? '' : t('secrets.editor.keepValue')} onChange={(e) => setValue(e.target.value)} />
          )}
        </Field>
        <div className="flex justify-end gap-2 pt-1">
          <Button variant="ghost" onClick={onClose}>
            {t('common.cancel')}
          </Button>
          <Button variant="primary" type="submit" disabled={!ready || busy}>
            {t('secrets.editor.save')}
          </Button>
        </div>
      </form>
    </Modal>
  );
}

const STATUS_TONE = { new: 'success', changed: 'warning', same: 'muted', skipped: 'muted' } as const;
const CHANGE_TONE = { add: 'success', change: 'warning', same: 'muted', keep: 'muted', remove: 'danger' } as const;

function ImportDialog({
  project: fixedProject,
  initialProject,
  initialEnvironment,
  projects,
  environments,
  onClose,
  onDone,
}: {
  project?: string;
  initialProject?: string;
  initialEnvironment?: string;
  projects: string[];
  environments: string[];
  onClose: () => void;
  onDone: () => void;
}) {
  const { t } = useTranslation();
  const toast = useToast();
  const [project, setProject] = useState(fixedProject ?? initialProject ?? '');
  const [environment, setEnvironment] = useState(initialEnvironment ?? 'local');
  const [preview, setPreview] = useState<EnvImportPreview | null>(null);
  const [overwrite, setOverwrite] = useState(true);
  const [onlySecrets, setOnlySecrets] = useState(true);
  const [busy, setBusy] = useState(false);
  const scopeReady = environment.trim() !== '';
  const rows = preview ? importView(preview.entries, onlySecrets) : [];
  const n = importCount(rows, overwrite);
  const choose = async () => {
    setBusy(true);
    try {
      const p = await api()!.previewImportEnv(project.trim(), environment.trim());
      if (!p.canceled) setPreview(p);
    } catch (e) {
      toast.error(errText(e), { reported: false });
    } finally {
      setBusy(false);
    }
  };
  const apply = async () => {
    if (!preview?.path) return;
    setBusy(true);
    try {
      const r = await api()!.importEnv(project.trim(), environment.trim(), preview.path, overwrite, onlySecrets);
      toast.success(t('secrets.import.done', { added: r.added, updated: r.updated }));
      onDone();
      onClose();
    } catch (e) {
      toast.error(errText(e), { reported: false });
    } finally {
      setBusy(false);
    }
  };
  const changed = rows.some((e) => e.status === 'changed');
  return (
    <Modal open onClose={onClose} title={t('secrets.import.title')} className="max-w-lg">
      <div className="flex flex-col gap-3">
        <p className="text-sm text-text-secondary">{t('secrets.import.body')}</p>
        <ScopeFields
          project={project}
          fixedProject={fixedProject}
          projects={projects}
          environment={environment}
          environments={environments}
          onProject={(v) => {
            setProject(v);
            setPreview(null);
          }}
          onEnvironment={(v) => {
            setEnvironment(v);
            setPreview(null);
          }}
        />
        <div>
          <Button variant="outline" size="sm" disabled={!scopeReady || busy} onClick={() => void choose()}>
            <Icon name="folder" size={13} aria-hidden />
            {t('secrets.import.choose')}
          </Button>
        </div>
        {preview && (
          <>
            <p className="flex min-w-0 items-center gap-2 text-xs text-text-secondary">
              <span dir="ltr" className="min-w-0 truncate font-mono text-text-muted" title={preview.path}>
                {preview.path}
              </span>
              <Icon name="chevronRight" size={12} className="shrink-0 text-text-muted rtl:rotate-180" aria-hidden />
              <span className="sr-only">{t('secrets.import.into')}</span>
              <span className="shrink-0 font-medium text-foreground">
                {projectLabel(t, project.trim())} · {envLabel(t, environment.trim())}
              </span>
            </p>
            {rows.length === 0 ? (
              <p className="text-sm text-text-muted">{t('secrets.import.nothing')}</p>
            ) : (
              <ul aria-label={t('secrets.import.previewLabel')} className="flex max-h-64 flex-col divide-y divide-border/50 overflow-y-auto rounded-lg ring-1 ring-inset ring-border">
                {rows.map((e) => (
                  <li key={e.name} className={cn('flex items-center gap-2 px-3 py-1.5', e.status === 'skipped' && 'opacity-70')}>
                    <span dir="ltr" className={cn('min-w-0 flex-1 truncate font-mono text-xs', e.status === 'skipped' ? 'text-text-muted' : 'text-foreground')}>
                      {e.name}
                    </span>
                    <Badge tone={STATUS_TONE[e.status]} className="px-2 py-0.5">
                      {t(`secrets.import.${e.status}`)}
                    </Badge>
                  </li>
                ))}
              </ul>
            )}
            {preview.skippedLines.length > 0 && <p className="text-xs text-text-muted">{t('secrets.import.skippedLines', { lines: preview.skippedLines.join(', '), count: preview.skippedLines.length })}</p>}
            <label className="flex items-center gap-2 text-sm text-text-secondary">
              <Checkbox checked={onlySecrets} onChange={(e) => setOnlySecrets(e.target.checked)} />
              {t('secrets.import.onlySecrets')}
            </label>
            {changed && <Toggle label={t('secrets.import.overwrite')} checked={overwrite} onChange={setOverwrite} />}
          </>
        )}
        <div className="flex justify-end gap-2 pt-1">
          <Button variant="ghost" onClick={onClose}>
            {t('common.cancel')}
          </Button>
          <Button variant="primary" disabled={!preview?.path || n === 0 || busy} onClick={() => void apply()}>
            {t('secrets.import.apply', { count: n })}
          </Button>
        </div>
      </div>
    </Modal>
  );
}

function ExportDialog({
  project: fixedProject,
  initialProject,
  initialEnvironment,
  projects,
  environments,
  onClose,
}: {
  project?: string;
  initialProject?: string;
  initialEnvironment?: string;
  projects: string[];
  environments: string[];
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const toast = useToast();
  const [project, setProject] = useState(fixedProject ?? initialProject ?? projects[0] ?? '');
  const [environment, setEnvironment] = useState(initialEnvironment ?? 'local');
  const [preview, setPreview] = useState<EnvExportPreview | null>(null);
  const [mode, setMode] = useState<'merge' | 'replace'>('merge');
  const [busy, setBusy] = useState(false);
  const scopeReady = environment.trim() !== '';
  const choose = async () => {
    setBusy(true);
    try {
      const p = await api()!.previewExportEnv(project.trim(), environment.trim());
      if (!p.canceled) setPreview(p);
    } catch (e) {
      toast.error(errText(e), { reported: false });
    } finally {
      setBusy(false);
    }
  };
  const apply = async () => {
    if (!preview?.path) return;
    setBusy(true);
    try {
      await api()!.exportEnv(project.trim(), environment.trim(), preview.path, mode);
      toast.success(t('secrets.export.done', { path: preview.path }));
      onClose();
    } catch (e) {
      toast.error(errText(e), { reported: false });
    } finally {
      setBusy(false);
    }
  };
  const view = preview ? exportView(preview.changes, mode) : [];
  const counts = changeCounts(view);
  return (
    <Modal open onClose={onClose} title={t('secrets.export.title')} className="max-w-lg">
      <div className="flex flex-col gap-3">
        <p className="text-sm text-text-secondary">{t('secrets.export.body')}</p>
        <ScopeFields
          project={project}
          fixedProject={fixedProject}
          projects={projects}
          environment={environment}
          environments={environments}
          onProject={(v) => {
            setProject(v);
            setPreview(null);
          }}
          onEnvironment={(v) => {
            setEnvironment(v);
            setPreview(null);
          }}
        />
        <div>
          <Button variant="outline" size="sm" disabled={!scopeReady || busy} onClick={() => void choose()}>
            <Icon name="folder" size={13} aria-hidden />
            {t('secrets.export.choose')}
          </Button>
        </div>
        {preview && (
          <>
            <p dir="ltr" className="truncate font-mono rtl:text-right text-xs text-text-muted" title={preview.path}>
              {preview.path}
            </p>
            {preview.fileExists && (
              <SegmentedControl
                aria-label={t('secrets.export.modeLabel')}
                value={mode}
                onChange={setMode}
                options={[
                  { value: 'merge', label: t('secrets.export.merge') },
                  { value: 'replace', label: t('secrets.export.replace') },
                ]}
              />
            )}
            <p className="text-xs text-text-secondary">{t('secrets.export.summary', { add: counts.add, change: counts.change, same: counts.same, keep: counts.keep, remove: counts.remove })}</p>
            <ul className="flex max-h-64 flex-col divide-y divide-border/50 overflow-y-auto rounded-lg ring-1 ring-inset ring-border">
              {view.map((c) => (
                <li key={c.name} className="flex items-center gap-2 px-3 py-1.5">
                  <span dir="ltr" className="min-w-0 flex-1 truncate font-mono text-xs text-foreground">
                    {c.name}
                  </span>
                  <Badge tone={CHANGE_TONE[c.change]}>{t(`secrets.export.${c.change}`)}</Badge>
                </li>
              ))}
            </ul>
            {preview.invalidNames.length > 0 && <p className="text-xs text-text-muted">{t('secrets.export.invalid', { names: preview.invalidNames.join(', ') })}</p>}
            <p className="text-xs text-text-muted">{t('secrets.export.plainWarning')}</p>
          </>
        )}
        <div className="flex justify-end gap-2 pt-1">
          <Button variant="ghost" onClick={onClose}>
            {t('common.cancel')}
          </Button>
          <Button variant="primary" disabled={!preview?.path || busy} onClick={() => void apply()}>
            {t('secrets.export.apply')}
          </Button>
        </div>
      </div>
    </Modal>
  );
}

function BackupDialog({ onClose }: { onClose: () => void }) {
  const { t } = useTranslation();
  const toast = useToast();
  const [pass, setPass] = useState('');
  const [again, setAgain] = useState('');
  const [busy, setBusy] = useState(false);
  const problem = passphraseProblem(pass, again);
  const run = async () => {
    setBusy(true);
    try {
      const r = await api()!.backup(pass);
      if (r.ok) {
        toast.success(t('secrets.backupDialog.done', { n: r.count ?? 0 }));
        onClose();
      }
    } catch (e) {
      toast.error(errText(e), { reported: false });
    } finally {
      setBusy(false);
    }
  };
  return (
    <Modal open onClose={onClose} title={t('secrets.backupDialog.title')}>
      <form
        className="flex flex-col gap-3"
        onSubmit={(e) => {
          e.preventDefault();
          if (!problem && !busy) void run();
        }}
      >
        <p className="text-sm text-text-secondary">{t('secrets.backupDialog.body')}</p>
        <Field label={t('secrets.backupDialog.passphrase')}>
          <PasswordInput autoFocus autoComplete="new-password" value={pass} onChange={(e) => setPass(e.target.value)} />
        </Field>
        <Field label={t('secrets.backupDialog.again')}>
          <PasswordInput autoComplete="new-password" value={again} onChange={(e) => setAgain(e.target.value)} />
        </Field>
        {pass !== '' && problem && <p className="text-xs text-text-muted">{t(`secrets.backupDialog.${problem}`)}</p>}
        <div className="flex justify-end gap-2 pt-1">
          <Button variant="ghost" onClick={onClose}>
            {t('common.cancel')}
          </Button>
          <Button variant="primary" type="submit" disabled={problem !== null || busy}>
            {t('secrets.backupDialog.save')}
          </Button>
        </div>
      </form>
    </Modal>
  );
}

function RestoreDialog({ onClose, onDone }: { onClose: () => void; onDone: () => void }) {
  const { t } = useTranslation();
  const toast = useToast();
  const [path, setPath] = useState<string | null>(null);
  const [pass, setPass] = useState('');
  const [conflict, setConflict] = useState<'skip' | 'replace'>('skip');
  const [busy, setBusy] = useState(false);
  const choose = async () => {
    const p = await api()!.pickBackup();
    if (p) setPath(p);
  };
  const run = async () => {
    if (!path) return;
    setBusy(true);
    try {
      const r = await api()!.restore(path, pass, conflict);
      toast.success(t('secrets.restoreDialog.done', { added: r.added, replaced: r.replaced, skipped: r.skipped }));
      onDone();
      onClose();
    } catch (e) {
      toast.error(errText(e), { reported: false });
    } finally {
      setBusy(false);
    }
  };
  return (
    <Modal open onClose={onClose} title={t('secrets.restoreDialog.title')}>
      <form
        className="flex flex-col gap-3"
        onSubmit={(e) => {
          e.preventDefault();
          if (path && pass && !busy) void run();
        }}
      >
        <p className="text-sm text-text-secondary">{t('secrets.restoreDialog.body')}</p>
        <div className="flex min-w-0 items-center gap-2">
          <Button variant="outline" size="sm" onClick={() => void choose()}>
            <Icon name="folder" size={13} aria-hidden />
            {t('secrets.restoreDialog.choose')}
          </Button>
          {path && (
            <span dir="ltr" className="min-w-0 truncate font-mono text-xs text-text-muted" title={path}>
              {path}
            </span>
          )}
        </div>
        <Field label={t('secrets.restoreDialog.passphrase')}>
          <PasswordInput autoComplete="off" value={pass} onChange={(e) => setPass(e.target.value)} />
        </Field>
        <Field label={t('secrets.restoreDialog.conflict')} group>
          <SegmentedControl
            aria-label={t('secrets.restoreDialog.conflict')}
            value={conflict}
            onChange={setConflict}
            options={[
              { value: 'skip', label: t('secrets.restoreDialog.skip') },
              { value: 'replace', label: t('secrets.restoreDialog.replace') },
            ]}
          />
        </Field>
        <div className="flex justify-end gap-2 pt-1">
          <Button variant="ghost" onClick={onClose}>
            {t('common.cancel')}
          </Button>
          <Button variant="primary" type="submit" disabled={!path || !pass || busy}>
            {t('secrets.restoreDialog.apply')}
          </Button>
        </div>
      </form>
    </Modal>
  );
}
