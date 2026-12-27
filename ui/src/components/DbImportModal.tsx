import { useCallback, useEffect, useRef, useState, type DragEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Field, Hint, Input, ProgressBar, Toggle } from '@/components/ui/primitives';
import { Modal } from '@/components/ui/Modal';
import { Icon } from '@/components/Icon';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { useToast } from '@/lib/toast';
import { cn } from '@/lib/utils';
import type { DbEngine, DbEngineDetails } from '@shared/ipc';
import { isSystemDatabase } from '@shared/system-databases';

/** The server card (and, from a database row, the database) the import was opened for. */
export interface DbImportTarget {
  engine: DbEngine;
  /** Extra MySQL/MariaDB version (#105); absent for the engine's main server. */
  instance?: string;
  /** The card's engine label ("MySQL / MariaDB", "PostgreSQL"). */
  label: string;
  /** Fixed target database (opened from its row); absent = the user names one. */
  database?: string;
  /** The server's databases right now, to tell "import into" from "create". */
  existing: string[];
}

const SQL_FILE_RE = /\.sql(\.gz)?$/i;
const baseName = (p: string) => p.split(/[\\/]/).pop() ?? p;
/** `shop_2026-10-01.sql.gz` → `shop_2026-10-01`, cut down to what a database name allows. */
const suggestedName = (p: string) =>
  baseName(p)
    .replace(SQL_FILE_RE, '')
    .replace(/[^\w$-]/g, '_')
    .slice(0, 64);

/**
 * Import a `.sql` / `.sql.gz` file into a database of THIS server card: pick it
 * or drop it, optionally snapshot the current data first, then stream it into
 * the server's own client. Progress is the share of the file read so far.
 */
