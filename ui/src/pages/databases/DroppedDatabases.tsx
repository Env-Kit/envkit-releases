import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, NewDot } from '@/components/ui/primitives';
import { hasDatabase } from '@/lib/databases-view';
import { envkit } from '@/lib/envkit';
import { formatBytes, formatWhen } from '@/lib/format';
import { useSeenFeature } from '@/lib/seen-feature';
import type { DbSnapshotDatabase } from '@shared/db-snapshots';
import { canSnapshot } from './SnapshotFirst';
import type { DbServer } from './server-actions';

/** The databases that are gone and still have snapshots, each with the way to restore it. New in 1.0.16. */
export function DroppedDatabases({ server, onOpen, paused }: { server: DbServer; onOpen: (database: string) => void; paused: boolean }) {
  const { t } = useTranslation();
  const { seen, markSeen } = useSeenFeature('feat-db-dropped-snapshots');
  const [all, setAll] = useState<DbSnapshotDatabase[]>([]);
  const { engine, instance } = server;
  const names = server.databases.join('\n');
  useEffect(() => {
    if (paused || !canSnapshot(engine)) return;
    let alive = true;
    void envkit.dbSnapshots
      .databases?.(engine, instance)
      .then((list) => alive && setAll(list))
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [engine, instance, names, paused]);

  const gone = all.filter((d) => !hasDatabase(engine, server.databases, d.database));
  if (gone.length === 0) return null;
  return (
    <div className="flex flex-col gap-1">
      <h3 className="flex items-center gap-1.5 text-sm font-medium text-foreground">
        {t('databases.dropSnapshot.gone')}
        {!seen && <NewDot title={t('nav.newFeature')} />}
      </h3>
      <p className="text-xs text-text-muted">{t('databases.dropSnapshot.goneHint')}</p>
      <ul className="flex max-h-72 flex-col divide-y divide-border overflow-y-auto">
        {gone.map((d) => (
          <li key={d.database} className="flex items-center justify-between gap-3 py-2">
            <div className="min-w-0">
              <div className="truncate text-start rtl:text-right font-mono text-sm" dir="ltr" title={d.database}>{d.database}</div>
              <div className="text-xs text-text-muted">
                <bdi>{formatWhen(d.createdAt)}</bdi> · <bdi>{formatBytes(d.size)}</bdi>
              </div>
            </div>
            <Button
              size="sm"
              aria-label={`${t('databases.snapshots.open')}: ${d.database}`}
              onClick={() => {
                markSeen();
                onOpen(d.database);
              }}
            >
              {t('databases.snapshots.open')}
            </Button>
          </li>
        ))}
      </ul>
    </div>
  );
}
