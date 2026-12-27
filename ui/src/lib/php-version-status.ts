import type { RuntimeService, Status } from '@/lib/types';

/**
 * The runtime entry of one extra (non-default) PHP version's pool. Classic names it
 * `php-fpm-<version>`; the new app's bridge passes the daemon's unit id `php-<version>`.
 * Both mark it kind `php-isolated`, so match on that kind and either name.
 * Looking up only `php-fpm-<version>` left the row "Stopped" while the pool ran.
 */
export function phpVersionStatus(status: Status | null, version: string): RuntimeService {
  const names = [`php-fpm-${version}`, `php-${version}`];
  return (
    status?.services?.find((s) => names.includes(s.name)) ??
    status?.services?.find((s) => s.kind === 'php-isolated' && s.version === version) ?? {
      name: `php-fpm-${version}`,
      state: 'stopped',
    }
  );
}
