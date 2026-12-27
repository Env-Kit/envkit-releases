import type { WordPressVersions } from '@shared/wordpress';

/**
 * New project → WordPress → Version (Rust app, issue #196). `'pinned'` is the pinned release from
 * EnvKit's mirror (sha256-checked) and is what the dialog starts on, so an untouched picker
 * creates exactly what it did before. `'latest'` is wordpress.org's newest at create time; a
 * release number downloads that zip from wordpress.org, checked against its published .sha1.
 */
export const WP_VERSION_PINNED = 'pinned';
export const WP_VERSION_LATEST = 'latest';

export interface WordPressVersionOption {
  value: string;
  label: string;
  group?: string;
}

type T = (key: string, opts?: Record<string, unknown>) => string;

/**
 * The picker's options: the pinned release first; then, when wordpress.org answered, "Latest"
 * (left out when it IS the pinned release, which already comes from the mirror) and each recent
 * release (the pinned one is not listed twice). `list` null (loading or no support) or offline =
 * the pinned release alone.
 */
export function wordPressVersionOptions(pinned: string, list: WordPressVersions | null, t: T): WordPressVersionOption[] {
  const out: WordPressVersionOption[] = [{ value: WP_VERSION_PINNED, label: t('sites.wpVersionPinned', { version: pinned }) }];
  if (!list || !list.latest) return out;
  if (list.latest !== pinned) out.push({ value: WP_VERSION_LATEST, label: t('sites.wpVersionLatest', { version: list.latest }) });
  const group = t('sites.wpVersionRecent');
  for (const v of list.versions) {
    if (v !== pinned) out.push({ value: v, label: v, group });
  }
  return out;
}

/**
 * The choice that is really in effect: `value` while the options still offer it, else the pinned
 * release (a version picked earlier must not be sent after reopening offline).
 */
export function wordPressVersionSnapped(value: string, options: { value: string }[]): string {
  return options.some((o) => o.value === value) ? value : WP_VERSION_PINNED;
}

/** What the create call sends: undefined for the pinned release (the engine's default). */
export function wordPressVersionParam(value: string): string | undefined {
  return value === WP_VERSION_PINNED ? undefined : value;
}

/** The version the "Downloads WordPress {{version}}" note names for the current choice. */
export function wordPressVersionShown(value: string, pinned: string, list: WordPressVersions | null): string {
  if (value === WP_VERSION_PINNED) return pinned;
  if (value === WP_VERSION_LATEST) return list?.latest ?? pinned;
  return value;
}
