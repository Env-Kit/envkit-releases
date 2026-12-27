/**
 * Pure logic behind the first-run wizard's goal-first flow (App.tsx →
 * FirstRunOnboarding): what a set of goals installs, whether a web server is part
 * of it, which of the items reach a terminal, and whether a first-site step follows.
 * No React, no IPC.
 */
import type { OnboardingGoal } from '@shared/analytics-events';
import type { ProjectInspection } from '@shared/ipc';

export type OnboardWebServerId = 'nginx' | 'apache' | 'caddy' | 'frankenphp';

export type OnboardToolId =
  | 'php'
  | 'composer'
  | 'mysql'
  | 'postgres'
  | 'redis'
  | 'nodejs'
  | 'python'
  | 'rust'
  | 'go'
  | 'bun'
  | 'deno'
  | 'git';

interface GoalDef {
  /** The items this goal always installs. */
  tools: readonly OnboardToolId[];
  /** Items the person ticks themselves; none is preselected. */
  pickable: readonly OnboardToolId[];
  /** Items of `tools` the person can untick (a Laravel app can run on SQLite or their own MySQL). */
  removable?: readonly OnboardToolId[];
  /** `required`: its sites can't run without one. `optional`: only for https://myapp.test, so it can be removed. */
  web: 'required' | 'optional' | 'none';
  /** Its projects can become a site at https://name.test. */
  canCreateSite: boolean;
}

const RUNTIMES: readonly OnboardToolId[] = ['nodejs', 'python', 'php', 'go', 'rust', 'bun', 'deno'];

export const ONBOARDING_GOAL_DEFS: Record<OnboardingGoal, GoalDef> = {
  // MySQL can come off: someone with their own server (DBngin, Laragon…) gets no second one on 3306.
  laravel: { tools: ['php', 'composer', 'mysql', 'nodejs'], pickable: [], removable: ['mysql'], web: 'required', canCreateSite: true },
  // createWordPressSite needs a web server, PHP and MySQL/MariaDB; no Composer.
  wordpress: { tools: ['php', 'mysql'], pickable: [], web: 'required', canCreateSite: true },
  node: { tools: ['nodejs', 'git'], pickable: [], web: 'optional', canCreateSite: true },
  python: { tools: ['python', 'git'], pickable: [], web: 'optional', canCreateSite: true },
  rust: { tools: ['rust'], pickable: [], web: 'none', canCreateSite: false },
  go: { tools: ['go'], pickable: [], web: 'none', canCreateSite: false },
  bun: { tools: ['bun'], pickable: [], web: 'none', canCreateSite: false },
  deno: { tools: ['deno'], pickable: [], web: 'none', canCreateSite: false },
  mysql: { tools: ['mysql'], pickable: [], web: 'none', canCreateSite: false },
  postgres: { tools: ['postgres'], pickable: [], web: 'none', canCreateSite: false },
  redis: { tools: ['redis'], pickable: [], web: 'none', canCreateSite: false },
  tools: { tools: [], pickable: RUNTIMES, web: 'none', canCreateSite: false },
};

/** Install order: Composer runs on PHP, so PHP goes first. */
const TOOL_ORDER: readonly OnboardToolId[] = ['php', 'composer', 'mysql', 'postgres', 'redis', 'nodejs', 'python', 'rust', 'go', 'bun', 'deno', 'git'];

const inOrder = (ids: Iterable<OnboardToolId>): OnboardToolId[] => {
  const set = new Set(ids);
  return TOOL_ORDER.filter((id) => set.has(id));
};

export interface OnboardingPlan {
  /** Always part of the install list. */
  tools: OnboardToolId[];
  /** Offered with a tick box, in list order. Never lists something in `tools`. */
  pickable: OnboardToolId[];
  /** Items of `tools` shown with a tick box that starts ticked; unticking takes them off `selected`. */
  removable: OnboardToolId[];
  /** What gets installed now: `tools` plus what was ticked (PHP brings Composer along). */
  selected: OnboardToolId[];
  web: {
    /** Some goal uses a web server. */
    wanted: boolean;
    /** A goal cannot work without it, so the list offers no Remove. */
    required: boolean;
    /** It is on the install list right now. */
    included: boolean;
  };
}

export function onboardingPlan(
  goals: Iterable<OnboardingGoal>,
  choice: { picked?: Iterable<OnboardToolId>; removed?: Iterable<OnboardToolId>; webRemoved?: boolean } = {},
): OnboardingPlan {
  const defs = [...new Set(goals)].map((goal) => ONBOARDING_GOAL_DEFS[goal]);
  const tools = inOrder(defs.flatMap((d) => d.tools));
  const pickable = inOrder(defs.flatMap((d) => d.pickable)).filter((id) => !tools.includes(id));
  const picked = new Set(choice.picked ?? []);
  const ticked = pickable.filter((id) => picked.has(id));
  // Removable only when every chosen goal that lists it allows it (WordPress can't run without MySQL).
  const removable = tools.filter((id) => defs.every((d) => !d.tools.includes(id) || (d.removable ?? []).includes(id)));
  const removed = new Set([...(choice.removed ?? [])].filter((id) => removable.includes(id)));
  const selected = inOrder([...tools.filter((id) => !removed.has(id)), ...ticked, ...(ticked.includes('php') ? (['composer'] as const) : [])]);
  const wanted = defs.some((d) => d.web !== 'none');
  const required = defs.some((d) => d.web === 'required');
  return {
    tools,
    pickable,
    removable,
    selected,
    web: { wanted, required, included: wanted && (required || !choice.webRemoved) },
  };
}

/**
 * The list for a project the person already has: what its own files ask for, and a web server to
 * open it. A database or Redis can come off (they may run their own), and starts off when a
 * program already answers on the port the project uses.
 */
