/**
 * The renderer's analytics vocabulary — shared by
 * the renderer, which emits these events, and the main process, which forwards
 * ONLY what passes `sanitizeRendererEvent` over `envkit:analytics:track`.
 *
 * Every prop value is an enum member, a boolean, a small count or a version
 * string. Never a path, a site name, a domain or free text: a route like
 * `/sites/acme-client` is exactly the leak the route table below exists to stop,
 * so the renderer sends the PATTERN and main refuses anything that isn't one.
 */
import type { SiteFramework } from './config-types';

export const ONBOARDING_STEPS = [
  'goal',
  'install',
  'site',
  'import',
  'laragon',
  'herd',
  'xampp',
  'wamp',
  'success',
] as const;
export type OnboardingStep = (typeof ONBOARDING_STEPS)[number];

export const ONBOARDING_PATHS = ['laragon', 'herd', 'xampp', 'wamp', 'fresh', 'backup'] as const;
export type OnboardingPath = (typeof ONBOARDING_PATHS)[number];

/** What a person said they will build on the wizard's first step. Sent one event per goal. */
export const ONBOARDING_GOALS = ['laravel', 'wordpress', 'node', 'python', 'rust', 'go', 'bun', 'deno', 'mysql', 'postgres', 'redis', 'tools'] as const;
export type OnboardingGoal = (typeof ONBOARDING_GOALS)[number];
/** What `onboarding.goal` can say: a goal card, or "I have a project on this computer". */
export const ONBOARDING_GOAL_EVENTS = [...ONBOARDING_GOALS, 'project'] as const;

/** The wizard steps with a visible "Skip for now" that ends the wizard. */
export const ONBOARDING_SKIP_STEPS = ['goal', 'install'] as const;
export type OnboardingSkipStep = (typeof ONBOARDING_SKIP_STEPS)[number];

/**
 * Where an engine `site.create` was started from, when it is worth telling
 * apart from the Sites page / CLI / MCP (which send no `source`). The prop is
 * optional and allow-listed: any other value is dropped, never forwarded.
 */
export const SITE_CREATE_SOURCES = ['onboarding'] as const;
export type SiteCreateSource = (typeof SITE_CREATE_SOURCES)[number];

/**
 * Why a site creation failed, as the onboarding first-site step classifies the
 * error (renderer lib/first-site.ts `classifyFirstSiteError`). The class only —
 * the error message itself never leaves (it can hold paths and site names).
 */
export const SITE_CREATE_FAIL_REASONS = [
  'runtime', 'port', 'cert', 'webserver', 'network', 'unknown',
  // firstSiteFailCode's finer codes: what failed, never the message.
  'exists', 'permission', 'composer', 'git', 'npm', 'php', 'database', 'wordpress', 'download', 'hosts', 'exit', 'name', 'missing',
] as const;
/** A fixed reason, or `os_error_<n>`: a Windows/OS error number only. */
export type SiteCreateFailReason = (typeof SITE_CREATE_FAIL_REASONS)[number] | `os_error_${number}`;
export const isSiteCreateFailReason = (v: unknown): v is SiteCreateFailReason =>
  oneOf(SITE_CREATE_FAIL_REASONS, v) || (typeof v === 'string' && /^os_error_\d{1,6}$/.test(v));

/** Optional caller context a site-creation IPC passes through to the engine. */
export interface SiteCreateMeta {
  source?: SiteCreateSource;
}

/**
 * The extra `site.create` props for a creation's caller context: `{ source }`
 * for an allow-listed source, `{}` for anything else (the meta comes over IPC
 * from the renderer, so it is untrusted). Spread into the event's props.
 */
export function siteCreateSourceProps(meta: unknown): { source?: SiteCreateSource } {
  if (!meta || typeof meta !== 'object' || Array.isArray(meta)) return {};
  const source = (meta as { source?: unknown }).source;
  return oneOf(SITE_CREATE_SOURCES, source) ? { source } : {};
}

/** Route patterns of the main window's router (App.tsx). */
export const PAGE_ROUTES = [
  '/',
  '/sites',
  '/sites/:name',
  '/services',
  '/services/:id',
  '/databases',
  '/logs',
  '/mailpit',
  '/tools',
  '/cron',
  '/monitor',
  '/dumps',
  '/ai',
  '/settings',
  '/servers',
] as const;
export type PageRoute = (typeof PAGE_ROUTES)[number];

const SITE_KINDS = [
  'laravel',
  'wordpress',
  'generic',
  'nextjs',
  'nuxtjs',
  'vite',
  'angular',
  'node',
  'proxy',
] as const satisfies readonly SiteFramework[];

/**
 * Settings the Settings page reports a change of — the NAME only, never the
 * value (`github_token` and `proxy_url` values in particular).
 */
