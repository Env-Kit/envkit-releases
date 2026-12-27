import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Modal } from '@/components/ui/Modal';
import { Button, Input } from '@/components/ui/primitives';
import { BULK_DROP_PHRASE, confirmationMatches, runBulkDrop, snapshotFailed, type BulkDropResult } from './bulk-drop';
import { canSnapshot, SnapshotFirst } from './SnapshotFirst';

/**
 * One confirmation for dropping several databases: lists the names, asks to type
 * the word DROP, drops them one by one (a failure does not stop the rest) and
 * shows what happened to each.
 */
export function BulkDropModal({
  names,
  engine,
  engineLabel,
  onClose,
  dropOne,
  onFinished,
}: {
  /** The databases to drop; null keeps the dialog closed. */
  names: string[] | null;
  engine: string;
  engineLabel: string;
  onClose: () => void;
  /** Answers with the id of the snapshot that was kept. */
  dropOne: (name: string, snapshotFirst: boolean) => Promise<string | null | undefined>;
  /** Runs once after the last drop, so the page can reload and clear its ticks. */
  onFinished: (results: BulkDropResult[]) => void;
}) {
  const { t } = useTranslation();
  const [typed, setTyped] = useState('');
  const [snapshot, setSnapshot] = useState(true);
  const [busy, setBusy] = useState(false);
  const [kept, setKept] = useState(false);
  const [results, setResults] = useState<BulkDropResult[] | null>(null);
  const [progress, setProgress] = useState<BulkDropResult[]>([]);

  useEffect(() => {
    if (names) {
      setTyped('');
      setSnapshot(true);
      setKept(false);
      setResults(null);
      setProgress([]);
    }
  }, [names]);

  const list = names ?? [];
  const done = results !== null;

  const run = async () => {
    setBusy(true);
    try {
      const res = await runBulkDrop(engine, list, async (n) => {
        if (await dropOne(n, snapshot && canSnapshot(engine))) setKept(true);
      }, (r) => setProgress((p) => [...p, r]));
      setResults(res);
      onFinished(res);
    } finally {
      setBusy(false);
    }
  };

  const shown = done ? results : progress;
  const failed = (results ?? []).filter((r) => !r.ok).length;

  return (
    <Modal open={names !== null} onClose={busy ? () => {} : onClose} title={t('databases.bulkDrop.title', { count: list.length })}>
      <div className="flex flex-col gap-4">
        {!done && !busy && (
          <>
            <p className="text-sm text-text-secondary">
              {t('databases.bulkDrop.confirm', { count: list.length, engine: engineLabel })}
            </p>
            <ul className="max-h-48 overflow-y-auto rounded-md border border-border px-3 py-2 font-mono text-sm" dir="ltr">
              {list.map((n) => (
                <li key={n} className="truncate">
                  {n}
                </li>
              ))}
            </ul>
            <label className="flex flex-col gap-1.5 text-sm text-text-secondary">
              <span>{t('databases.bulkDrop.typePrompt', { word: BULK_DROP_PHRASE })}</span>
              <Input
                controlSize="sm"
                dir="ltr"
                value={typed}
                onChange={(e) => setTyped(e.target.value)}
                placeholder={BULK_DROP_PHRASE}
                autoComplete="off"
                spellCheck={false}
                autoFocus
              />
            </label>
            <SnapshotFirst engine={engine} checked={snapshot} onChange={setSnapshot} />
          </>
        )}
        {(busy || done) && (
          <ul className="flex max-h-60 flex-col gap-1 overflow-y-auto text-sm" aria-live="polite">
            {list.map((n) => {
              const r = shown.find((x) => x.name === n);
              const noCopy = r && !r.ok ? snapshotFailed(r.error) : null;
              return (
                <li key={n} className="flex flex-wrap items-baseline justify-between gap-x-3">
                  <span className="truncate font-mono" dir="ltr" title={n}>
                    {n}
                  </span>
                  <span className={r ? (r.ok ? 'shrink-0 text-text-muted' : 'shrink-0 text-danger') : 'shrink-0 text-text-muted'}>
                    {!r
                      ? t('databases.bulkDrop.waiting')
                      : r.ok
                        ? t('databases.bulkDrop.dropped')
                        : noCopy !== null
                          ? t('databases.dropSnapshot.bulkFailed')
                          : t('databases.bulkDrop.failed', { reason: r.error ?? '' })}
                  </span>
                  {noCopy && (
                    <span className="w-full text-start text-xs break-words text-text-muted" dir="ltr">
                      {noCopy}
                    </span>
                  )}
                </li>
              );
            })}
          </ul>
        )}
        {done && (
          <p className="text-sm text-text-secondary">
            {failed === 0
              ? t('databases.bulkDrop.allDone', { count: list.length })
              : t('databases.bulkDrop.someFailed', { failed, count: list.length })}
            {kept && ` ${t('databases.dropSnapshot.bulkKept')}`}
          </p>
        )}
        <div className="flex flex-wrap justify-end gap-2">
          {done ? (
            <Button size="sm" variant="primary" onClick={onClose} autoFocus>
              {t('databases.bulkDrop.close')}
            </Button>
          ) : (
            <>
              <Button size="sm" variant="ghost" onClick={onClose} disabled={busy}>
                {t('common.cancel')}
              </Button>
              <Button
                size="sm"
                variant="danger"
                busy={busy}
                disabled={!confirmationMatches(typed) || list.length === 0}
                onClick={() => void run()}
              >
                {t('databases.bulkDrop.run', { count: list.length })}
              </Button>
            </>
          )}
        </div>
      </div>
    </Modal>
  );
}
