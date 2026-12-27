import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { useNavigate } from 'react-router-dom';

import { Button, Callout, Checkbox, Field, FieldError, Hint, Input, NewDot, SegmentedControl, Section, Spinner } from '@/components/ui/primitives';
import { Dropdown } from '@/components/ui/Dropdown';
import { FrameworkLogo } from '@/components/FrameworkLogo';
import { Icon } from '@/components/Icon';
import { envkit } from '@/lib/envkit';
import { siteAuthority } from '@/lib/site-url';
import { useStore } from '@/lib/store';
import { usePrepareRun } from '@/lib/prepare-runs';
import { useSeenFeature } from '@/lib/seen-feature';
import { cn } from '@/lib/utils';
import { validateSiteName, validateStarterKit } from '@/lib/validate';
import {
  createSteps,
  isNotLaravelPlan,
  laravelDbHint,
  ownDbParams,
  parseStepLine,
  prepareSteps,
  stepStates,
  type LaravelCreatePlan,
  type LaravelCreateResult,
  type LaravelDb,
  type LaravelPreparePlan,
} from '@shared/laravel-setup';

// Official Laravel starter kits are plain Packagist packages, so the same
// `composer create-project` pipeline scaffolds them all; `default` is the
// classic laravel/laravel skeleton and `custom` takes a typed vendor/package.
export const LARAVEL_KIT_OPTIONS = [
  { id: 'default' as const, pkg: null, logo: 'laravel', label: null },
  { id: 'react' as const, pkg: 'laravel/react-starter-kit', logo: 'react', label: 'React' },
  { id: 'vue' as const, pkg: 'laravel/vue-starter-kit', logo: 'vue', label: 'Vue' },
  { id: 'livewire' as const, pkg: 'laravel/livewire-starter-kit', logo: 'livewire', label: 'Livewire' },
  { id: 'svelte' as const, pkg: 'laravel/svelte-starter-kit', logo: 'svelte', label: 'Svelte' },
  { id: 'custom' as const, pkg: null, logo: 'php', label: null },
];
export type LaravelKitId = (typeof LARAVEL_KIT_OPTIONS)[number]['id'];

/** The starter-kit tiles (radiogroup) shared by both Laravel dialogs. */
export function LaravelKitPicker({ value, onChange }: { value: LaravelKitId; onChange: (id: LaravelKitId) => void }) {
  const { t } = useTranslation();
  return (
    <div role="radiogroup" aria-label={t('sites.starterKit')} className="grid grid-cols-2 gap-2 sm:grid-cols-3">
      {LARAVEL_KIT_OPTIONS.map((opt) => {
        const selected = value === opt.id;
        const label =
          opt.id === 'default' ? t('sites.starterKitDefault') : opt.id === 'custom' ? t('sites.starterKitCustom') : opt.label;
        return (
          <button
            key={opt.id}
            type="button"
            role="radio"
            aria-checked={selected}
            onClick={() => onChange(opt.id)}
            className={cn(
              'flex flex-col items-center gap-2 rounded-lg border p-3 text-center transition-colors',
              selected ? 'border-primary bg-primary/10 ring-1 ring-primary/30' : 'border-border bg-surface/40 hover:border-foreground/20',
            )}
          >
            <FrameworkLogo id={opt.logo} size={24} title={label ?? opt.id} />
            <span className="text-2xs font-medium leading-tight text-foreground">{label}</span>
          </button>
        );
      })}
    </div>
  );
}

/** The step checklist with the live line under the active step (also Laravel for Rust's). */
export function StepList({
  steps,
  lines,
  end,
  labels = 'laravelSetup.steps',
}: {
  steps: string[];
  lines: string[];
  end: 'running' | 'done' | 'failed';
  /** The i18n prefix of the step labels. */
  labels?: string;
}) {
  const { t } = useTranslation();
  const states = stepStates(steps, lines, end);
  const lastText = [...lines].reverse().map((l) => parseStepLine(l).text).find((x) => x.trim() !== '') ?? '';
  return (
    <ol className="flex flex-col gap-1.5" aria-live="polite">
      {steps.map((s) => {
        const st = states[s];
        return (
          <li key={s} className="flex items-start gap-2 text-sm">
            <span className="mt-0.5 flex size-4 shrink-0 items-center justify-center">
              {st === 'active' ? (
                <Spinner />
              ) : st === 'done' ? (
                <Icon name="check" size={14} className="text-primary" />
              ) : st === 'failed' ? (
                <Icon name="levelError" size={14} className="text-danger" />
              ) : (
                <span className="size-1.5 rounded-full bg-text-muted/50" />
              )}
            </span>
            <span className="min-w-0">
              <span className={cn(st === 'pending' ? 'text-text-muted' : 'text-foreground')}>{t(`${labels}.${s}`)}</span>
              {st === 'active' && lastText && (
                <span className="block truncate font-mono text-xs text-text-secondary" title={lastText}>
                  {lastText}
                </span>
              )}
            </span>
          </li>
        );
      })}
    </ol>
  );
}