export const SETTINGS_CHANGE_KEYS = [
  'proxy_url',
  'ca_cert_path',
  'run_as_user',
  'startup',
  'preferred_editor',
  'editor_overrides',
  'browser',
  'cmder_alias',
  'github_token',
  'hardware_acceleration',
  'free_hidden_window',
  'reduce_effects',
  'lan_access',
  'vibrancy',
  'tray_icon',
  'sleep_suggest_days',
  'dns_resolver',
  'default_site',
  'services',
  'tld',
  'ports',
  'projects_dir',
  'project_roots',
  'data_dir',
  'serve_mode',
] as const;
/** An extension's folder adds its own keys here. */
export interface ExtensionSettingsKeys {}
export type SettingsChangeKey = (typeof SETTINGS_CHANGE_KEYS)[number] | keyof ExtensionSettingsKeys;

/** Props per renderer event, as the renderer builds them. */
/** Surfaces that link to the Trustpilot review page. */
export const TRUSTPILOT_SOURCES = ['topbar', 'settings', 'feedback'] as const;
export type TrustpilotSource = (typeof TRUSTPILOT_SOURCES)[number];

/**
 * Where a Ko-fi support ask was shown/clicked: the 4–5★ thank-you screen of the
 * rating dialog, or the one-time recurring-support card on the Dashboard.
 */
export const SUPPORT_PROMPT_SOURCES = ['feedback', 'recurring'] as const;
/** The Dashboard's "make your first site" prompt: which of its two showings (lib/first-site-nudge.ts). */
export const FIRST_SITE_NUDGE_STAGES = ['day1', 'day3'] as const;
export type FirstSiteNudgeStage = (typeof FIRST_SITE_NUDGE_STAGES)[number];
export type SupportPromptSource = (typeof SUPPORT_PROMPT_SOURCES)[number];

/** The one-time "Star EnvKit on GitHub" card: what showed it (a 4–5★ rating, or real use). */
export const STAR_PROMPT_SOURCES = ['rating', 'milestone'] as const;
export type StarPromptSource = (typeof STAR_PROMPT_SOURCES)[number];
/** How a click starred: the GitHub CLI in one click, or the repo page in the browser. */
export const STAR_PROMPT_METHODS = ['gh', 'browser'] as const;
export type StarPromptMethod = (typeof STAR_PROMPT_METHODS)[number];

interface BaseRendererEventProps {
  'onboarding.step': { step: OnboardingStep };
  'onboarding.done': { path: OnboardingPath; stacks: number };
  'onboarding.dismiss': { step: OnboardingStep };
  'onboarding.goal': { goal: (typeof ONBOARDING_GOAL_EVENTS)[number] };
  'onboarding.skip': { step: OnboardingSkipStep };
  'site.open': { kind: SiteFramework; https: boolean };
  'site.create_failed': { reason: SiteCreateFailReason; source?: SiteCreateSource };
  'debug.open': Record<string, never>;
  'page.view': { route: PageRoute };
  /** The star card showed / was clicked / was closed with "Not now". */
  'star_prompt.shown': { source: StarPromptSource };
  'star_prompt.clicked': { source: StarPromptSource; method: StarPromptMethod };
  'star_prompt.dismissed': { source: StarPromptSource };
  /** Where the Trustpilot review link was clicked from. */
  'feedback.trustpilot_click': { from: TrustpilotSource };
  'update.prompt': { from: string; to: string; required: boolean };
  'update.install_click': { from: string; to: string; required: boolean };
  'settings.change': { key: SettingsChangeKey };
  /** The site page's one-time "share this site with a public link" hint. */
  'share.nudge_shown': Record<string, never>;
  'share.nudge_clicked': Record<string, never>;
  'share.nudge_dismissed': Record<string, never>;
  /** The Dashboard's "make your first site" prompt (no site yet, ~1 and ~3 days after install). */
  'first_site.nudge_shown': { stage: FirstSiteNudgeStage };
  'first_site.nudge_clicked': { stage: FirstSiteNudgeStage };
  'first_site.nudge_dismissed': { stage: FirstSiteNudgeStage };
  'support.prompt_shown': { from: SupportPromptSource };
  'support.prompt_dismissed': { from: SupportPromptSource };
  /** A Ko-fi support link was clicked. */
  'support.click': { from: SupportPromptSource };
}
/** An extension's folder adds its own events here (and a sanitizer for each, see sanitizeRendererEvent). */
export interface RendererEventProps extends BaseRendererEventProps {}
export type RendererEventName = keyof RendererEventProps;

type Props = Record<string, unknown>;
export type Sanitizer = (props: Props) => Props | null;

const VERSION_RE = /^\d{1,4}\.\d{1,4}\.\d{1,6}(?:-[0-9A-Za-z.]{1,24})?$/;
const MAX_STACKS = 32;

export function oneOf<T extends string>(list: readonly T[], value: unknown): value is T {
  return typeof value === 'string' && (list as readonly string[]).includes(value);
}

function isVersion(value: unknown): value is string {
  return typeof value === 'string' && VERSION_RE.test(value);
}

const updateProps: Sanitizer = (p) =>
  isVersion(p.from) && isVersion(p.to) && typeof p.required === 'boolean'
    ? { from: p.from, to: p.to, required: p.required }
    : null;

const supportProps: Sanitizer = (p) =>
  oneOf(SUPPORT_PROMPT_SOURCES, p.from) ? { from: p.from } : null;