export function DbImportModal({
  target,
  onClose,
  onDetails,
}: {
  target: DbImportTarget | null;
  onClose: () => void;
  onDetails: (details: DbEngineDetails) => void;
}) {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const toast = useToast();
  const [file, setFile] = useState<string | null>(null);
  const [name, setName] = useState('');
  const [keepSafety, setKeepSafety] = useState(true);
  const [busy, setBusy] = useState(false);
  const [percent, setPercent] = useState<number | null>(null);
  const [dragOver, setDragOver] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const lastTarget = useRef(target);
  if (target) lastTarget.current = target;
  const current = target ?? lastTarget.current;

  useEffect(() => {
    if (!target) return;
    setFile(null);
    setName(target.database ?? '');
    setKeepSafety(true);
    setBusy(false);
    setPercent(null);
    setError(null);
  }, [target]);

  const database = (current?.database ?? name).trim();
  useEffect(() => {
    if (!busy || !current) return;
    return envkit.dbImport.onProgress((e) => {
      if (e.engine === current.engine && (e.instance ?? '') === (current.instance ?? '') && e.database === database) {
        setPercent(e.percent);
      }
    });
  }, [busy, current, database]);

  const choose = useCallback(
    (path: string | null) => {
      if (!path) return;
      if (!SQL_FILE_RE.test(path)) {
        setError(t('databases.sqlImport.wrongType', { file: baseName(path) }));
        return;
      }
      setError(null);
      setFile(path);
      if (!current?.database) setName((n) => n || suggestedName(path));
    },
    [current?.database, t],
  );

  const dismiss = useCallback(() => {
    if (!busy) onClose();
  }, [busy, onClose]);

  if (!current) return null;
  const { engine, instance, label } = current;
  const exists = database !== '' && current.existing.includes(database);
  // A dump named after a system database (mysql.sql) suggests that name: the engine refuses it.
  const system = database !== '' && engine !== 'redis' && isSystemDatabase(engine, database);

  const pick = async () => choose(await envkit.dialog.pickFile({ name: 'SQL', extensions: ['sql', 'gz'] }));

  const onDrop = (e: DragEvent<HTMLButtonElement>) => {
    e.preventDefault();
    setDragOver(false);
    const dropped = e.dataTransfer.files?.[0];
    if (dropped) choose(envkit.dialog.pathForFile(dropped));
  };

  const run = () =>
    void runAction({
      key: `db-import-${engine}@${instance ?? 'main'}-${database}`,
      label: t('databases.sqlImport.run'),
      startToast: false,
      successToast: false,
      run: async () => {
        if (!file) return;
        setBusy(true);
        setPercent(0);
        setError(null);
        try {
          const result = await envkit.dbImport.run(engine, database, file, { instance, safetySnapshot: keepSafety });
          onDetails(result.details);
          toast.success(
            result.safetySnapshot
              ? t('databases.sqlImport.doneWithSafety', { name: database, id: result.safetySnapshot.id })
              : t('databases.sqlImport.done', { name: database }),
          );
          onClose();
        } catch (err) {
          setError(err instanceof Error ? err.message : String(err));
          // A failed import may have created the database: refresh the card's lists.
          void envkit.databases.engineDetails(engine, instance).then(onDetails).catch(() => {});
        } finally {
          setBusy(false);
        }
      },
    });

  return (
    <Modal
      open={!!target}
      onClose={dismiss}
      title={current.database ? t('databases.sqlImport.titleInto', { name: current.database }) : t('databases.sqlImport.title')}
      className="max-w-xl"
    >
      <p className="-mt-3 mb-4 truncate text-xs text-text-muted">
        {label}
        {instance ? <span className="font-mono"> · {instance}</span> : null}
      </p>

      <div className="flex flex-col gap-4">
        <button
          type="button"
          disabled={busy}
          onClick={() => void pick()}
          onDragOver={(e) => {
            e.preventDefault();
            setDragOver(true);
          }}
          onDragLeave={() => setDragOver(false)}
          onDrop={onDrop}
          className={cn(
            'flex flex-col items-center gap-1.5 dash-frame rounded-lg px-4 py-6 text-center transition-colors',
            dragOver ? 'border-primary bg-primary/5' : 'border-border hover:border-primary/40',
            busy && 'opacity-60',
          )}
        >
          <Icon name="upload" size={18} className="text-text-muted" />
          {file ? (
            <span className="max-w-full truncate font-mono text-sm text-foreground" dir="ltr" title={file}>
              {baseName(file)}
            </span>
          ) : (
            <span className="text-sm text-text-secondary">{t('databases.sqlImport.drop')}</span>
          )}
          <span className="text-xs text-text-muted">
            {file ? t('databases.sqlImport.change') : t('databases.sqlImport.types')}
          </span>
        </button>

        {!current.database && (
          <Field label={t('databases.sqlImport.database')}>
            <Input
              value={name}
              disabled={busy}
              onChange={(e) => setName(e.target.value)}
              placeholder={t('databases.createPlaceholder')}
              dir="ltr"
              className="font-mono"
            />
            {database && (
              <Hint className="mt-1.5 text-xs">
                {system
                  ? t('databases.sqlImport.systemTarget', { name: database })
                  : exists
                    ? t('databases.sqlImport.intoExisting', { name: database })
                    : t('databases.sqlImport.willCreate', { name: database })}
              </Hint>
            )}
          </Field>
        )}

        {exists && !system && (
          <div className="flex flex-col gap-1.5">
            <Toggle label={t('databases.sqlImport.keepSafety')} checked={keepSafety} onChange={setKeepSafety} disabled={busy} />
            <Hint className="text-xs">{t('databases.sqlImport.existingHint')}</Hint>
          </div>
        )}

        {busy && (
          <div className="flex flex-col gap-1.5">
            {percent !== null && percent > 0 ? <ProgressBar percent={percent} /> : <ProgressBar indeterminate />}
            <p className="text-xs text-text-muted">
              {t('databases.sqlImport.importing', { percent: percent ?? 0 })}
            </p>
          </div>
        )}

        {error && (
          <p
            role="alert"
            className="max-h-40 overflow-y-auto whitespace-pre-wrap rounded-lg bg-danger/5 px-3 py-2 text-xs text-danger ring-1 ring-inset ring-danger/25"
          >
            {error}
          </p>
        )}
      </div>

      <div className="mt-5 flex flex-wrap justify-end gap-2">
        <Button disabled={busy} onClick={onClose}>
          {t('common.cancel')}
        </Button>
        <Button variant="primary" busy={busy} disabled={!file || !database || system} onClick={run}>
          {t('databases.sqlImport.run')}
        </Button>
      </div>
    </Modal>
  );
}
