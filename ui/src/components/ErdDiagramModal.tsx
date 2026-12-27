import { useCallback, useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Icon } from '@/components/Icon';
import { Modal } from '@/components/ui/Modal';
import { Button, Callout, Spinner } from '@/components/ui/primitives';
import { envkit } from '@/lib/envkit';
import { encodeErdPayload, erdDocName, erdKey, prepareErdStore, setErdTheme } from '@/lib/erd-share';
import { prettifyError } from '@/lib/pretty-error';
import { useTheme } from '@/lib/theme';
import { useToast } from '@/lib/toast';
import type { DbEngine } from '@shared/ipc';

/** `instance`: an extra MySQL/MariaDB version; absent for the engine's main server. */
export type ErdTarget = { engine: DbEngine; instance?: string; database: string };

type View = { kind: 'loading' } | { kind: 'error'; message: string } | { kind: 'ready'; src: string };

/**
 * Databases → ⋯ → ER diagram: the database's structure (db.schema, no data) drawn by the
 * bundled "SQL to ER Diagram" tool (`public/erd/`, MIT) in a same-origin frame. Each open is a
 * fresh frame: the tool reads its `#s=` link only when it boots.
 */
export function ErdDiagramModal({ target, onClose }: { target: ErdTarget | null; onClose: () => void }) {
  const { t } = useTranslation();
  const { theme } = useTheme();
  const [view, setView] = useState<View>({ kind: 'loading' });
  const [attempt, setAttempt] = useState(0);

  const engine = target?.engine;
  const instance = target?.instance;
  const database = target?.database;
  useEffect(() => {
    setView({ kind: 'loading' });
    const api = envkit.dbSchema;
    if (!engine || !database || !api) return;
    let live = true;
    void (async () => {
      try {
        const { sql, dialect } = await api.get(engine, database, instance);
        // Closed or moved on while the dump ran: leave the tool's storage to the frame that is live.
        if (!live) return;
        let layout = null;
        try {
          setErdTheme(localStorage, theme);
          layout = prepareErdStore(localStorage, erdKey(engine, database, instance), erdDocName(database, dialect));
        } catch {
          /* storage unavailable: the tool still opens the schema */
        }
        const payload = await encodeErdPayload(sql, dialect, layout);
        if (live) setView({ kind: 'ready', src: `./erd/index.html#s=${payload}` });
      } catch (e) {
        if (live) setView({ kind: 'error', message: e instanceof Error ? e.message : String(e) });
      }
    })();
    return () => {
      live = false;
    };
    // The theme is read once per open; switching it later doesn't reload the diagram.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [engine, instance, database, attempt]);

  const retry = useCallback(() => setAttempt((n) => n + 1), []);
  const title = database ? t('databases.erd.title', { name: database }) : t('databases.erd.rowAction');

  // Open in browser: the daemon serves the same tool on 127.0.0.1 and keeps the schema behind a
  // one-time link (never in the URL), opened by the app's usual link opener.
  const toast = useToast();
  const [opening, setOpening] = useState(false);
  const openUrl = envkit.dbSchema?.openUrl;
  const openInBrowser = useCallback(async () => {
    if (!engine || !database || !openUrl) return;
    setOpening(true);
    try {
      const { url } = await openUrl(engine, database, theme, instance);
      await envkit.shell.openExternal(url);
    } catch (e) {
      toast.error(t('databases.erd.openFailed', { message: prettifyError(e) }));
    } finally {
      setOpening(false);
    }
  }, [engine, instance, database, openUrl, theme, toast, t]);
  const heading = (
    <div className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-2">
      <h3 className="min-w-0 truncate text-lg font-semibold">{title}</h3>
      {openUrl && database && (
        <Button size="sm" busy={opening} onClick={() => void openInBrowser()} title={t('databases.erd.openInBrowserHint')}>
          <Icon name="external" size={14} />
          {t('databases.erd.openInBrowser')}
        </Button>
      )}
    </div>
  );

  return (
    <Modal
      open={target !== null}
      onClose={onClose}
      title={title}
      heading={heading}
      guardChanges={false}
      focusPanel
      className="h-full max-w-none"
    >
      <div className="flex h-full min-h-0 flex-col">
        {view.kind === 'loading' && (
          <div className="flex flex-1 items-center justify-center gap-2 text-sm text-text-muted">
            <Spinner />
            {t('databases.erd.loading')}
          </div>
        )}
        {view.kind === 'error' && (
          <Callout
            tone="danger"
            role="alert"
            title={t('databases.erd.failed', { name: database })}
            actions={
              <Button size="sm" onClick={retry}>
                {t('databases.erd.retry')}
              </Button>
            }
          >
            <span className="whitespace-pre-wrap break-words">{view.message}</span>
          </Callout>
        )}
        {view.kind === 'ready' && (
          <iframe
            key={view.src}
            src={view.src}
            title={title}
            className="min-h-[24rem] w-full flex-1 rounded-lg border border-border bg-background"
          />
        )}
      </div>
    </Modal>
  );
}