/** Follows a run's progress lines (envkit:sites:createProgress) while `active`. */
export function useProgressLines(active: boolean) {
  const [lines, setLines] = useState<string[]>([]);
  useEffect(() => {
    if (!active) return;
    setLines([]);
    return envkit.site.onCreateProgress((p) => setLines((l) => [...l, p.message]));
  }, [active]);
  return lines;
}

const DB_LABEL: Record<LaravelDb, string> = { mysql: 'laravelSetup.dbMysql', pgsql: 'laravelSetup.dbPgsql', sqlite: 'laravelSetup.dbSqlite' };

/**
 * Sites → New project → Laravel, one click (Rust app): one form, then a step checklist, then
 * "Your Laravel app is live" with Open site / Open in editor / Terminal. A failed run says
 * which step failed and offers Retry; the engine already rolled back what it made.
 */
export function LaravelCreateFlow({
  rootField,
  targetDir,
  setBusy,
  setDone,
  onCreated,
  onClose,
}: {
  rootField: ReactNode;
  targetDir?: string;
  setBusy: (busy: boolean) => void;
  /** The app is live: the dialog around it has nothing left to discard. */
  setDone?: (done: boolean) => void;
  onCreated: () => Promise<void> | void;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const { config } = useStore();
  const navigate = useNavigate();
  const [plan, setPlan] = useState<LaravelCreatePlan | null>(null);
  const [name, setName] = useState('');
  const [kit, setKit] = useState<LaravelKitId>('default');
  const [kitCustom, setKitCustom] = useState('');
  const [db, setDb] = useState<LaravelDb>('mysql');
  const [php, setPhp] = useState('');
  // "Use my own MySQL / MariaDB server": always offered with MySQL (EnvKit then installs and
  // starts no database server); on by default when another program already holds the MySQL
  // port and EnvKit's MariaDB isn't installed (installing it would only collide with that server).
  const [ownMysql, setOwnMysql] = useState(false);
  const [ownHost, setOwnHost] = useState('127.0.0.1');
  const [ownPort, setOwnPort] = useState('3306');
  const [ownUser, setOwnUser] = useState('root');
  const [ownPassword, setOwnPassword] = useState('');
  const [ownDatabase, setOwnDatabase] = useState('');
  // A new id: the option changed (offered without a detected server, host and database name).
  const ownMysqlSeen = useSeenFeature('feat-laravel-own-db');
  const [err, setErr] = useState<string | null>(null);
  const [phase, setPhase] = useState<'form' | 'running' | 'failed' | 'done'>('form');
  const [result, setResult] = useState<LaravelCreateResult | null>(null);
  const [cancelling, setCancelling] = useState(false);
  const opId = useRef<string | null>(null);
  const lines = useProgressLines(phase === 'running');
  useEffect(() => {
    setDone?.(phase === 'done');
    return () => setDone?.(false);
  }, [phase, setDone]);
  const seen = useSeenFeature('feat-laravel-one-click');

  useEffect(() => {
    seen.markSeen();
    let live = true;
    envkit.sitesActions
      .laravelCreatePlan?.()
      .then((p) => {
        if (!live) return;
        setPlan(p);
        setPhp(p.php.suggested ?? '');
        if (p.externalMysql) {
          setOwnPort(String(p.externalMysql.port));
          setOwnMysql(!p.databases.mysql.installed);
        }
      })
      .catch(() => undefined);
    return () => {
      live = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const starterKit = (): string | undefined =>
    kit === 'custom' ? kitCustom.trim() : (LARAVEL_KIT_OPTIONS.find((o) => o.id === kit)?.pkg ?? undefined);
  const steps = createSteps({ starterKit: kit !== 'default' });

  const run = async () => {
    const nameErr = validateSiteName(name);
    const kitErr = kit === 'custom' ? validateStarterKit(kitCustom) : null;
    if (nameErr || kitErr) {
      setErr(nameErr || kitErr);
      return;
    }
    const useOwn = db === 'mysql' && ownMysql;
    const own = useOwn ? ownDbParams({ host: ownHost, port: ownPort, user: ownUser, password: ownPassword, database: ownDatabase }) : null;
    if (own && !own.ok) {
      setErr(t(own.error === 'badPort' ? 'laravelSetup.ownMysqlBadPort' : own.error === 'badHost' ? 'ownDb.badHost' : 'ownDb.badDatabase'));
      return;
    }
    setErr(null);
    if (useOwn) ownMysqlSeen.markSeen();
    const id = crypto.randomUUID();
    opId.current = id;
    setCancelling(false);
    setPhase('running');
    setBusy(true);
    try {
      const res = await envkit.sitesActions.createLaravelApp!(name.trim(), {
          starterKit: starterKit(),
          database: db,
          php: php || undefined,
          externalDb: own?.ok ? own.value : undefined,
        }, targetDir, id);
      await onCreated();
      if (res.cancelled) {
        setPhase('form');
        return;
      }
      setResult(res.laravel);
      setPhase('done');
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
      setPhase('failed');
    } finally {
      opId.current = null;
      setBusy(false);
    }
  };

  const cancel = () => {
    if (!opId.current) return;
    setCancelling(true);
    void envkit.sitesActions.cancelCreate(opId.current).catch(() => setCancelling(false));
  };

  if (phase === 'done' && result) {
    return (
      <div className="flex flex-col gap-4">
        <Callout tone="success" title={t('laravelSetup.liveTitle')} role="status">
          {t('laravelSetup.liveBody', { url: result.url, php: result.php })}
        </Callout>
        {result.warnings.map((w) => (
          <Callout key={w} tone="warning">
            {w}
          </Callout>
        ))}
        <div className="flex flex-wrap justify-end gap-2">
          <Button type="button" onClick={() => void envkit.site.terminal(result.name)}>
            <Icon name="terminal" size={14} />
            <span>{t('laravelSetup.terminal')}</span>
          </Button>
          <Button type="button" onClick={() => void envkit.site.openInEditor(result.name)}>
            <Icon name="code" size={14} />
            <span>{t('laravelSetup.openEditor')}</span>
          </Button>
          <Button
            type="button"
            onClick={() => {
              onClose();
              navigate(`/sites/${encodeURIComponent(result.name)}`);
            }}
          >
            {t('laravelSetup.viewSite')}
          </Button>
          <Button type="button" variant="primary" onClick={() => void envkit.shell.openExternal(result.url)}>
            <Icon name="external" size={14} />
            <span>{t('laravelSetup.openSite')}</span>
          </Button>
        </div>
      </div>
    );
  }

  if (phase === 'running' || phase === 'failed') {
    return (
      <div className="flex flex-col gap-4">
        <StepList steps={steps} lines={lines} end={phase === 'failed' ? 'failed' : 'running'} />
        {phase === 'failed' && (
          <Callout tone="danger" title={t('laravelSetup.failedTitle')} role="alert">
            <span className="block break-words">{err}</span>
            <span className="mt-1 block text-text-secondary">{t('laravelSetup.rolledBack')}</span>
          </Callout>
        )}
        <div className="flex flex-wrap justify-end gap-2">
          {phase === 'failed' ? (
            <>
              <Button type="button" onClick={() => setPhase('form')}>
                {t('laravelSetup.back')}
              </Button>
              <Button type="button" variant="primary" onClick={() => void run()}>
                {t('laravelSetup.retry')}
              </Button>
            </>
          ) : (
            <Button type="button" variant="danger" onClick={cancel} disabled={cancelling}>
              {cancelling ? t('sites.cancellingProject') : t('sites.cancelCreate')}
            </Button>
          )}
        </div>
      </div>
    );
  }

  const dbState = plan?.databases[db];
  const host = siteAuthority(`${(name.trim() || 'my-app').toLowerCase()}.test`, config);
  const phpOptions = (plan?.php.installed ?? [])
    .slice()
    .reverse()
    .map((v) => ({
      value: v,
      label: v === plan?.php.suggested ? t('laravelSetup.phpRecommended', { version: v }) : t('laravelSetup.phpOption', { version: v }),
    }));
  return (
    <form
      className="flex flex-col gap-4"
      onSubmit={(e) => {
        e.preventDefault();
        void run();
      }}
    >
      <Field label={t('laravelSetup.name')}>
        <Input name="name" required placeholder="my-app" autoComplete="off" value={name} onChange={(e) => setName(e.target.value)} />
      </Field>
      <Field label={t('sites.starterKit')}>
        <LaravelKitPicker value={kit} onChange={setKit} />
      </Field>
      {kit === 'custom' && (
        <Field label={t('sites.starterKitCustomLabel')}>
          <Input value={kitCustom} onChange={(e) => setKitCustom(e.target.value)} placeholder="vendor/package" autoComplete="off" spellCheck={false} />
        </Field>
      )}
      {kit !== 'default' && plan && !plan.node && <Hint className="text-xs">{t('laravelSetup.nodeKit')}</Hint>}
      <Field label={t('laravelSetup.database')}>
        <SegmentedControl<LaravelDb>
          aria-label={t('laravelSetup.database')}
          value={db}
          onChange={setDb}
          options={(['mysql', 'pgsql', 'sqlite'] as const).map((d) => ({ value: d, label: t(DB_LABEL[d]) }))}
        />
      </Field>
      {db === 'mysql' && plan && (
        <div className="flex flex-col gap-3 rounded-lg border border-border p-3">
          <label className="flex items-start gap-2 text-sm">
            <Checkbox className="mt-0.5" checked={ownMysql} onChange={(e) => setOwnMysql(e.target.checked)} />
            <span>
              <span className="inline-flex items-center gap-1.5">
                {plan.externalMysql ? t('laravelSetup.ownMysql', { port: plan.externalMysql.port }) : t('ownDb.label')}
                {!ownMysqlSeen.seen && <NewDot title={t('nav.newFeature')} />}
              </span>
              <span className="block text-xs text-text-muted">
                {plan.externalMysql
                  ? t('laravelSetup.ownMysqlFound', { program: plan.externalMysql.program ?? 'MySQL', port: plan.externalMysql.port })
                  : t('ownDb.body')}
              </span>
            </span>
          </label>
          {ownMysql && (
            <>
              <div className="grid gap-3 sm:grid-cols-2">
                <Field label={t('ownDb.host')}>
                  <Input dir="ltr" value={ownHost} onChange={(e) => setOwnHost(e.target.value)} autoComplete="off" spellCheck={false} />
                </Field>
                <Field label={t('laravelSetup.ownMysqlPort')}>
                  <Input dir="ltr" inputMode="numeric" value={ownPort} onChange={(e) => setOwnPort(e.target.value)} autoComplete="off" />
                </Field>
                <Field label={t('laravelSetup.ownMysqlUser')}>
                  <Input dir="ltr" value={ownUser} onChange={(e) => setOwnUser(e.target.value)} autoComplete="off" spellCheck={false} />
                </Field>
                <Field label={t('laravelSetup.ownMysqlPassword')}>
                  <Input dir="ltr" type="password" value={ownPassword} onChange={(e) => setOwnPassword(e.target.value)} autoComplete="new-password" />
                </Field>
                <Field label={t('ownDb.database')}>
                  <Input dir="ltr" value={ownDatabase} onChange={(e) => setOwnDatabase(e.target.value)} autoComplete="off" spellCheck={false} placeholder={name.trim() ? name.trim().toLowerCase().replace(/[^a-z0-9]+/g, '_').replace(/^_+|_+$/g, '') : 'my_app'} />
                </Field>
              </div>
              <Hint className="text-xs">{t('ownDb.createYourself')}</Hint>
            </>
          )}
        </div>
      )}
      {(() => {
        const hint = laravelDbHint({ db, state: dbState, ownMysql, externalMysql: plan?.externalMysql });
        if (!hint) return null;
        const vars = { db: t(DB_LABEL[db]), program: plan?.externalMysql?.program ?? 'MySQL', port: plan?.externalMysql?.port };
        return <Hint className="text-xs">{t(`laravelSetup.${hint}`, vars)}</Hint>;
      })()}
      <Field label={t('laravelSetup.php')}>
        {plan && plan.php.willInstall ? (
          <Hint className="text-xs">{t('laravelSetup.phpWillInstall')}</Hint>
        ) : (
          <Dropdown value={php} options={phpOptions} onChange={setPhp} ariaLabel={t('laravelSetup.php')} disabled={!plan} />
        )}
      </Field>
      {rootField}
      <p className="text-xs text-text-muted">{t('laravelSetup.whatHappens', { host })}</p>
      {err && <FieldError>{err}</FieldError>}
      <div className="flex flex-wrap justify-end gap-2">
        <Button type="button" onClick={onClose}>
          {t('common.cancel')}
        </Button>
        <Button type="submit" variant="primary">
          {t('laravelSetup.create')}
        </Button>
      </div>
    </form>
  );
}

/**
 * Site → Prepare Laravel (Rust app): what it would do (composer install, .env from
 * .env.example, the .env changes it asks about, APP_KEY, the database, migrate on request,
 * storage:link), then the same step checklist. `compact`: the Overview card, shown only while
 * the project needs something.
 */
export function LaravelPrepareSection({ name, compact = false, onPrepared }: { name: string; compact?: boolean; onPrepared?: () => void }) {
  const { t } = useTranslation();
  const [plan, setPlan] = useState<LaravelPreparePlan | null>(null);
  const [planErr, setPlanErr] = useState<string | null>(null);
  // An `artisan` file without laravel/framework in composer.json: the page calls it Laravel,
  // Prepare can't handle it. Said calmly instead of failing.
  const [notLaravel, setNotLaravel] = useState(false);
  const [open, setOpen] = useState(false);
  const [setEnv, setSetEnv] = useState(false);
  const [migrate, setMigrate] = useState(false);
  // Kept across tabs and pages: the engine goes on when this section leaves the screen.
  const { run: prepare, start, retry, dismiss } = usePrepareRun(`php:${name}`, onPrepared);
  const { phase, error: err, lines } = prepare;
  const seen = useSeenFeature('feat-laravel-prepare');

  const load = useCallback(() => {
    setPlanErr(null);
    envkit.sitesActions
      .laravelPreparePlan?.(name)
      .then((p) => {
        setNotLaravel(isNotLaravelPlan(p));
        setPlan(isNotLaravelPlan(p) ? null : p);
      })
      .catch((e: unknown) => setPlanErr(e instanceof Error ? e.message : String(e)));
  }, [name]);
  useEffect(load, [load]);

  if (!envkit.sitesActions.laravelPreparePlan) return null;
  const needs = !!plan && (plan.composerInstall || !plan.envExists || plan.keyGenerate || (!!plan.database.service && plan.database.exists === false));
  if (compact && phase === 'plan' && (!needs || planErr)) return null;
  if (notLaravel) {
    return (
      <Section title={t('laravelSetup.prepareTitle')}>
        <Hint>{t('laravelSetup.prepareNotLaravel')}</Hint>
      </Section>
    );
  }

  const answers = { setEnv, migrate };
  const steps = plan ? prepareSteps(plan, answers) : [];
  const run = () => start(steps, () => envkit.sitesActions.laravelPrepare!(name, answers));
  const close = () => {
    setOpen(false);
    dismiss();
    load();
  };
  const dbServer = plan?.database.service === 'postgres' ? t('laravelSetup.dbPgsql') : t('laravelSetup.dbMysql');

  const body = phase === 'plan' && !plan ? (
    planErr ? <FieldError>{planErr}</FieldError> : <Hint>{t('laravelSetup.prepareLoading')}</Hint>
  ) : phase === 'plan' && plan ? (
    <div className="flex flex-col gap-3">
      <ul className="flex flex-col gap-2 text-sm text-foreground">
        {plan.composerInstall && <li>{t('laravelSetup.planComposer')}</li>}
        {!plan.envExists && <li>{t('laravelSetup.planEnvCreate')}</li>}
        {plan.keyGenerate && <li>{t('laravelSetup.planKey')}</li>}
        {plan.database.service && plan.database.name && (
          <li>
            {plan.database.exists
              ? t('laravelSetup.planDbExists', { db: plan.database.name })
              : t('laravelSetup.planDb', { db: plan.database.name, server: dbServer })}
          </li>
        )}
        {plan.storageLink && <li>{t('laravelSetup.planStorage')}</li>}
        {plan.php.current && (
          <li className="text-text-secondary">
            {t('laravelSetup.planPhp', { php: plan.php.suggested ?? plan.php.current, constraint: plan.php.constraint ?? '*' })}
          </li>
        )}
      </ul>
      {plan.envExists && plan.envChanges.length > 0 && (
        <div className="flex flex-col gap-2">
          <Hint className="text-xs">{t('laravelSetup.planEnvChanges')}</Hint>
          <table className="w-full text-xs">
            <tbody>
              {plan.envChanges.map((c) => (
                <tr key={c.key} className="border-t border-border/60">
                  <td className="py-1 pe-2 font-mono text-foreground">{c.key}</td>
                  <td className="py-1 pe-2 font-mono text-text-muted" dir="ltr">
                    {c.current === null ? t('laravelSetup.notSet') : c.current === '' ? t('laravelSetup.empty') : c.current}
                  </td>
                  <td className="py-1 font-mono text-foreground" dir="ltr">
                    → {c.value === '' ? t('laravelSetup.empty') : c.value}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
          <label className="flex items-center gap-2 text-sm">
            <Checkbox checked={setEnv} onChange={(e) => setSetEnv(e.target.checked)} />
            {t('laravelSetup.planEnvApply')}
          </label>
        </div>
      )}
      {plan.envExists && plan.envChanges.length === 0 && <Hint className="text-xs">{t('laravelSetup.planEnvKeep')}</Hint>}
      <label className="flex items-start gap-2 text-sm">
        <Checkbox className="mt-0.5" checked={migrate} onChange={(e) => setMigrate(e.target.checked)} />
        <span>
          {t('laravelSetup.planMigrate')}
          <span className="block text-xs text-text-muted">{t('laravelSetup.planMigrateHint', { db: plan.database.name ?? 'SQLite' })}</span>
        </span>
      </label>
      <div className="flex flex-wrap justify-end gap-2">
        <Button type="button" onClick={close}>
          {t('common.cancel')}
        </Button>
        <Button type="button" variant="primary" onClick={() => void run()} disabled={steps.length === 0}>
          {t('laravelSetup.run')}
        </Button>
      </div>
    </div>
  ) : (
    <div className="flex flex-col gap-4">
      <StepList steps={prepare.steps} lines={lines} end={phase === 'done' ? 'done' : phase === 'failed' ? 'failed' : 'running'} />
      {phase === 'failed' && (
        <Callout tone="danger" title={t('laravelSetup.failedTitle')} role="alert">
          <span className="block break-words">{err}</span>
          <span className="mt-1 block text-text-secondary">{t('laravelSetup.prepareRolledBack')}</span>
        </Callout>
      )}
      {phase === 'done' && (
        <Callout tone="success" title={t('laravelSetup.preparedTitle')} role="status">
          {t('laravelSetup.preparedBody')}
        </Callout>
      )}
      {phase !== 'running' && (
        <div className="flex flex-wrap justify-end gap-2">
          {phase === 'failed' && (
            <Button type="button" variant="primary" onClick={() => void retry()}>
              {t('laravelSetup.retry')}
            </Button>
          )}
          <Button type="button" onClick={close}>
            {t('laravelSetup.close')}
          </Button>
        </div>
      )}
    </div>
  );

  return (
    <Section
      title={
        <span className="inline-flex items-center gap-2">
          {t('laravelSetup.prepareTitle')}
          {!seen.seen && <NewDot title={t('nav.newFeature')} />}
        </span>
      }
      actions={
        !open && phase === 'plan' && plan ? (
          <Button
            variant={needs ? 'primary' : 'ghost'}
            size="sm"
            onClick={() => {
              seen.markSeen();
              setOpen(true);
            }}
          >
            <Icon name="check" size={14} />
            <span>{t('laravelSetup.prepareOpen')}</span>
          </Button>
        ) : undefined
      }
    >
      {open || phase !== 'plan' ? body : <Hint>{needs ? t('laravelSetup.prepareNeeded') : t('laravelSetup.prepareHint')}</Hint>}
    </Section>
  );
}
