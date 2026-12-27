/**
 * Servers → session → Environment: the environment tags. The built-ins (Local, Testing,
 * Development, Staging, Production) are fixed here, their names from i18n and their colors from
 * the theme; custom tags live in sessions.json (envkit-core ssh/store.rs). A tag marked `warn`
 * (Production, or a custom one) tints its chip and tab with the danger color and makes the snippet
 * picker ask before a Run. No prompt on connect, on purpose.
 */
import type { SshBuiltinEnv, SshEnvTag, SshEnvTagInput, SshSession } from '@shared/ssh';

export const BUILTIN_ENVS: { id: SshBuiltinEnv; color: string; warn: boolean }[] = [
  { id: 'local', color: 'slate', warn: false },
  { id: 'testing', color: 'blue', warn: false },
  { id: 'dev', color: 'teal', warn: false },
  { id: 'staging', color: 'amber', warn: false },
  { id: 'production', color: 'red', warn: true },
];

/** The colors a tag can have (stored by key; envkit-core accepts letters, digits, `#` and `-`). */
export const ENV_COLORS: Record<string, string> = {
  slate: 'var(--text-muted)',
  blue: '#60a5fa',
  teal: 'var(--primary)',
  green: 'var(--success)',
  amber: 'var(--warning)',
  violet: '#a78bfa',
  pink: '#f472b6',
  red: 'var(--danger)',
};

/** The CSS color of a stored tag color (a palette key, else a `#hex`, else neutral). */
export function envCss(color: string | undefined): string {
  if (color && ENV_COLORS[color]) return ENV_COLORS[color];
  if (color && /^#[0-9a-fA-F]{3,8}$/.test(color)) return color;
  return ENV_COLORS.slate;
}

/** The color a tag is drawn in: danger for one treated like production, whatever color it has. */
export function envColor(e: Pick<SshEnvTag, 'color' | 'warn'>): string {
  return e.warn ? ENV_COLORS.red : envCss(e.color);
}

/** Every tag the window offers: the built-ins (names through `t`), then the custom ones A–Z. */
export function allEnvs(custom: Required<SshEnvTagInput>[] | undefined, t: (key: string) => string): SshEnvTag[] {
  const own = [...(custom ?? [])].sort((a, b) => a.name.localeCompare(b.name, undefined, { sensitivity: 'base' }));
  return [...BUILTIN_ENVS.map((b) => ({ ...b, name: t(`ssh.env.${b.id}`), builtin: true })), ...own.map((e) => ({ ...e, builtin: false }))];
}

/** A session's tag, or null (none set, or a tag that no longer exists). */
export function envOf(s: Pick<SshSession, 'env'> | null | undefined, envs: SshEnvTag[]): SshEnvTag | null {
  if (!s?.env) return null;
  return envs.find((e) => e.id === s.env) ?? null;
}

/** The color a tab's top line takes: the session's own color first, the tag's when it has none. */
export function tabColor(s: Pick<SshSession, 'color' | 'env'> | null | undefined, envs: SshEnvTag[]): string | undefined {
  if (s?.color) return s.color;
  const e = envOf(s, envs);
  return e ? envColor(e) : undefined;
}

/** A tinted chip's style: the text in the tag color and a low-alpha border, no fill. */
export function chipStyle(e: SshEnvTag): { color: string; borderColor: string } {
  const c = envColor(e);
  // Opaque: the colour pre-blended over the page, not 40 % alpha (a translucent hairline on a
  // rounded corner blurs on Retina).
  return { color: c, borderColor: `color-mix(in srgb, ${c} 40%, var(--background))` };
}
