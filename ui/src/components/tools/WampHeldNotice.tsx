import { useTranslation } from 'react-i18next';
import type { WampDetected } from '@shared/ipc';
import { Icon } from '@/components/Icon';
import { Callout } from '@/components/ui/primitives';

const ENGINE_NAMES = { mysql: 'MySQL', mariadb: 'MariaDB' } as const;

/**
 * What WampServer holding its ports means for the import, line by line:
 * - a database it runs and EnvKit can sign in to: information (the import
 *   reads it live; stop WampServer afterwards to free the port);
 * - a database it runs that refuses root, or that sits on the port EnvKit's
 *   MySQL needs: a warning (those databases are skipped unless WampServer is
 *   stopped first);
 * - Apache's web ports: information (the import works; EnvKit's web server
 *   needs them once WampServer is stopped).
 */
export function WampHeldNotice({ info, importDatabases }: { info: WampDetected; importDatabases: boolean }) {
  const { t } = useTranslation();
  if (!info.found || info.heldPorts.length === 0) return null;
  const dbPorts = new Set(info.dbs.map((d) => d.port));
  const webPorts = info.heldPorts.filter((p) => !dbPorts.has(p));
  const heldDbs = importDatabases ? info.dbs.filter((d) => info.heldPorts.includes(d.port)) : [];
  const live = heldDbs.filter((d) => d.held === 'live');
  const locked = heldDbs.filter((d) => d.held !== 'live');
  const infoLines = [
    ...live.map((d) => t('settings.wamp.dbLive', { engine: ENGINE_NAMES[d.engine], port: d.port })),
    ...(webPorts.length ? [t('settings.wamp.webHeld', { count: webPorts.length, ports: webPorts.join(', ') })] : []),
  ];
  return (
    <>
      {locked.map((d) => (
        <Callout key={d.engine} role="alert" tone="warning" className="p-3 text-start text-xs">
          {t(d.held === 'port' ? 'settings.wamp.dbPortClash' : 'settings.wamp.dbLocked', {
            engine: ENGINE_NAMES[d.engine],
            port: d.port,
          })}
        </Callout>
      ))}
      {infoLines.length > 0 && (
        <div className="flex items-start gap-2 rounded-lg border border-border bg-surface/40 p-3 text-start text-xs text-text-secondary">
          <Icon name="levelInfo" size={14} className="mt-px shrink-0 text-text-muted" />
          <div className="flex flex-col gap-1">
            {infoLines.map((line) => (
              <span key={line}>{line}</span>
            ))}
          </div>
        </div>
      )}
    </>
  );
}
