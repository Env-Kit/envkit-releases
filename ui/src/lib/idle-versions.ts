import { useEffect, useMemo, useState } from 'react';
import { keepsActiveOnInstall } from '@shared/keep-active-on-install';
import { compareVersions } from '@shared/version-order';
import { BUNDLED_RUNTIME } from '@/lib/constants';
import { envkit } from '@/lib/envkit';
import { mysqlEngineName } from '@/lib/mysql-engine';
import type { BundledService } from '@/lib/types';

/** Service id → its installed versions, newest first, for services where none of them is active. */
export type IdleVersions = Readonly<Record<string, readonly string[]>>;

const NONE: IdleVersions = {};

/** Newest first: the first one is what "Switch to" offers. */
export function newestFirst(versions: readonly string[]): string[] {
  return [...versions].sort((a, b) => compareVersions(b, a));
}

/** The ids to ask about: services that keep versions side by side and have no active one. */
export function idleCandidates(bundled: readonly BundledService[]): string[] {
  return bundled.filter((s) => !s.installed && keepsActiveOnInstall(s.id)).map((s) => s.id);
}

/** "MariaDB 11.8.10, MySQL 8.4.3": the mysql service's versions carry their engine's name. */
export function versionNames(id: string, name: string, versions: readonly string[]): string {
  return versions.map((v) => `${id === 'mysql' ? mysqlEngineName(v) : name} ${v}`).join(', ');
}

/**
 * Uninstalling the active MySQL leaves an installed MariaDB with no active version: the engine
 * reports the service as not installed, and the pages offered to install what was there. This asks
 * for the folders on disk, again only when the services changed (the store keeps the list on a quiet 4 s tick).
 */
export function useIdleVersions(bundled: readonly BundledService[] | undefined): IdleVersions {
  const key = useMemo(() => idleCandidates(bundled ?? []).join(','), [bundled]);
  const [found, setFound] = useState<IdleVersions>(NONE);
  useEffect(() => {
    if (!key) {
      setFound((prev) => (Object.keys(prev).length ? NONE : prev));
      return;
    }
    let alive = true;
    void Promise.all(
      key.split(',').map(async (id) => [id, newestFirst(await envkit.services.installedVersions(id).catch(() => []))] as const),
    ).then((list) => {
      if (alive) setFound(Object.fromEntries(list.filter(([, v]) => v.length > 0)));
    });
    return () => {
      alive = false;
    };
  }, [key, bundled]);
  return found;
}

/** Make an installed version the active one and start it. */
export async function activateIdle(id: string, version: string): Promise<void> {
  await envkit.services.setActive(id, version);
  const runtime = BUNDLED_RUNTIME[id];
  if (runtime) await envkit.service.start(runtime);
}
