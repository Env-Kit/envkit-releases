import { useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { useNavigate } from 'react-router-dom';

import { Badge, Button, Callout, Checkbox, Field, FieldError, Hint, IconButton, Input, NewDot, ProgressBar, Section } from '@/components/ui/primitives';
import { Icon, type IconName } from '@/components/Icon';
import { ServiceLogo } from '@/components/ServiceLogo';
import { StepList, useProgressLines } from '@/components/LaravelSetup';
import { envkit } from '@/lib/envkit';
import { siteAuthority } from '@/lib/site-url';
import { useStore } from '@/lib/store';
import { filterRoutes, methodTone, parseRustRoutes, shownMethods, type RustRoute } from '@/lib/laravel-rust-routes';
import { openDevServerLog } from '@/lib/logs-helpers';
import { usePrepareRun } from '@/lib/prepare-runs';
import { useSeenFeature } from '@/lib/seen-feature';
import { stepLog, stepProgress } from '@/lib/step-progress';
import { cn } from '@/lib/utils';
import { copyText } from '@/lib/clipboard';
import { validateSiteName } from '@/lib/validate';
import type { LaravelDb } from '@shared/laravel-setup';
import {
  rustCreateSteps,
  prepareButton,
  rustPrepareNeeded,
  rustPrepareSteps,
  type BuildToolsStatus,
  type LaravelRustAction,
  type LaravelRustCreatePlan,
  type LaravelRustCreateResult,
  type LaravelRustPreparePlan,
} from '@shared/laravel-rust';
import {
  goCreateSteps,
  goPrepareNeeded,
  goPrepareSteps,
  type LaravelGoCreatePlan,
  type LaravelGoCreateResult,
  type LaravelGoPreparePlan,
} from '@shared/laravel-go';

/**
 * Laravel for Rust and Laravel for Go (both beta) share one create dialog and one Site panel:
 * the same laravel CLI flow (`laravel new --rust|--go`, `laravel dev`), only the toolchain, the
 * step list and some copy differ. Copy that is the same lives under `laravelRust.*`; what is
 * language-specific comes from the language's own namespace (`laravelGo.*` for Go).
 */
export type LaravelLang = 'rust' | 'go';

type CreatePlan = LaravelRustCreatePlan | LaravelGoCreatePlan;
type CreateResult = LaravelRustCreateResult | LaravelGoCreateResult;
type PreparePlan = LaravelRustPreparePlan | LaravelGoPreparePlan;

interface LangSpec {
  /** i18n namespace for the language-specific copy. */
  ns: 'laravelRust' | 'laravelGo';
  runtime: 'Rust' | 'Go';
  found: string;
  willInstall: string;
  planRuntime: string;
  seenCreate: string;
  seenSite: string;
  defaultDb: LaravelDb;
  dbOrder: LaravelDb[];
}

const LANGS: Record<LaravelLang, LangSpec> = {
  rust: {
    ns: 'laravelRust',
    runtime: 'Rust',
    found: 'laravelRust.rustFound',
    willInstall: 'laravelRust.rustWillInstall',
    planRuntime: 'laravelRust.planRust',
    seenCreate: 'feat-laravel-rust',
    seenSite: 'feat-laravel-rust-site',
    defaultDb: 'sqlite',
    dbOrder: ['sqlite', 'pgsql', 'mysql'],
  },
  // The Go starter ships on Postgres; keeping it skips `go mod tidy`.
  go: {
    ns: 'laravelGo',
    runtime: 'Go',
    found: 'laravelGo.goFound',
    willInstall: 'laravelGo.goWillInstall',
    planRuntime: 'laravelGo.planGo',
    seenCreate: 'feat-laravel-go',
    seenSite: 'feat-laravel-go-site',
    defaultDb: 'pgsql',
    dbOrder: ['pgsql', 'mysql', 'sqlite'],
  },
};

/** The language's runtime in a create or prepare plan (Rust's toolchain or Go). */
function runtimeOf(plan: CreatePlan | PreparePlan): { found: boolean; version: string | null; min?: string } {
  return 'rust' in plan ? plan.rust : plan.go;
}

/** The language's ops, with Go's results in the same shape as Rust's. */
function opsFor(lang: LaravelLang) {
  const a = envkit.sitesActions;
  if (lang === 'go')
    return {
      createPlan: a.laravelGoCreatePlan as (() => Promise<CreatePlan>) | undefined,
      create: async (name: string, db: LaravelDb, targetDir: string | undefined, opId: string): Promise<CreateResult | null> => {
        const r = await a.createLaravelGo!(name, { database: db }, targetDir, opId);
        return r.cancelled ? null : r.laravelGo;
      },
      preparePlan: a.laravelGoPreparePlan as ((name: string) => Promise<PreparePlan>) | undefined,
      prepare: a.laravelGoPrepare,
      run: a.laravelGoRun,
      createSteps: goCreateSteps as () => string[],
      prepareSteps: (p: PreparePlan, answers: { setEnv: boolean; migrate: boolean }): string[] => goPrepareSteps(p as LaravelGoPreparePlan, answers),
      prepareNeeded: (p: PreparePlan) => goPrepareNeeded(p as LaravelGoPreparePlan),
    };
  return {
    createPlan: a.laravelRustCreatePlan as (() => Promise<CreatePlan>) | undefined,
    create: async (name: string, db: LaravelDb, targetDir: string | undefined, opId: string): Promise<CreateResult | null> => {
      const r = await a.createLaravelRust!(name, { database: db }, targetDir, opId);
      return r.cancelled ? null : r.laravelRust;
    },
    preparePlan: a.laravelRustPreparePlan as ((name: string) => Promise<PreparePlan>) | undefined,
    prepare: a.laravelRustPrepare,
    run: a.laravelRustRun,
    createSteps: rustCreateSteps as () => string[],
    prepareSteps: (p: PreparePlan, answers: { setEnv: boolean; migrate: boolean }): string[] => rustPrepareSteps(p as LaravelRustPreparePlan, answers),
    prepareNeeded: (p: PreparePlan) => rustPrepareNeeded(p as LaravelRustPreparePlan),
  };
}

const DB_LABEL: Record<LaravelDb, string> = { pgsql: 'laravelSetup.dbPgsql', mysql: 'laravelSetup.dbMysql', sqlite: 'laravelSetup.dbSqlite' };

/** "Beta" beside the name: the framework itself is a 0.x beta. */
export function BetaBadge() {
  const { t } = useTranslation();
  return (
    <Badge tone="accent" className="px-1.5 py-0 text-2xs">
      {t('laravelRust.beta')}
    </Badge>
  );
}

/** What the build tools step will do here (Windows: EnvKit's MinGW-w64; macOS: Apple's tools). */
function BuildToolsLine({ status }: { status: BuildToolsStatus }) {
  const { t } = useTranslation();
  if (status.installed) return <li>{t('laravelRust.buildToolsReady', { name: status.label })}</li>;
  if (status.kind === 'mingw')
    return <li>{t('laravelRust.buildToolsWillInstall', { download: status.downloadMb, disk: ((status.diskMb ?? 0) / 1000).toFixed(1) })}</li>;
  if (status.kind === 'xcode') return <li className="text-warning">{t('laravelRust.buildToolsXcode')}</li>;
  return <li className="text-warning">{status.hint}</li>;
}

/** A ready / to-install chip: brand name + version, the full sentence on hover. */
function ReadyChip({ ready, label, title }: { ready: boolean; label: string; title: string }) {
  return (
    <span
      title={title}
      className={cn(
        'inline-flex items-center gap-1 rounded-full border px-2 py-0.5 text-2xs font-medium',
        ready ? 'border-success/30 bg-success/8 text-success' : 'border-border bg-surface/50 text-text-secondary',
      )}
    >
      <Icon name={ready ? 'check' : 'download'} size={11} aria-hidden />
      {label}
    </span>
  );
}

/**
 * What the app needs (Rust, the Laravel CLI, build tools, Node) as a row of chips: green when
 * ready, a download mark when the create installs it. Only what will be installed is spelt out.
 */
function Toolchain({ plan, spec }: { plan: CreatePlan; spec: LangSpec }) {
  const { t } = useTranslation();
  const bt = 'buildTools' in plan && plan.buildTools.needed && plan.buildTools.status.installed !== null ? plan.buildTools.status : null;
  const rt = runtimeOf(plan);
  const rustSentence = rt.found ? t(spec.found, { version: rt.version }) : t(spec.willInstall, { min: rt.min });
  const cliSentence = plan.cli.found ? t('laravelRust.cliFound') : t('laravelRust.cliWillInstall', { version: plan.cli.version });
  return (
    <div className="flex flex-col gap-1.5">
      <div className="flex flex-wrap items-center gap-1.5">
        <ReadyChip ready={rt.found} label={rt.found ? `${spec.runtime} ${rt.version}` : `${spec.runtime} ${rt.min}+`} title={rustSentence} />
        <ReadyChip ready={plan.cli.found} label="Laravel CLI" title={cliSentence} />
        {bt && <ReadyChip ready={bt.installed === true} label={bt.label} title={bt.installed ? t('laravelRust.buildToolsReady', { name: bt.label }) : ''} />}
        <ReadyChip ready={plan.node} label="Node.js" title={plan.node ? 'Node.js' : t('laravelRust.nodeWillInstall')} />
      </div>
      {(!rt.found || !plan.cli.found || (bt && !bt.installed) || !plan.node) && (
        <ul className="flex flex-col gap-0.5 text-2xs text-text-muted">
          {!rt.found && <li>{rustSentence}</li>}
          {!plan.cli.found && <li>{cliSentence}</li>}
          {bt && !bt.installed && <BuildToolsLine status={bt} />}
          {!plan.node && <li>{t('laravelRust.nodeWillInstall')}</li>}
        </ul>
      )}
    </div>
  );
}

/** The database choices; each language lists its default first (Rust: SQLite, Go: Postgres). */
const DB_INFO: Record<LaravelDb, { logo: string; hint: string }> = {
  sqlite: { logo: 'sqlite', hint: 'laravelRust.dbSqliteHint' },
  pgsql: { logo: 'postgres', hint: 'laravelRust.dbPgsqlHint' },
  mysql: { logo: 'mysql', hint: 'laravelRust.dbMysqlHint' },
};
const dbOptions = (spec: LangSpec) =>
  spec.dbOrder.map((id) => ({
    id,
    logo: DB_INFO[id].logo,
    hint: spec.ns === 'laravelGo' && id !== 'mysql' ? `laravelGo.db${id === 'sqlite' ? 'Sqlite' : 'Pgsql'}Hint` : DB_INFO[id].hint,
  }));

/** The database tiles with each engine's logo (a radiogroup: arrow keys move, RTL-aware). */
function DbPicker({ value, onChange, label, spec }: { value: LaravelDb; onChange: (db: LaravelDb) => void; label: string; spec: LangSpec }) {
  const { t } = useTranslation();
  const DB_OPTIONS = dbOptions(spec);
  const ref = useRef<HTMLDivElement>(null);
  const pick = (i: number) => {
    const n = DB_OPTIONS.length;
    const opt = DB_OPTIONS[((i % n) + n) % n];
    onChange(opt.id);
    ref.current?.querySelector<HTMLButtonElement>(`[data-db="${opt.id}"]`)?.focus();
  };
  const onKeyDown = (e: KeyboardEvent<HTMLButtonElement>, i: number) => {
    const rtl = document.documentElement.dir === 'rtl';
    if (e.key === (rtl ? 'ArrowLeft' : 'ArrowRight') || e.key === 'ArrowDown') pick(i + 1);
    else if (e.key === (rtl ? 'ArrowRight' : 'ArrowLeft') || e.key === 'ArrowUp') pick(i - 1);
    else if (e.key === 'Home') pick(0);
    else if (e.key === 'End') pick(DB_OPTIONS.length - 1);
    else return;
    e.preventDefault();
  };
  return (
    <div ref={ref} role="radiogroup" aria-label={label} className="grid grid-cols-3 gap-2">
      {DB_OPTIONS.map((opt, i) => {
        const selected = value === opt.id;
        return (
          <button
            key={opt.id}
            type="button"
            role="radio"
            data-db={opt.id}
            aria-checked={selected}
            tabIndex={selected ? 0 : -1}
            onClick={() => onChange(opt.id)}
            onKeyDown={(e) => onKeyDown(e, i)}
            className={cn(
              'relative flex flex-col items-center gap-1.5 rounded-lg border px-2 pb-2.5 pt-3 text-center transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60',
              selected ? 'border-primary bg-primary/8 ring-1 ring-primary/30' : 'border-border hover:border-foreground/20 hover:bg-surface/40',
            )}
          >
            <span className="flex size-9 items-center justify-center rounded-lg bg-surface-raised/70" aria-hidden>
              <ServiceLogo id={opt.logo} size={22} />
            </span>
            <span className="whitespace-nowrap text-[13px] font-medium leading-tight text-foreground">{t(DB_LABEL[opt.id])}</span>
            <span className="text-2xs leading-snug text-text-muted">{t(opt.hint)}</span>
            {selected && (
              <span className="absolute end-1.5 top-1.5 grid size-4 place-items-center rounded-full bg-primary text-primary-foreground" aria-hidden>
                <Icon name="check" size={10} />
              </span>
            )}
          </button>
        );
      })}
    </div>
  );
}

/** A log line's colour by meaning (warnings amber, errors red, the rest dim). */
function lineTone(text: string): string {
  if (/\berror\b|\bfailed\b|\bpanicked\b/i.test(text)) return 'text-danger';
  if (/\bwarning\b/i.test(text)) return 'text-warning';
  return 'text-text-secondary';
}

/**
 * A long run's progress: "Step x of y" with the running step's name and a determinate bar, the
 * step checklist, and the live output (cargo, npm, laravel new…) in a log that folds open on
 * demand and stays open when the run fails. The log follows new lines while scrolled to its end.
 */
function RunProgress({ steps, lines, end, labels }: { steps: string[]; lines: string[]; end: 'running' | 'done' | 'failed'; labels: string }) {
  const STEP_LABELS = labels;
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const logId = useId();
  const box = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  const p = stepProgress(steps, lines, end);
  const log = useMemo(() => stepLog(lines), [lines]);
  const shown = open || end === 'failed';
  useLayoutEffect(() => {
    const el = box.current;
    if (el && shown && stick.current) el.scrollTop = el.scrollHeight;
  }, [log, shown]);
  const current = p.active ?? (end === 'done' ? steps[steps.length - 1] : steps[0]);
  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-col gap-2">
        <div className="flex items-baseline justify-between gap-3 text-sm">
          <span className="min-w-0 truncate font-medium text-foreground">
            {t('laravelRust.stepOf', { current: p.current, total: p.total, step: current ? t(`${STEP_LABELS}.${current}`) : '' })}
          </span>
          <span className="shrink-0 font-mono text-xs tabular-nums text-text-secondary">{Math.round(p.percent)}%</span>
        </div>
        <ProgressBar percent={p.percent} trackClassName={end === 'failed' ? 'bg-danger' : undefined} />
      </div>
      <StepList steps={steps} lines={lines} end={end} labels={STEP_LABELS} />
      <div className="flex flex-col gap-2">
        {end !== 'failed' && (
          <Button size="sm" className="self-start" aria-expanded={shown} aria-controls={logId} onClick={() => setOpen((o) => !o)}>
            <Icon name="chevronDown" size={14} className={cn('transition-transform duration-150 motion-reduce:transition-none', !shown && '-rotate-90 rtl:rotate-90')} />
            <span>{shown ? t('laravelRust.hideOutput') : t('laravelRust.showOutput')}</span>
            {log.length > 0 && (
              <Badge tone="muted" count>
                {log.length}
              </Badge>
            )}
          </Button>
        )}
        {shown && (
          <div
            id={logId}
            ref={box}
            role="log"
            aria-label={t('laravelRust.outputLabel')}
            tabIndex={0}
            onScroll={(e) => {
              const el = e.currentTarget;
              stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 24;
            }}
            className="max-h-56 overflow-auto rounded-lg border border-border bg-background/60 p-2.5 font-mono text-2xs leading-relaxed focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
            dir="ltr"
          >
            {log.length === 0 ? (
              <p className="text-text-muted">{t('laravelRust.outputEmpty')}</p>
            ) : (
              log.map((l, i) => (
                <div key={i}>
                  {l.step && l.step !== log[i - 1]?.step && (
                    <div className="mb-0.5 mt-2 font-semibold text-primary first:mt-0">{t(`${STEP_LABELS}.${l.step}`, { defaultValue: l.step })}</div>
                  )}
                  <div className={cn('whitespace-pre-wrap break-words', lineTone(l.text))}>{l.text}</div>
                </div>
              ))
            )}
          </div>
        )}
      </div>
    </div>
  );
}

