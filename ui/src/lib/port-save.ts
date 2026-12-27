import type { Status } from '@/lib/types';
import type { ServicePorts } from '@shared/ipc';

export interface NotStarted {
  name: string;
  port: string;
  reason: string;
}

/** The services a port save left stopped (engine.rs `port_restart_failure`, one per paragraph). */
export function portsNotStarted(raw: string): NotStarted[] {
  const heads = [...raw.matchAll(/^(.+?) didn't start on port (\d+(?:, \d+)*): /gm)];
  return heads.map((m, i) => ({
    name: m[1],
    port: m[2],
    reason: raw.slice(m.index + m[0].length, heads[i + 1]?.index).trim(),
  }));
}

/** The service a port key belongs to: `nginxSsl` is nginx's, `mailpitUi` is mailpit's. */
export const portKeyService = (key: string): string =>
  key.replace(/(?:Http|Ssl|Smtp|Ui|Console|Transport|Management|Peering)$/, '');

/**
 * The changed ports of installed services that aren't running: the save restarts nothing for
 * them, so nobody has tried the new port yet.
 */
export function untriedPorts(patch: Partial<ServicePorts>, status: Status | null): { name: string; port: number }[] {
  return Object.entries(patch).flatMap(([key, port]) => {
    const id = portKeyService(key);
    const svc = status?.bundledServices.find((b) => b.id === id);
    const state = status?.services.find((s) => s.name === (id === 'php' ? 'php-fpm' : id))?.state;
    if (!svc?.installed || (state !== 'stopped' && state !== 'error')) return [];
    return [{ name: svc.name, port: port as number }];
  });
}
