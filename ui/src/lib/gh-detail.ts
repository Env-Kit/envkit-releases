import type { TFunction } from 'i18next';
import type { GhInfo } from '@shared/ipc';

/** The GitHub CLI row's detail: its version, then the update EnvKit has for it or whose it is. */
export function ghDetail(t: TFunction, gh: GhInfo | undefined): string | undefined {
  if (!gh?.installed) return undefined;
  const parts = [
    gh.version ? t('settings.cli.gitVersion', { version: gh.version }) : null,
    gh.updateAvailable
      ? t('settings.cli.gitUpdateAvailable', { version: gh.bundledVersion })
      : gh.source === 'system'
        ? t('settings.cli.gitSystemInstall')
        : null,
  ].filter(Boolean);
  return parts.join(' · ') || undefined;
}