const ACTIONS: { id: LaravelRustAction; icon: IconName; label: string }[] = [
  { id: 'migrate', icon: 'navDatabases', label: 'laravelRust.migrate' },
  { id: 'routes', icon: 'link', label: 'laravelRust.routes' },
  { id: 'build', icon: 'box', label: 'laravelRust.buildRelease' },
];

/** `route:list` as a table: method badges, the URI in mono (its domain before it), the handler. */
function RouteTable({ routes }: { routes: RustRoute[] }) {
  const { t } = useTranslation();
  const [q, setQ] = useState('');
  const [copied, setCopied] = useState(false);
  const rows = filterRoutes(routes, q);
  if (routes.length === 0) return <Hint className="text-xs">{t('laravelRust.routesEmpty')}</Hint>;
  // Plain text, one route per line, the way `route:list` prints it: paste-able anywhere.
  const copyAll = async () => {
    const text = rows
      .map((r) => [r.methods.join('|'), `${r.domain ?? ''}${r.uri}`, r.handler, r.middleware.join(', ')].filter(Boolean).join('  '))
      .join('\n');
    if (await copyText(text)) {
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1500);
    }
  };
  return (
    <div className="flex flex-col gap-2">
      <div className="flex items-center gap-2">
      {routes.length > 8 && (
        <div className="relative max-w-xs flex-1">
          <Icon name="search" size={14} className="pointer-events-none absolute start-2.5 top-1/2 -translate-y-1/2 text-text-muted" aria-hidden />
          <Input
            controlSize="sm"
            className="ps-8"
            type="search"
            aria-label={t('laravelRust.routesFilter')}
            placeholder={t('laravelRust.routesFilter')}
            value={q}
            onChange={(e) => setQ(e.target.value)}
          />
        </div>
      )}
        <Button size="sm" variant="ghost" className="ms-auto" onClick={() => void copyAll()}>
          <Icon name={copied ? 'check' : 'copy'} size={14} />
          <span>{copied ? t('laravelRust.routesCopied') : t('laravelRust.routesCopy')}</span>
        </Button>
      </div>
      <div className="selectable max-h-80 overflow-auto rounded-lg border border-border">
        <table className="w-full table-fixed border-collapse text-xs">
          <colgroup>
            <col className="w-24" />
            <col className="w-[30%]" />
            <col />
          </colgroup>
          <thead className="sticky top-0 bg-surface text-start text-text-secondary">
            <tr>
              <th scope="col" className="whitespace-nowrap px-3 py-2 text-start font-medium">
                {t('laravelRust.colMethod')}
              </th>
              <th scope="col" className="px-3 py-2 text-start font-medium">
                {t('laravelRust.colUri')}
              </th>
              <th scope="col" className="px-3 py-2 text-start font-medium">
                {t('laravelRust.colHandler')}
              </th>
            </tr>
          </thead>
          <tbody>
            {rows.map((r, i) => (
              <tr key={`${r.methods.join('|')} ${r.domain ?? ''}${r.uri} ${i}`} className="border-t border-border/60 align-top hover:bg-surface-raised/40">
                <td className="px-3 py-2">
                  <span className="flex flex-wrap gap-1" title={r.methods.join(' | ')}>
                    {shownMethods(r.methods).map((m) => (
                      <Badge key={m} tone={methodTone(m)} className="px-1.5 py-0 font-mono text-2xs">
                        {m}
                      </Badge>
                    ))}
                  </span>
                </td>
                <td className="break-all px-3 py-2 font-mono text-foreground" dir="ltr">
                  {r.domain && <span className="text-text-muted">{r.domain}</span>}
                  {r.uri}
                </td>
                <td className="break-all px-3 py-2 font-mono text-text-secondary" dir="ltr">
                  {r.handler}
                  {r.middleware.length > 0 && (
                    <span className="mt-1 flex flex-col gap-0.5 text-text-muted">
                      {r.middleware.map((m) => (
                        <span key={m} className="break-all">
                          {m}
                        </span>
                      ))}
                    </span>
                  )}
                </td>
              </tr>
            ))}
            {rows.length === 0 && (
              <tr className="border-t border-border/60">
                <td colSpan={3} className="px-3 py-3 text-text-muted">
                  {t('laravelRust.routesNone')}
                </td>
              </tr>
            )}
          </tbody>
        </table>
      </div>
    </div>
  );
}

