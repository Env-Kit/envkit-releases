import { memo, useEffect, useRef, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { Link } from 'react-router-dom';
import { Icon } from '@/components/Icon';
import { WebServerSwitch } from '@/components/WebServerSwitch';
import { ActionBar, type ActionBarItem } from '@/components/ui/ActionBar';
import { Dropdown } from '@/components/ui/Dropdown';
import { FrameworkLogo } from '@/components/FrameworkLogo';
import { ServiceLogo } from '@/components/ServiceLogo';
import { useAction } from '@/lib/action';
import { countBy, machineRuntimes, type Health, type MachineRuntimes, type RuntimeKind, type RuntimeLane, type ServiceState } from '@/lib/dashboard-model';
import { siteLogoId, siteStackLabel } from '@/lib/framework';
import type { Site } from '@/lib/types';
import { envkit } from '@/lib/envkit';
import { requestSystemPathCheck } from '@/components/SystemPathCleanup';
import { useStore } from '@/lib/store';
import { httpsUrl } from '@shared/site-url';
import { configHttpsPort } from '@/lib/site-url';
import { useDeferredMount } from '@/lib/use-deferred-mount';
import { cn } from '@/lib/utils';
import { NodeTile } from './NodeTile';
import { StateMark, useStateLabel } from './StateMark';
import { Panel } from '@/components/ui/primitives';

/** One stage of the request path, as the header shows it. */
export interface PathStage {
  name: string;
  state: ServiceState;
  port?: string;
}

export interface StackHealthModel {
  health: Health;
  siteCount: number;
  tld: string;
  httpsTrusted: boolean;
  /** The selected web server; undefined when none is installed. */
  web?: PathStage;
  /** PHP-FPM as its own stage; undefined when not installed or built into the web server. */
  php?: PathStage;
  phpBuiltIn: boolean;
  /** One lane per runtime the sites use (see runtimeLanes). */
  lanes: RuntimeLane<Site>[];
  /** Installed runtime versions from the bundled catalog (node, bun, deno, go, python). */
  runtimes: Partial<Record<ToolchainId, string>>;
  /** Some web server is installed (the switch has something to show). */
  anyWebInstalled: boolean;
  /** Fix actions for the current verdict (open the failing service, its log, install…). */
  actions: ActionBarItem[];
  /** Every installed service in list order — the meter and the "stopped" line. */
  /** The meter's dots (hidden services left out); `id` is the bundled service id. */
  services: Array<{ id?: string; name: string; state: ServiceState }>;
}

export type ToolchainId = 'nodejs' | 'bun' | 'deno' | 'go' | 'rust' | 'python';

const TONE_MARK: Record<Health['tone'], string> = {
  ok: 'bg-success',
  warn: 'bg-warning',
  error: 'bg-danger',
  idle: 'border border-text-muted',
};

// Cache the PHP versions + current default across Dashboard visits so the
// control paints instantly on every revisit; only the first-ever load is
// (briefly) deferred. A one-shot read, not a poll.
let phpCache: { versions: string[]; current: string; fixed: boolean } | null = null;

function DefaultPhpControl() {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const { refresh } = useStore();
  const [versions, setVersions] = useState<string[]>(phpCache?.versions ?? []);
  const [current, setCurrent] = useState(phpCache?.current ?? '');
  // Linux distribution PHP: the newest is always the default, so no picker.
  const [fixed, setFixed] = useState(phpCache?.fixed ?? false);
  const deferred = useDeferredMount(phpCache === null, { minDelayMs: 400, idleTimeoutMs: 3000 });
  const ready = phpCache !== null || deferred;

  const load = async () => {
    const [v, c, f] = await Promise.all([
      envkit.php.versions(),
      envkit.php.defaultVersion(),
      envkit.php.defaultFixed?.() ?? Promise.resolve(false),
    ]);
    phpCache = { versions: v, current: c, fixed: f };
    setFixed(f);
    setVersions(v);
    setCurrent(c);
  };

  useEffect(() => {
    if (ready) void load();
  }, [ready]);

  if (!ready || versions.length === 0) return null;
  if (fixed) return <span className="text-sm">PHP {current}</span>;

  const setDefault = (value: string) => {
    setCurrent(value);
    void runAction({
      key: 'php-default',
      label: t('dashboard.defaultPhp'),
      global: true,
      run: async () => {
        try {
          await envkit.php.setDefault(value);
          try {
            await envkit.env.sync();
          } catch {
            // best-effort
          }
          await refresh();
          requestSystemPathCheck();
        } finally {
          // Also after a failure: the picker goes back to the real default.
          await load().catch(() => undefined);
        }
      },
    });
  };

  return (
    <Dropdown
      className="w-32"
      controlSize="sm"
      ariaLabel={t('dashboard.defaultPhp')}
      value={current}
      onChange={setDefault}
      options={versions.map((v) => ({ value: v, label: `PHP ${v}` }))}
    />
  );
}

const METER_TONE: Record<ServiceState, string> = {
  running: 'bg-success',
  starting: 'bg-warning',
  error: 'bg-danger',
  stopped: 'bg-border',
  notSetUp: 'bg-border',
};

/** One segment per installed service, in list order. */
function ServiceMeter({ services }: { services: StackHealthModel['services'] }) {
  if (services.length === 0) return null;
  return (
    <span aria-hidden className="hidden items-center gap-1 @lg/card:flex">
      {services.map((svc, i) => (
        <span
          key={`${svc.name}-${i}`}
          title={svc.name}
          className={cn('h-2 w-3 rounded-sm transition-colors duration-200', METER_TONE[svc.state] ?? 'bg-border')}
        />
      ))}
    </span>
  );
}

/** Live state + port of a supervised stage: "● :80 · SSL 443", or the state word. */
function StageState({ stage, fallback }: { stage?: PathStage; fallback?: string }) {
  const stateLabel = useStateLabel();
  if (!stage) {
    return fallback ? <span className="text-xs text-text-muted">{fallback}</span> : null;
  }
  const label = stateLabel(stage.state);
  return (
    <span className="flex min-w-0 items-center gap-1.5 text-xs text-text-muted">
      <StateMark state={stage.state} />
      {stage.state === 'running' && stage.port ? (
        <>
          <span className="sr-only">{label}</span>
          <span dir="ltr" className="truncate font-mono tabular-nums text-text-secondary">
            {stage.port}
          </span>
        </>
      ) : (
        <span className={cn('truncate', stage.state === 'error' && 'text-danger')}>{label}</span>
      )}
    </span>
  );
}

// The system Python and an nvm-managed Node aren't in the bundled catalog; ask
// once per session (it spawns `python --version` / `nvm`), never on the poll.
let machineCache: MachineRuntimes | undefined;

function useMachineRuntimes(wanted: boolean): MachineRuntimes | null {
  const [found, setFound] = useState<MachineRuntimes | null>(machineCache ?? null);
  const deferred = useDeferredMount(wanted && machineCache === undefined, { minDelayMs: 600, idleTimeoutMs: 4000 });
  useEffect(() => {
    if (!deferred || machineCache !== undefined) return;
    let cancelled = false;
    void envkit.services
      .badges()
      .then((b) => {
        machineCache = machineRuntimes(b);
        if (!cancelled) setFound(machineCache);
      })
      .catch(() => {
        machineCache = { python: null, nodejs: null };
      });
    return () => {
      cancelled = true;
    };
  }, [deferred]);
  return found;
}

const LANE_LOGO: Record<RuntimeKind, { service?: ToolchainId | 'php'; framework?: string }> = {
  php: { service: 'php' },
  node: { service: 'nodejs' },
  python: { service: 'python' },
  static: { framework: 'generic' },
  proxy: { framework: 'proxy' },
};

/** Lane geometry is fixed so the wires can be drawn without measuring the DOM. */
const LANE_H = 48;
const LANE_GAP = 8;
const WIRE_W = 88;

/** Card surface shared by the entry and lane nodes: hairline ring, top highlight, tight shadow. */
export const NODE_CARD =
  'rounded-xl bg-surface ring-1 ring-border shadow-[inset_0_1px_0_rgb(255_255_255/0.7),0_1px_2px_rgb(15_23_42/0.06)] dark:shadow-[inset_0_1px_0_rgb(255_255_255/0.04),0_1px_2px_rgb(0_0_0/0.4)]';

/** Room for the names, by how many chips there are: below it a chip is its mark and its number,
 *  never a name cut to one letter. */
const STACK_NAMES: Record<number, string> = {
  1: 'sr-only @min-[9rem]/stacks:not-sr-only',
  2: 'sr-only @min-[17rem]/stacks:not-sr-only',
  3: 'sr-only @min-[25rem]/stacks:not-sr-only',
};

/** "Laravel 9 · Next.js 2": what the lane's sites are, most used first. */
function LaneStacks({ sites }: { sites: Site[] }) {
  const { t } = useTranslation();
  const groups = countBy(sites, (s) => siteStackLabel(s, t));
  const shown = groups.slice(0, 3);
  const more = groups.length - shown.length;
  return (
    <span className="hidden min-w-0 items-center gap-1.5 overflow-hidden @lg/lanes:flex">
      {shown.map((g) => (
        <span
          key={g.key}
          title={g.key}
          className="flex min-w-0 items-center gap-1.5 rounded-full bg-background/60 py-0.5 ps-1 pe-2 text-xs text-text-secondary ring-1 ring-inset ring-border"
        >
          <FrameworkLogo id={siteLogoId(g.first)} size={14} title={g.key} />
          <span className={cn('truncate', STACK_NAMES[shown.length])}>{g.key}</span>
          <span className="tabular-nums text-text-muted">{g.count}</span>
        </span>
      ))}
      {more > 0 && <span className="text-xs tabular-nums text-text-muted">+{more}</span>}
    </span>
  );
}

interface LaneView {
  lane: RuntimeLane<Site>;
  name: string;
  version?: string;
  live: boolean;
  /** Right-hand detail: the control or the reading that belongs to this runtime. */
  detail: ReactNode;
}

function Lane({ view, hot, onHot }: { view: LaneView; hot: boolean; onHot: (on: boolean) => void }) {
  const { t } = useTranslation();
  const { lane } = view;
  const logo = LANE_LOGO[lane.kind];
  const count = lane.sites.length;
  return (
    <li
      onMouseEnter={() => onHot(true)}
      onMouseLeave={() => onHot(false)}
      onFocus={() => onHot(true)}
      onBlur={() => onHot(false)}
      className={cn(
        NODE_CARD,
        'flex min-w-0 items-center gap-2.5 px-2.5 transition-[box-shadow,background-color] duration-200',
        view.live && 'ring-primary/25',
        hot && 'bg-surface-raised/40 ring-primary/45',
      )}
      style={{ height: LANE_H }}
    >
      <NodeTile id={logo.service} size={32}>
        {logo.service ? (
          <ServiceLogo id={logo.service} size={18} title={view.name} />
        ) : (
          <FrameworkLogo id={logo.framework!} size={18} title={view.name} />
        )}
      </NodeTile>
      <div className="flex min-w-0 flex-col @md:w-44 @md:shrink-0">
        <span className="flex min-w-0 items-center gap-2">
          <span className="truncate text-sm font-semibold tracking-[-0.01em] text-foreground">{view.name}</span>
          {view.version && (
            <span dir="ltr" className="shrink-0 rounded-md bg-background/60 px-1.5 py-px font-mono text-xs text-text-secondary ring-1 ring-inset ring-border">
              {view.version}
            </span>
          )}
        </span>
        <Link
          to="/sites"
          className="-mx-1 self-start truncate rounded-sm px-1 text-xs text-text-muted transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
        >
          {count === 0 ? t('dashboard.lane.noSites') : t('dashboard.siteCount', { count })}
          {lane.asleep > 0 && <> · {t('dashboard.lane.asleep', { count: lane.asleep })}</>}
        </Link>
      </div>
      <div className="@container/stacks flex min-w-0 flex-1">
        <LaneStacks sites={lane.sites} />
      </div>
      <div className="flex shrink-0 items-center gap-3">{view.detail}</div>
    </li>
  );
}

/**
 * One wire from the entry to a lane: a quiet line, mint when the path is open
 * (with a faint under-glow), brighter while its lane is hovered, and a single
 * pulse along it when it comes back up — a state change, never a loop.
 */
function Wire({ d, live, hot }: { d: string; live: boolean; hot: boolean }) {
  const wasLive = useRef(live);
  const [pulse, setPulse] = useState(0);
  useEffect(() => {
    if (live && !wasLive.current) setPulse((n) => n + 1);
    wasLive.current = live;
  }, [live]);
  return (
    <g>
      {live && <path d={d} fill="none" strokeWidth={6} className="stroke-primary/10" />}
      <path
        d={d}
        fill="none"
        strokeWidth={hot ? 2 : 1.5}
        strokeLinecap="round"
        className={cn('transition-[stroke,stroke-width] duration-200', live ? (hot ? 'stroke-primary' : 'stroke-primary/60') : 'stroke-border')}
      />
      {pulse > 0 && (
        <path key={pulse} d={d} fill="none" pathLength={100} strokeWidth={2.5} strokeLinecap="round" className="wire-run stroke-primary" />
      )}
    </g>
  );
}

function Wires({ lanes, webLive, hot }: { lanes: LaneView[]; webLive: boolean; hot: RuntimeKind | null }) {
  const h = lanes.length * LANE_H + (lanes.length - 1) * LANE_GAP;
  const mid = h / 2;
  return (
    <svg aria-hidden width={WIRE_W} height={h} viewBox={`0 0 ${WIRE_W} ${h}`} className="hidden shrink-0 overflow-visible @2xl/card:block rtl:-scale-x-100">
      {lanes.map((view, i) => {
        const y = i * (LANE_H + LANE_GAP) + LANE_H / 2;
        const d = `M 4 ${mid} C ${WIRE_W * 0.55} ${mid}, ${WIRE_W * 0.45} ${y}, ${WIRE_W} ${y}`;
        return <Wire key={view.lane.kind} d={d} live={view.live} hot={hot === view.lane.kind} />;
      })}
      <circle cx={4} cy={mid} r={4} className={cn('transition-colors duration-200', webLive ? 'fill-primary' : 'fill-border')} />
      <circle cx={4} cy={mid} r={7} className={cn(webLive ? 'fill-primary/15' : 'fill-transparent')} />
    </svg>
  );
}

/**
 * The Dashboard header: one honest sentence about the stack (what's off named
 * underneath) and a routing board — every `.test` request enters through the
 * web server, which hands it to the runtime its site needs. One lane per
 * runtime the sites actually use (PHP, Node, Python, static files, proxies),
 * each with the control or reading that shapes it; wires turn mint when the
 * path through them is open. Start / Stop all and Re-apply stay in the top bar.
 */
export const StackHealth = memo(function StackHealth({ model }: { model: StackHealthModel }) {
  const { t } = useTranslation();
  const { config } = useStore();
  const { health, web, php } = model;
  const webLive = web?.state === 'running';
  const [hot, setHot] = useState<RuntimeKind | null>(null);
  const stopped = model.services.filter((svc) => svc.state === 'stopped' || svc.state === 'notSetUp').map((svc) => svc.name);
  const kinds = new Set(model.lanes.map((l) => l.kind));
  const machine = useMachineRuntimes(!model.runtimes.python || !model.runtimes.nodejs);
  const python = model.runtimes.python ?? machine?.python ?? undefined;
  const node = model.runtimes.nodejs ?? machine?.nodejs ?? undefined;
  const webName = web?.name ?? t('dashboard.webServer');

  const views: LaneView[] = model.lanes.map((lane) => {
    switch (lane.kind) {
      case 'php':
        return {
          lane,
          name: 'PHP',
          live: webLive && (model.phpBuiltIn || php?.state === 'running'),
          detail: (
            <>
              <span className="hidden @xl:flex">
                <StageState stage={php} fallback={model.phpBuiltIn ? t('dashboard.map.phpBuiltIn') : undefined} />
              </span>
              <DefaultPhpControl />
            </>
          ),
        };
      case 'node':
        return {
          lane,
          name: 'Node.js',
          version: node,
          live: webLive && Boolean(node),
          detail: node ? (
            <span className="hidden text-xs text-text-muted @xl:inline">{t('dashboard.lane.devServers')}</span>
          ) : (
            <MissingRuntime name="Node.js" />
          ),
        };
      case 'python':
        return {
          lane,
          name: 'Python',
          version: python,
          live: webLive && Boolean(python),
          detail: python ? null : <MissingRuntime name="Python" />,
        };
      case 'proxy': {
        const ports = lane.sites.map((s) => s.proxy_port).filter(Boolean);
        return {
          lane,
          name: t('dashboard.lane.proxy'),
          live: webLive,
          detail: ports.length > 0 && (
            <span dir="ltr" className="hidden truncate font-mono text-xs text-text-secondary @xl:inline">
              {ports.slice(0, 3).map((p) => `:${p}`).join(' ')}
            </span>
          ),
        };
      }
      default:
        return {
          lane,
          name: t('dashboard.lane.static'),
          live: webLive,
          detail: <span className="hidden text-xs text-text-muted @xl:inline">{t('dashboard.lane.servedBy', { name: webName })}</span>,
        };
    }
  });

  // Runtimes on the machine that no site uses yet — the board names them so a
  // Node- or Python-first stack reads as first-class even before its first site.
  const toolchain: Array<{ id: ToolchainId; name: string; version: string }> = [];
  if (node && !kinds.has('node')) toolchain.push({ id: 'nodejs', name: 'Node.js', version: node });
  if (model.runtimes.bun) toolchain.push({ id: 'bun', name: 'Bun', version: model.runtimes.bun });
  if (model.runtimes.deno) toolchain.push({ id: 'deno', name: 'Deno', version: model.runtimes.deno });
  if (model.runtimes.go) toolchain.push({ id: 'go', name: 'Go', version: model.runtimes.go });
  if (model.runtimes.rust) toolchain.push({ id: 'rust', name: 'Rust', version: model.runtimes.rust });
  if (python && !kinds.has('python')) toolchain.push({ id: 'python', name: 'Python', version: python });

  return (
    <Panel flush aria-labelledby="stack-health" className="@container/card">
      <div className="flex min-w-0 items-center gap-3.5 px-6 py-5">
        <span
          aria-hidden
          className={cn(
            'size-2.5 shrink-0 rounded-full transition-colors duration-200',
            TONE_MARK[health.tone],
            health.tone === 'ok' && 'shadow-[0_0_0_4px_color-mix(in_srgb,var(--success)_18%,transparent)]',
            health.tone === 'warn' && 'shadow-[0_0_0_4px_color-mix(in_srgb,var(--warning)_18%,transparent)]',
            health.tone === 'error' && 'shadow-[0_0_0_4px_color-mix(in_srgb,var(--danger)_18%,transparent)]',
          )}
        />
        <div className="min-w-0 flex-1">
          <h2 id="stack-health" aria-live="polite" className="text-lg font-semibold tracking-[-0.015em] text-balance text-foreground">
            {t(`dashboard.health.${health.key}`, health.params)}
          </h2>
          {health.tone !== 'error' && stopped.length > 0 && (
            <p className="mt-0.5 truncate text-xs text-text-muted">
              {t('dashboard.health.stoppedList', { names: stopped.join(', ') })}
            </p>
          )}
        </div>
        {model.actions.length > 0 ? (
          <ActionBar label={t('dashboard.health.fix')} items={model.actions} align="end" className="max-w-[60%] shrink" />
        ) : (
          <div className="flex shrink-0 items-center gap-4">
            <ServiceMeter services={model.services} />
{/* "Manage services" lives once, in the Services table header below. */}
          </div>
        )}
      </div>

      <div
        role="group"
        aria-label={t('dashboard.map.label')}
        className="relative isolate border-t border-border/60 bg-background/40"
      >
        <div className="flex flex-col gap-4 p-5 @2xl/card:flex-row @2xl/card:items-center @2xl/card:gap-0 @2xl/card:px-6 @2xl/card:py-7">
          {/* Entry: where every request comes in */}
          <div className="relative @2xl/card:w-60 @2xl/card:shrink-0">
            <div className={cn(NODE_CARD, 'flex flex-col', webLive && 'ring-primary/25')}>
              <div className="flex flex-col gap-1 px-4 pt-3.5 pb-3">
                <Link
                  to="/sites"
                  className="-mx-1.5 -my-0.5 flex min-w-0 items-center gap-2 self-start rounded-md px-1.5 py-0.5 text-foreground transition-colors hover:bg-surface-raised/60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
                >
                  <Icon name="navSites" size={16} className="shrink-0 text-text-secondary" aria-hidden />
                  <span className="text-xl font-semibold tracking-[-0.02em] tabular-nums">{t('dashboard.siteCount', { count: model.siteCount })}</span>
                </Link>
                <span className="flex min-w-0 items-center gap-1.5 text-xs text-text-muted">
                  {model.httpsTrusted && <Icon name="shield" size={12} className="shrink-0 text-success" aria-hidden />}
                  <span dir="ltr" className="truncate font-mono text-text-secondary">
                    {/* The address the sites really open at: HTTPS with its port when that is not 443. */}
                    {httpsUrl(`*.${model.tld}`, configHttpsPort(config))}
                  </span>
                </span>
              </div>
              <div className="flex flex-col gap-2 border-t border-border/70 px-4 pt-3 pb-3.5">
                <span className="text-xs font-medium text-text-muted">{t('dashboard.webServer')}</span>
                <div className="flex min-w-0 flex-wrap items-center justify-between gap-2">
                  {model.anyWebInstalled && <WebServerSwitch variant="pill" />}
                  <StageState stage={web} fallback={t('common.notInstalled')} />
                </div>
              </div>
            </div>
          </div>

          {views.length > 0 ? (
            <>
              <Wires lanes={views} webLive={webLive} hot={hot} />
              {/* Lanes: the runtime each site is handed to */}
              <ul aria-label={t('dashboard.lane.label')} className="@container/lanes flex min-w-0 flex-1 flex-col" style={{ gap: LANE_GAP }}>
                {views.map((view) => (
                  <Lane
                    key={view.lane.kind}
                    view={view}
                    hot={hot === view.lane.kind}
                    onHot={(on) => setHot((cur) => (on ? view.lane.kind : cur === view.lane.kind ? null : cur))}
                  />
                ))}
              </ul>
            </>
          ) : (
            <div className="flex flex-1 items-center px-5 py-4 text-sm text-text-muted">{t('dashboard.lane.empty')}</div>
          )}
        </div>
      </div>

      {toolchain.length > 0 && (
        <div className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1.5 border-t border-border/60 px-6 py-3 text-xs text-text-muted">
          <span className="me-1">{t('dashboard.lane.toolchain')}</span>
          {toolchain.map((tool) => (
            <span key={tool.id} className="flex items-center gap-1.5 rounded-full bg-surface/60 py-0.5 ps-1.5 pe-2 ring-1 ring-inset ring-border">
              <ServiceLogo id={tool.id} size={14} title={tool.name} />
              <span className="text-text-secondary">{tool.name}</span>
              <span dir="ltr" className="font-mono">
                {tool.version}
              </span>
            </span>
          ))}
        </div>
      )}
    </Panel>
  );
});

function MissingRuntime({ name }: { name: string }) {
  const { t } = useTranslation();
  return (
    <Link
      to="/services"
      className="rounded-sm text-xs font-medium text-warning transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
    >
      {t('dashboard.lane.missing', { name })}
    </Link>
  );
}