const starPromptProps: Sanitizer = (p) => (oneOf(STAR_PROMPT_SOURCES, p.source) ? { source: p.source } : null);
const firstSiteNudgeProps: Sanitizer = (p) =>
  oneOf(FIRST_SITE_NUDGE_STAGES, p.stage) ? { stage: p.stage } : null;

/**
 * One sanitizer per allowed event. Each rebuilds the props from the fields it
 * knows (unknown keys are dropped) and returns null when a value is off-list,
 * which drops the whole event.
 */
const SANITIZERS: Record<keyof BaseRendererEventProps, Sanitizer> = {
  'onboarding.step': (p) => (oneOf(ONBOARDING_STEPS, p.step) ? { step: p.step } : null),
  'onboarding.done': (p) =>
    oneOf(ONBOARDING_PATHS, p.path) &&
    Number.isInteger(p.stacks) &&
    (p.stacks as number) >= 0 &&
    (p.stacks as number) <= MAX_STACKS
      ? { path: p.path, stacks: p.stacks }
      : null,
  'onboarding.dismiss': (p) => (oneOf(ONBOARDING_STEPS, p.step) ? { step: p.step } : null),
  'onboarding.goal': (p) => (oneOf(ONBOARDING_GOAL_EVENTS, p.goal) ? { goal: p.goal } : null),
  'onboarding.skip': (p) => (oneOf(ONBOARDING_SKIP_STEPS, p.step) ? { step: p.step } : null),
  'site.open': (p) =>
    oneOf(SITE_KINDS, p.kind) && typeof p.https === 'boolean'
      ? { kind: p.kind, https: p.https }
      : null,
  'site.create_failed': (p) =>
    isSiteCreateFailReason(p.reason) ? { reason: p.reason, ...siteCreateSourceProps(p) } : null,
  'debug.open': () => ({}),
  'page.view': (p) => (oneOf(PAGE_ROUTES, p.route) ? { route: p.route } : null),
  'star_prompt.shown': starPromptProps,
  'star_prompt.clicked': (p) =>
    oneOf(STAR_PROMPT_SOURCES, p.source) && oneOf(STAR_PROMPT_METHODS, p.method)
      ? { source: p.source, method: p.method }
      : null,
  'star_prompt.dismissed': starPromptProps,
  'feedback.trustpilot_click': (p) => (oneOf(TRUSTPILOT_SOURCES, p.from) ? { from: p.from } : null),
  'update.prompt': updateProps,
  'update.install_click': updateProps,
  'settings.change': (p) => (oneOf(SETTINGS_CHANGE_KEYS, p.key) ? { key: p.key } : null),
  'share.nudge_shown': () => ({}),
  'share.nudge_clicked': () => ({}),
  'share.nudge_dismissed': () => ({}),
  'first_site.nudge_shown': firstSiteNudgeProps,
  'first_site.nudge_clicked': firstSiteNudgeProps,
  'first_site.nudge_dismissed': firstSiteNudgeProps,
  'support.prompt_shown': supportProps,
  'support.prompt_dismissed': supportProps,
  'support.click': supportProps,
};

export const RENDERER_EVENT_NAMES = Object.keys(SANITIZERS) as RendererEventName[];

/**
 * The allow-list gate for `envkit:analytics:track`: the event's clean props, or
 * null when the name isn't a renderer event or a prop value is off-list. `more`: an extension's
 * sanitizers.
 */
export function sanitizeRendererEvent(
  name: unknown,
  props: unknown,
  more: Record<string, Sanitizer> = {},
): { name: RendererEventName; props: Props } | null {
  if (typeof name !== 'string') return null;
  const table: Record<string, Sanitizer> = Object.prototype.hasOwnProperty.call(more, name) ? more : SANITIZERS;
  if (!Object.prototype.hasOwnProperty.call(table, name)) return null;
  const input = props && typeof props === 'object' && !Array.isArray(props) ? (props as Props) : {};
  const clean = table[name](input);
  return clean ? { name: name as RendererEventName, props: clean } : null;
}

/**
 * The route pattern for a router pathname, or null for one the table doesn't
 * know. Site names and service ids collapse into their `:param`.
 */
export function routePattern(pathname: string): PageRoute | null {
  const clean = (pathname.split(/[?#]/)[0] || '/').replace(/\/+$/, '') || '/';
  if ((PAGE_ROUTES as readonly string[]).includes(clean)) return clean as PageRoute;
  const parts = clean.split('/');
  if (parts.length === 3 && parts[2]) {
    if (parts[1] === 'sites') return '/sites/:name';
    if (parts[1] === 'services') return '/services/:id';
  }
  return null;
}

/** UI language code as i18next uses it (`en`, `ar`, `pt-BR`); ≤8 chars. */
export function normalizeUiLanguage(code: unknown): string | null {
  if (typeof code !== 'string') return null;
  const trimmed = code.trim();
  return /^[a-z]{2,3}(?:-[A-Za-z0-9]{2,4})?$/.test(trimmed) && trimmed.length <= 8 ? trimmed : null;
}