export function projectPlan(
  needs: readonly ProjectInspection['needs'][number][],
  toggled: ReadonlySet<OnboardToolId> = new Set(),
): OnboardingPlan {
  const known = needs.filter((n): n is typeof n & { id: OnboardToolId } => (TOOL_ORDER as readonly string[]).includes(n.id));
  const tools = inOrder(known.map((n) => n.id));
  const removable: OnboardToolId[] = tools.filter((id) => id === 'mysql' || id === 'postgres' || id === 'redis');
  const running = new Set(known.filter((n) => n.running).map((n) => n.id));
  // Ticked by default unless already running; `toggled` flips that.
  const selected = tools.filter((id) => !removable.includes(id) || running.has(id) === toggled.has(id));
  return { tools, pickable: [], removable, selected, web: { wanted: true, required: true, included: true } };
}

/**
 * The web server the list starts on: whichever is already active and installed,
 * else one that is installed (nothing is reinstalled), else the recommended one.
 */
export function defaultWebServer(
  available: readonly OnboardWebServerId[],
  installed: ReadonlySet<string>,
  active: string | undefined,
): OnboardWebServerId {
  const fromActive = available.find((id) => id === active && installed.has(id));
  return fromActive ?? available.find((id) => installed.has(id)) ?? (available.includes('nginx') ? 'nginx' : available[0]);
}

/**
 * Whether a first-site step follows the install step. A site needs a goal that
 * makes one and a web server to serve it, so Rust, Go, Just the tools, and a list
 * whose web server was removed (or failed) go straight to the end.
 */
export function showFirstSiteStep(goals: Iterable<OnboardingGoal>, webServerReady: boolean): boolean {
  if (!webServerReady) return false;
  return [...goals].some((goal) => ONBOARDING_GOAL_DEFS[goal].canCreateSite);
}

/** Environment Path candidates (collect-env-paths.ts) per tool. A web server has none: it runs as a service. */
const TOOL_PATH_IDS: Record<OnboardToolId, string> = {
  php: 'php:bin',
  composer: 'composer:bin',
  mysql: 'mysql:bin',
  postgres: 'postgres:bin',
  redis: 'redis:bin',
  nodejs: 'nodejs:bin',
  python: 'python:bin',
  rust: 'rust:bin',
  go: 'go:bin',
  bun: 'bun:bin',
  deno: 'deno:bin',
  git: 'git:bin',
};

/** What to type in a terminal, per Environment Path candidate. */
const PATH_ID_COMMANDS: Record<string, string> = {
  'php:bin': 'php',
  'composer:bin': 'composer',
  'mysql:bin': 'mysql',
  'postgres:bin': 'psql',
  'redis:bin': 'redis-cli',
  'nodejs:bin': 'node',
  'python:bin': 'python',
  'rust:bin': 'cargo',
  'go:bin': 'go',
  'bun:bin': 'bun',
  'deno:bin': 'deno',
  'git:bin': 'git',
};

export function toolPathIds(ids: Iterable<OnboardToolId>): string[] {
  return [...new Set(ids)].map((id) => TOOL_PATH_IDS[id]);
}

/** The commands a new terminal now answers, in a stable order. */
export function pathIdCommands(pathIds: Iterable<string>): string[] {
  const set = new Set(pathIds);
  return Object.keys(PATH_ID_COMMANDS)
    .filter((id) => set.has(id))
    .map((id) => PATH_ID_COMMANDS[id]);
}

/**
 * What "Continue without it" left uninstalled from the list. The wizard's end
 * screen can't say "your stack is ready" when this isn't empty. Only a fresh start
 * has a list; an import or a restored backup brings its own services.
 */
export function toolsLeftUninstalled(
  fresh: boolean,
  requiredIds: readonly string[],
  state: Readonly<Record<string, string>>,
): string[] {
  return fresh ? requiredIds.filter((id) => state[id] !== 'installed') : [];
}

/** What "Import a backup" reports (settings → portable shows the same). */
export interface ConfigImportSummary {
  installedServices: string[];
  addedSites: string[];
  skippedSites: string[];
  switchedOff?: string[];
  devServerReset?: string[];
  errors: string[];
}

/** A restore that couldn't bring everything across: its end screen isn't "you're all set". */
export function backupRestoreIncomplete(result: ConfigImportSummary | null): boolean {
  return Boolean(result) && (result!.errors.length > 0 || result!.skippedSites.length > 0);
}

/** Dispatch this to open the wizard again (the Dashboard's "nothing installed yet" action). */
export const OPEN_ONBOARDING_EVENT = 'envkit:open-onboarding';
/** The event's detail: a project folder (true: ask for one) or the import list; none: the first question. */
export interface OpenOnboardingWith {
  project?: string | true;
  import?: boolean;
}
export function openOnboarding(open?: OpenOnboardingWith): void {
  window.dispatchEvent(new CustomEvent(OPEN_ONBOARDING_EVENT, { detail: open }));
}

/**
 * The onboarding Git row's state. EnvKit installs Git on Windows and macOS only
 * ("Git install is only supported on Windows and macOS."):
 * on Linux a missing Git is 'unavailable', so it is not installed with the rest and the row
 * says to use the distribution's package manager.
 */
export function gitToolState(installed: boolean, platform: string): 'installed' | 'missing' | 'unavailable' {
  if (installed) return 'installed';
  return platform === 'linux' ? 'unavailable' : 'missing';
}

/** The file's name when a file (often the project's .zip) was dropped instead of its folder (project_needs.rs inspect), else null. */
export function droppedFileName(err: unknown): string | null {
  return /"([^\n]+)" is a file, not a folder\./.exec(err instanceof Error ? err.message : String(err))?.[1] ?? null;
}