/**
 * Sites → New project → Laravel (Rust): one form (name, database), then the step checklist
 * (the first build is its own step, with honest timing text), then "Your Laravel (Rust) app is
 * live". A failed run names the step; the engine already rolled back what it made.
 */
export function LaravelRustCreateFlow({
  lang = 'rust',
  rootField,
  targetDir,
  setBusy,
  setDone,
  onCreated,
  onClose,
}: {
  lang?: LaravelLang;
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
  const spec = LANGS[lang];
  const ops = opsFor(lang);
  const ns = spec.ns;
  const [plan, setPlan] = useState<CreatePlan | null>(null);
  const [name, setName] = useState('');
  const [db, setDb] = useState<LaravelDb>(spec.defaultDb);
  const [err, setErr] = useState<string | null>(null);
  const [phase, setPhase] = useState<'form' | 'running' | 'failed' | 'done'>('form');
  const [result, setResult] = useState<CreateResult | null>(null);
  const [cancelling, setCancelling] = useState(false);
  const opId = useRef<string | null>(null);
  const lines = useProgressLines(phase === 'running');
  useEffect(() => {
    setDone?.(phase === 'done');
    return () => setDone?.(false);
  }, [phase, setDone]);
  const seen = useSeenFeature(spec.seenCreate);

  useEffect(() => {
    seen.markSeen();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Read again on every return to the form: a failed run may have installed Go, the CLI or Node.
  const onForm = phase === 'form';
  useEffect(() => {
    if (!onForm) return;
    let live = true;
    ops
      .createPlan?.()
      .then((p) => {
        if (live) setPlan(p);
      })
      .catch(() => undefined);
    return () => {
      live = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [onForm]);

  const steps = ops.createSteps();
  const run = async () => {
    const nameErr = validateSiteName(name);
    if (nameErr) {
      setErr(nameErr);
      return;
    }
    setErr(null);
    const id = crypto.randomUUID();
    opId.current = id;
    setCancelling(false);
    setPhase('running');
    setBusy(true);
    try {
      const res = await ops.create(name.trim(), db, targetDir, id);
      await onCreated();
      if (!res) {
        setPhase('form');
        return;
      }
      setResult(res);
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
        <Callout tone="success" title={t(`${ns}.liveTitle`)} role="status">
          {t(`${ns}.liveBody`, { url: result.url, rust: 'rust' in result ? result.rust : '', go: 'go' in result ? result.go : '' })}
          <span className="mt-1 block text-text-secondary">
            {t(`${ns}.liveTimes`, { create: result.createSeconds, build: result.buildSeconds })}
          </span>
        </Callout>
        <Hint className="text-xs">{t(`${ns}.mailNote`)}</Hint>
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
            <Icon name="navSites" size={14} />
            <span>{t('laravelSetup.viewSite')}</span>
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
        {phase === 'running' && <Hint className="text-xs">{t(`${ns}.firstBuild`)}</Hint>}
        <RunProgress steps={steps} lines={lines} end={phase === 'failed' ? 'failed' : 'running'} labels={`${ns}.steps`} />
        {phase === 'failed' && (
          <Callout tone="danger" title={t('laravelSetup.failedTitle')} role="alert">
            <span className="block whitespace-pre-wrap break-words">{err}</span>
            <span className="mt-1 block text-text-secondary">{t('laravelSetup.rolledBack')}</span>
          </Callout>
        )}
        <div className="flex flex-wrap justify-end gap-2">
          {phase === 'failed' ? (
            <>
              <Button type="button" onClick={() => setPhase('form')}>
                <Icon name="chevronLeft" size={14} className="rtl:rotate-180" />
                <span>{t('laravelSetup.back')}</span>
              </Button>
              <Button type="button" variant="primary" onClick={() => void run()}>
                <Icon name="refresh" size={14} />
                <span>{t('laravelSetup.retry')}</span>
              </Button>
            </>
          ) : (
            <Button type="button" variant="danger" onClick={cancel} busy={cancelling}>
              <Icon name="stop" size={14} />
              <span>{cancelling ? t('sites.cancellingProject') : t('sites.cancelCreate')}</span>
            </Button>
          )}
        </div>
      </div>
    );
  }

  const dbState = plan?.databases[db];
  const host = siteAuthority(`${(name.trim() || 'my-app').toLowerCase()}.test`, config);
  return (
    <form
      className="flex flex-col gap-4"
      onSubmit={(e) => {
        e.preventDefault();
        void run();
      }}
    >
      <Hint className="text-xs">{t(`${ns}.intro`)}</Hint>
      <Field label={t('laravelSetup.name')}>
        <Input name="name" required placeholder="my-app" autoComplete="off" value={name}
          onChange={(e) => {
            setName(e.target.value);
            setErr(null);
          }}
        />
      </Field>
      <Field label={t('laravelSetup.database')} group>
        <DbPicker
          value={db}
          onChange={(d) => {
            // The last run's error was about the old choice: it goes with it.
            setDb(d);
            setErr(null);
          }}
          label={t('laravelSetup.database')} spec={spec} />
      </Field>
      {dbState && db !== 'sqlite' && !dbState.installed && <Hint className="text-xs">{t('laravelSetup.dbWillInstall', { db: t(DB_LABEL[db]) })}</Hint>}
      {dbState && db !== 'sqlite' && dbState.installed && !dbState.running && (
        <Hint className="text-xs">{t('laravelSetup.dbWillStart', { db: t(DB_LABEL[db]) })}</Hint>
      )}
      {plan && <Toolchain plan={plan} spec={spec} />}
      {rootField}
      <p className="text-xs text-text-muted">{t(`${ns}.whatHappens`, { host })}</p>
      {err && <FieldError>{err}</FieldError>}
      <div className="flex flex-wrap justify-end gap-2">
        <Button type="button" onClick={onClose}>
          {t('common.cancel')}
        </Button>
        <Button type="submit" variant="primary">
          <Icon name="rocket" size={14} />
          <span>{t('laravelRust.create')}</span>
        </Button>
      </div>
    </form>
  );
}

/**
 * Site → Laravel (Rust) (Rust app): Prepare (toolchain, npm install, .env on consent, database,
 * first build, migrate on consent, `laravel dev`) and the app's commands: Migrate, Route list,
 * Build release, the dev process's log. `compact`: the Overview card, shown only while the app
 * still needs something.
 */
export function LaravelRustSection({
  name,
  lang = 'rust',
  compact = false,
  startOpen = false,
  onChanged,
}: {
  name: string;
  lang?: LaravelLang;
  compact?: boolean;
  /** Just linked: the plan shows right away. It still runs only on its own button. */
  startOpen?: boolean;
  onChanged?: () => void;
}) {
  const { t } = useTranslation();
  const spec = LANGS[lang];
  const ops = opsFor(lang);
  const ns = spec.ns;
  const [plan, setPlan] = useState<PreparePlan | null>(null);
  const [planErr, setPlanErr] = useState<string | null>(null);
  const [open, setOpen] = useState(startOpen);
  const [setEnv, setSetEnv] = useState(false);
  const [migrate, setMigrate] = useState(true);
  // Kept across tabs and pages: the engine goes on when this section leaves the screen.
  const { run: prepare, start, retry, dismiss } = usePrepareRun(`${lang}:${name}`, onChanged);
  const { phase, error: err, lines } = prepare;
  const [action, setAction] = useState<LaravelRustAction | null>(null);
  const [output, setOutput] = useState<{
    action: LaravelRustAction;
    text: string;
    binary?: string | null;
    routes?: RustRoute[] | null;
    failed?: boolean;
  } | null>(null);
  // A command's own output lines (cargo, npm) while it runs: the last one shows beside "Running".
  const actionLines = useProgressLines(action !== null);
  const lastLine = action ? (stepLog(actionLines, 1)[0]?.text ?? '') : '';
  const seen = useSeenFeature(spec.seenSite);

  const load = useCallback(() => {
    setPlanErr(null);
    opsFor(lang)
      .preparePlan?.(name)
      .then(setPlan)
      .catch((e: unknown) => setPlanErr(e instanceof Error ? e.message : String(e)));
  }, [name, lang]);
  useEffect(load, [load]);

  if (!ops.preparePlan) return null;
  const needs = !!plan && ops.prepareNeeded(plan);
  if (compact && phase === 'plan' && (!needs || planErr)) return null;

  const answers = { setEnv, migrate };
  const steps = plan ? ops.prepareSteps(plan, answers) : [];
  const run = () => start(steps, () => ops.prepare!(name, answers));
  const close = () => {
    setOpen(false);
    dismiss();
    load();
  };
  const runAction = async (a: LaravelRustAction) => {
    seen.markSeen();
    setAction(a);
    setOutput(null);
    try {
      const r = await ops.run!(name, a);
      setOutput({ action: a, text: r.output, binary: r.binary, routes: a === 'routes' ? parseRustRoutes(r.routes) : null });
    } catch (e) {
      setOutput({ action: a, text: e instanceof Error ? e.message : String(e), failed: true });
    } finally {
      setAction(null);
    }
  };

  const prepareBody = phase === 'plan' && !plan ? (
    planErr ? <FieldError>{planErr}</FieldError> : <Hint>{t('laravelSetup.prepareLoading')}</Hint>
  ) : phase === 'plan' && plan ? (
    <div className="flex flex-col gap-3">
      <ul className="flex flex-col gap-2 text-sm text-foreground">
        <li>{runtimeOf(plan).found ? t(spec.found, { version: runtimeOf(plan).version }) : t(spec.planRuntime)}</li>
        {plan.npmInstall && <li>{t('laravelRust.planNpm')}</li>}
        {!plan.envExists && <li>{t('laravelSetup.planEnvCreate')}</li>}
        {plan.keyGenerate && <li>{t('laravelSetup.planKey')}</li>}
        {plan.database.service && plan.database.name && (
          <li>
            {plan.database.exists
              ? t('laravelSetup.planDbExists', { db: plan.database.name })
              : t('laravelSetup.planDb', { db: plan.database.name, server: plan.database.service === 'postgres' ? t('laravelSetup.dbPgsql') : t('laravelSetup.dbMysql') })}
          </li>
        )}
        <li>{plan.built ? t(`${ns}.planBuildAgain`) : t(`${ns}.planBuild`)}</li>
        <li>{t('laravelRust.planDev')}</li>
      </ul>
      {plan.envExists && plan.envChanges.length > 0 && (
        <div className="flex flex-col gap-2">
          <Hint className="text-xs">{t('laravelSetup.planEnvChanges')}</Hint>
          <table className="w-full text-xs">
            <tbody>
              {plan.envChanges.map((c) => (
                <tr key={c.key} className="border-t border-border/60">
                  <td className="py-1 pe-2 font-mono text-foreground">{c.key}</td>
                  <td className="break-all py-1 pe-2 font-mono text-text-muted" dir="ltr">
                    {c.current === null ? t('laravelSetup.notSet') : c.current === '' ? t('laravelSetup.empty') : c.current}
                  </td>
                  <td className="break-all py-1 font-mono text-foreground" dir="ltr">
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
        <Button type="button" variant="primary" onClick={() => void run()}>
          <Icon name="play" size={14} />
          <span>{t('laravelSetup.run')}</span>
        </Button>
      </div>
    </div>
  ) : (
    <div className="flex flex-col gap-4">
      {phase === 'running' && <Hint className="text-xs">{t(`${ns}.firstBuild`)}</Hint>}
      <RunProgress steps={prepare.steps} lines={lines} end={phase === 'done' ? 'done' : phase === 'failed' ? 'failed' : 'running'} labels={`${ns}.steps`} />
      {phase === 'failed' && (
        <Callout tone="danger" title={t('laravelSetup.failedTitle')} role="alert">
          <span className="block whitespace-pre-wrap break-words">{err}</span>
          <span className="mt-1 block text-text-secondary">{t('laravelSetup.prepareRolledBack')}</span>
        </Callout>
      )}
      {phase === 'done' && (
        <Callout tone="success" title={t('laravelRust.preparedTitle')} role="status">
          {t(`${ns}.preparedBody`)}
        </Callout>
      )}
      {phase !== 'running' && (
        <div className="flex flex-wrap justify-end gap-2">
          {phase === 'failed' && (
            <Button type="button" variant="primary" onClick={() => void retry()}>
              <Icon name="refresh" size={14} />
              <span>{t('laravelSetup.retry')}</span>
            </Button>
          )}
          <Button type="button" onClick={close}>
            {t('laravelSetup.close')}
          </Button>
        </div>
      )}
    </div>
  );

  const busy = action !== null;
  return (
    <Section
      title={
        <span className="inline-flex items-center gap-2">
          {t(`${ns}.sectionTitle`)}
          <BetaBadge />
          {phase === 'plan' && plan && !needs && (
            <Badge tone="success" className="px-2 py-0 text-2xs">
              <Icon name="check" size={12} aria-hidden />
              {t('laravelRust.ready')}
            </Badge>
          )}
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
            <Icon name={prepareButton(needs).icon} size={14} />
            <span>{t(prepareButton(needs).label)}</span>
          </Button>
        ) : undefined
      }
    >
      {open || phase !== 'plan' ? (
        prepareBody
      ) : planErr ? (
        // No plan, no buttons: say why (a framework picked by hand that the files don't match).
        <FieldError>{planErr}</FieldError>
      ) : (
        <div className="flex flex-col gap-3">
          <Hint>{needs ? t(`${ns}.prepareNeeded`) : t(`${ns}.prepareHint`)}</Hint>
          {!compact && plan && (
            <>
              <div className="flex flex-wrap gap-2" role="group" aria-label={t('laravelRust.actionsLabel')}>
                {ACTIONS.map((a) => (
                  <Button key={a.id} size="sm" busy={action === a.id} disabled={busy && action !== a.id} onClick={() => void runAction(a.id)}>
                    <Icon name={a.icon} size={14} />
                    <span>{t(a.label)}</span>
                  </Button>
                ))}
                <Button size="sm" onClick={() => void openDevServerLog(name)}>
                  <Icon name="log" size={14} />
                  <span>{t('laravelRust.openLog')}</span>
                </Button>
              </div>
              {action && (
                <div className="flex min-w-0 items-center gap-2 text-xs text-text-secondary" role="status">
                  <span className="shrink-0">{t('laravelRust.runningAction', { action: t(ACTIONS.find((a) => a.id === action)!.label) })}</span>
                  {lastLine && (
                    <span className="min-w-0 truncate font-mono text-text-muted" dir="ltr" title={lastLine}>
                      {lastLine}
                    </span>
                  )}
                </div>
              )}
              {action === 'build' && <Hint className="text-xs">{t(`${ns}.releaseSlow`)}</Hint>}
              {output && !action && (
                <div className="flex flex-col gap-3 border-t border-border/60 pt-3">
                  <div className="flex items-center gap-2">
                    <Icon name={ACTIONS.find((a) => a.id === output.action)!.icon} size={14} className="text-text-secondary" aria-hidden />
                    <span className="text-sm font-medium text-foreground">{t(ACTIONS.find((a) => a.id === output.action)!.label)}</span>
                    {output.failed ? (
                      <Badge tone="danger" className="px-2 py-0 text-2xs">
                        <Icon name="levelError" size={12} aria-hidden />
                        {t('laravelRust.actionFailed')}
                      </Badge>
                    ) : output.routes ? (
                      <Badge tone="neutral" className="px-2 py-0 text-2xs">
                        {t('laravelRust.routesCount', { count: output.routes.length })}
                      </Badge>
                    ) : (
                      <Badge tone="success" className="px-2 py-0 text-2xs">
                        <Icon name="check" size={12} aria-hidden />
                        {t('laravelRust.actionDone')}
                      </Badge>
                    )}
                    <IconButton size="xs" className="ms-auto" label={t('laravelRust.closeOutput')} onClick={() => setOutput(null)}>
                      <Icon name="dismiss" size={14} />
                    </IconButton>
                  </div>
                  {output.binary && (
                    <Callout tone="success" title={t('laravelRust.releaseBuilt')}>
                      <span className="block break-all font-mono text-xs" dir="ltr">
                        {output.binary}
                      </span>
                    </Callout>
                  )}
                  {output.routes && !output.failed ? (
                    <RouteTable routes={output.routes} />
                  ) : (
                    <pre
                      className={cn(
                        'max-h-64 overflow-auto whitespace-pre-wrap break-words rounded-lg border border-border bg-background/60 p-2.5 font-mono text-2xs leading-relaxed',
                        output.failed ? 'text-danger' : 'text-text-secondary',
                      )}
                      dir="ltr"
                      tabIndex={0}
                    >
                      {output.text.trim() || t('laravelRust.noOutput')}
                    </pre>
                  )}
                </div>
              )}
            </>
          )}
        </div>
      )}
    </Section>
  );
}
