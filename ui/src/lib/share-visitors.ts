/**
 * What a share lets visitors open (Site → Share online), worked out from the engine's share.check.
 * Kept out of the dialog so it can be tested without a DOM.
 */
import type { ShareCheck } from '@shared/ipc';

/** Ids of a share's `allow` list that are no developer tool of the list. */
export const ALLOW_DEBUG = 'debug';
export const ALLOW_VITE = 'vite';

/** Tools that hand a visitor more than a look: the dialog says so when one is ticked. */
export const TOOL_RISK: Record<string, string> = {
  dusk: 'siteDetail.share.visitors.duskRisk',
  'web-tinker': 'siteDetail.share.visitors.tinkerRisk',
};

/** The warnings the window has words for; any other id gets a general sentence that names it. */
export const WARNING_IDS = [
  'config_cached_debug',
  'process_debug',
  'errors_visible',
  'symfony_cache',
  'custom_config',
  'dev_server',
  'project_unreadable',
  'tool_path',
  'address_rule',
  'address_rule_extra',
  'folder_password',
] as const;

/** Said about full error pages: nothing new once the user shows those on purpose. */
const DEBUG_WARNINGS = ['config_cached_debug', 'process_debug', 'errors_visible'];

/** `locked`: the share asks for a password. Only then does it open a folder with a login of its own. */
export function shownWarnings(ids: readonly string[], allow: readonly string[], locked = false): string[] {
  return [...new Set(ids)].filter((id) => !(allow.includes(ALLOW_DEBUG) && DEBUG_WARNINGS.includes(id)) && (locked || id !== 'folder_password'));
}

/** Visitors may see more than the site, so nothing here says that all is hidden. The Symfony one is only a tip. */
export const seesMore = (shown: readonly string[]): boolean => shown.some((id) => id !== 'symfony_cache');

/** The saved choices that are no tool: `debug` and `vite`. */
export const savedExtras = (check: ShareCheck | null): string[] => [
  ...(check?.debugAllowed ? [ALLOW_DEBUG] : []),
  ...(check?.viteAllowed ? [ALLOW_VITE] : []),
];

/** All that the user opened for this site before. */
export const savedAllow = (check: ShareCheck | null): string[] => [
  ...(check?.tools ?? []).filter((t) => t.allowed).map((t) => t.id),
  ...savedExtras(check),
];

/** Visitors get the site's own dev server, so no built files are missing. */
export const sharesDevServer = (check: ShareCheck | null): boolean => check?.warnings.includes('dev_server') ?? false;

/** A share would show pages without styles and scripts; the engine refuses to start it. */
export const needsBuild = (check: ShareCheck | null, allow: readonly string[]): boolean =>
  !!check?.vite && check.vite.builtAt === null && !allow.includes(ALLOW_VITE) && !sharesDevServer(check);

/** The site's files are built, or no Vite asks for them any more. False while that isn't known. */
export const filesReady = (check: ShareCheck | null): boolean =>
  !!check && (check.vite ? check.vite.builtAt !== null : !check.warnings.includes('project_unreadable'));

/** The tick "Show full error pages" changes something: EnvKit can turn them off in this project. */
export const canHideErrors = (check: ShareCheck): boolean =>
  !check.warnings.some((id) => ['process_debug', 'errors_visible', 'dev_server', 'custom_config'].includes(id));

/** The build command in the engine's share_needs_build message, for when share.check gave none. */
export const refusedCommand = (message: string): string | null => /Build them first: (.+)$/.exec(message.trim())?.[1] ?? null;

/** The end of the last build in a build log, as a few plain lines. */
export function buildLogEnd(lines: readonly string[], max = 12): string {
  const from = lines.map((l) => l.startsWith('--- build (')).lastIndexOf(true);
  return lines
    .slice(from + 1)
    // eslint-disable-next-line no-control-regex
    .map((l) => l.replace(/\u001b\[[0-9;?]*[A-Za-z]/g, '').trimEnd())
    .filter(Boolean)
    .slice(-max)
    .join('\n');
}
