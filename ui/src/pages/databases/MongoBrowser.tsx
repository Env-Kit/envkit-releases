import { Fragment, lazy, memo, Suspense, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Skeleton, SkeletonGroup } from '@/components/ui/Skeleton';
import { useTranslation } from 'react-i18next';
import type { TFunction } from 'i18next';
import { Button, Empty, Field, FieldError, IconButton, Input, ProgressBar, Section } from '@/components/ui/primitives';
import { Modal } from '@/components/ui/Modal';
import { Icon } from '@/components/Icon';
import { envkit } from '@/lib/envkit';
import { formatBytes } from '@/lib/format';
import { useToast } from '@/lib/toast';
import { useDirtyFlag } from '@/lib/dirty-guard';
import { cn } from '@/lib/utils';
import { browserErrorText, toBrowserError, unwrap, type BrowserError } from '@/lib/data-browser';
import {
  checkObjectText,
  docSummary,
  editableText,
  entryText,
  idLabel,
  idText,
  jsonTokens,
  previewValue,
  mongoSave,
  toEntries,
  type JsonObjectError,
  type JsonToken,
  type MongoEntry,
  type ValueKind,
} from '@/lib/mongo-browser';
import type { MongoBrowserStatus } from '@shared/ipc';
import { BrowserState } from './BrowserState';
import { ConfirmModal } from '@/components/ConfirmModal';
import { copyText } from '@/lib/clipboard';

const JsonEditor = lazy(() => import('@/components/editors/JsonEditor'));

const FILTER_PLACEHOLDER = '{ "status": "active" }';
const NEW_DOC = '{\n  \n}';

interface Target {
  db: string;
  coll: string;
}

// Value tones in the neutral ramp only — mint is reserved for meaning
// (running, selected, the main action). Data reads as ink; machine markers and containers step back.
const VALUE_CLASS: Record<ValueKind, string> = {
  string: 'text-foreground',
  number: 'text-foreground tabular-nums',
  literal: 'text-text-muted',
  id: 'text-text-secondary',
  date: 'text-text-secondary tabular-nums',
  container: 'text-text-muted',
};

// Card-header actions repeat on every document: borderless until hovered, so 50
// cards don't read as 150 buttons. Focus keeps the shared ring.
const QUIET_ICON = 'size-7 border-transparent bg-transparent hover:bg-surface';

const TOKEN_CLASS: Record<JsonToken['kind'], string> = {
  key: 'text-text-secondary',
  string: 'text-foreground',
  number: 'text-foreground',
  literal: 'text-text-muted',
  punct: 'text-text-muted',
};

/** The whole document, pretty-printed and lightly tinted (read-only). */
function JsonView({ entry }: { entry: MongoEntry }) {
  const tokens = useMemo(() => jsonTokens(entryText(entry)), [entry]);
  return (
    <pre
      className="max-h-[50vh] w-full overflow-auto whitespace-pre-wrap break-all font-mono text-xs leading-relaxed"
      dir="ltr"
    >
      {tokens.map((tk, i) => (
        <span key={i} className={TOKEN_CLASS[tk.kind]}>
          {tk.text}
        </span>
      ))}
    </pre>
  );
}

function jsonErrorText(err: JsonObjectError, t: TFunction): string {
  return err === 'json' ? t('databases.mongo.badJson') : t('databases.mongo.notObject');
}

/**
 * MongoDB data browser: databases → collections on the left, the selected
 * collection's documents (cards, 50 per page) with a JSON filter on the right.
 * Fetches on open, on an action and on Refresh — no polling.
 */
export function MongoBrowser({ onStart, starting }: { onStart: () => void; starting: boolean }) {
  const { t } = useTranslation();
  const [status, setStatus] = useState<MongoBrowserStatus | null>(null);
  const [installing, setInstalling] = useState(false);
  const [progress, setProgress] = useState<{ percent: number; message: string } | null>(null);
  const [error, setError] = useState<BrowserError | null>(null);
  const [dbs, setDbs] = useState<string[] | null>(null);

  const loadStatus = useCallback(async () => {
    try {
      setStatus(await envkit.mongoBrowser.status());
    } catch (err) {
      setError(toBrowserError(err));
    }
  }, []);

  const loadDbs = useCallback(async () => {
    try {
      setDbs(await unwrap(envkit.mongoBrowser.listDatabases()));
      setError(null);
    } catch (err) {
      setError(toBrowserError(err));
    }
  }, []);

  useEffect(() => {
    void loadStatus();
  }, [loadStatus]);
  useEffect(() => {
    if (status?.moduleInstalled) void loadDbs();
  }, [status?.moduleInstalled, loadDbs]);

  const install = async () => {
    setInstalling(true);
    setError(null);
    setProgress({ percent: 0, message: '' });
    const off = envkit.mongoBrowser.onInstallProgress((p) => setProgress({ percent: p.percent, message: p.message }));
    try {
      await envkit.mongoBrowser.install();
      await loadStatus();
    } catch (err) {
      setError(toBrowserError(err));
    } finally {
      off();
      setInstalling(false);
      setProgress(null);
    }
  };

  if (!status) {
    return <SkeletonGroup label={t('common.loading')}><Skeleton className="h-48 rounded-xl" /></SkeletonGroup>;
  }
  if (!status.moduleInstalled || error?.code === 'missing') {
    return (
      <BrowserState
        tone={error && error.code !== 'missing' ? 'danger' : 'neutral'}
        message={error && error.code !== 'missing' ? browserErrorText(error, 'MongoDB', t) : t('databases.mongo.moduleMissing')}
        action={{
          label: error && error.code !== 'missing' ? t('databases.browse.retry') : t('databases.mongo.install', { size: formatBytes(status.moduleSizeBytes) }),
          icon: 'download',
          primary: true,
          busy: installing,
          onClick: () => void install(),
        }}
      >
        {progress && (
          <div className="flex w-full max-w-xs flex-col gap-1">
            <ProgressBar percent={progress.percent} />
            <span className="text-xs text-text-muted" aria-live="polite">
              {t('databases.mongo.installing', { percent: Math.round(progress.percent) })}
            </span>
          </div>
        )}
      </BrowserState>
    );
  }
  if (error?.code === 'stopped') {
    return (
      <BrowserState
        message={t('databases.browse.stopped', { engine: 'MongoDB' })}
        action={{ label: t('common.start'), icon: 'play', primary: true, busy: starting, onClick: onStart }}
      />
    );
  }
  if (error && !dbs) {
    return (
      <BrowserState
        tone="danger"
        message={browserErrorText(error, 'MongoDB', t)}
        action={{ label: t('databases.browse.retry'), icon: 'refresh', onClick: () => void loadDbs() }}
      />
    );
  }
  if (!dbs) {
    return <SkeletonGroup label={t('common.loading')}><Skeleton className="h-48 rounded-xl" /></SkeletonGroup>;
  }
  return <MongoPanes dbs={dbs} onReloadDbs={loadDbs} />;
}

function MongoPanes({ dbs, onReloadDbs }: { dbs: string[]; onReloadDbs: () => Promise<void> }) {
  const { t, i18n } = useTranslation();
  const [open, setOpen] = useState<ReadonlySet<string>>(() => new Set(dbs.length === 1 ? dbs : []));
  const [collections, setCollections] = useState<Record<string, string[] | BrowserError | undefined>>({});
  const [target, setTarget] = useState<Target | null>(null);
  const [filter, setFilter] = useState('');
  const [applied, setApplied] = useState('');
  const [filterError, setFilterError] = useState<string | null>(null);
  const [docs, setDocs] = useState<MongoEntry[]>([]);
  const [total, setTotal] = useState<number | null>(null);
  const [loading, setLoading] = useState(false);
  const [moreBusy, setMoreBusy] = useState(false);
  const [error, setError] = useState<BrowserError | null>(null);
  const [adding, setAdding] = useState(false);
  const seq = useRef(0);

  const loadCollections = useCallback(async (db: string) => {
    setCollections((prev) => ({ ...prev, [db]: undefined }));
    try {
      const list = await unwrap(envkit.mongoBrowser.listCollections(db));
      setCollections((prev) => ({ ...prev, [db]: list }));
    } catch (err) {
      setCollections((prev) => ({ ...prev, [db]: toBrowserError(err) }));
    }
  }, []);

  useEffect(() => {
    for (const db of open) if (!(db in collections)) void loadCollections(db);
  }, [open, collections, loadCollections]);

  const toggleDb = (db: string) => {
    setOpen((prev) => {
      const next = new Set(prev);
      if (!next.delete(db)) next.add(db);
      return next;
    });
  };

  const loadDocs = useCallback(async (tg: Target, f: string) => {
    const id = ++seq.current;
    setLoading(true);
    setError(null);
    try {
      const [page, count] = await Promise.all([
        unwrap(envkit.mongoBrowser.find(tg.db, tg.coll, f, 0)),
        unwrap(envkit.mongoBrowser.count(tg.db, tg.coll, f)),
      ]);
      if (id !== seq.current) return;
      setDocs(toEntries(page));
      setTotal(count);
    } catch (err) {
      if (id !== seq.current) return;
      const e = toBrowserError(err);
      if (e.code === 'badJson') setFilterError(browserErrorText(e, 'MongoDB', t));
      else setError(e);
      setDocs([]);
      setTotal(null);
    } finally {
      if (id === seq.current) setLoading(false);
    }
  }, [t]);

  useEffect(() => {
    if (target) void loadDocs(target, applied);
  }, [target, applied, loadDocs]);

  const select = (tg: Target) => {
    setTarget(tg);
    setFilter('');
    setApplied('');
    setFilterError(null);
  };

  const applyFilter = () => {
    const bad = checkObjectText(filter, true);
    if (bad) {
      setFilterError(jsonErrorText(bad, t));
      return;
    }
    setFilterError(null);
    if (filter.trim() === applied.trim() && target) void loadDocs(target, applied);
    else setApplied(filter.trim());
  };

  const loadMore = async () => {
    if (!target) return;
    const id = seq.current;
    setMoreBusy(true);
    try {
      const page = await unwrap(envkit.mongoBrowser.find(target.db, target.coll, applied, docs.length));
      if (id === seq.current) setDocs((prev) => [...prev, ...toEntries(page)]);
    } catch (err) {
      setError(toBrowserError(err));
    } finally {
      setMoreBusy(false);
    }
  };

  const refresh = () => {
    void onReloadDbs();
    for (const db of open) void loadCollections(db);
    if (target) void loadDocs(target, applied);
  };

  const onRemoved = useCallback((entry: MongoEntry) => {
    setDocs((prev) => prev.filter((d) => d !== entry));
    setTotal((n) => (n === null ? n : Math.max(0, n - 1)));
  }, []);

  const onSaved = useCallback(() => {
    if (target) void loadDocs(target, applied);
  }, [target, applied, loadDocs]);

  return (
    <Section>
      <div className="flex flex-col gap-4">
        <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
          <p className="min-w-0 truncate font-mono rtl:text-right text-sm text-foreground" dir="ltr">
            {target ? `${target.db}.${target.coll}` : ''}
          </p>
          {target && total !== null && (
            <span className="text-xs text-text-secondary">
              {t('databases.mongo.documents', { count: total, formatted: total.toLocaleString(i18n.language) })}
            </span>
          )}
          <div className="ms-auto flex items-center gap-2">
            <IconButton size="sm" label={t('databases.reload')} busy={loading} onClick={refresh}>
              <Icon name="refresh" />
            </IconButton>
            <Button size="sm" onClick={() => setAdding(true)}>
              <Icon name="plus" />
              {t('databases.mongo.addDocument')}
            </Button>
          </div>
        </div>

        {dbs.length === 0 ? (
          <BrowserState
            message={t('databases.mongo.noDatabases')}
            action={{ label: t('databases.mongo.addDocument'), icon: 'plus', onClick: () => setAdding(true) }}
          />
        ) : (
          <div className="grid min-h-80 gap-4 md:grid-cols-[minmax(12rem,1fr)_3fr]">
            <nav aria-label={t('databases.mongo.collections')} className="max-h-[65vh] overflow-auto rounded-lg border border-border py-1">
              <ul role="tree" aria-label={t('databases.mongo.collections')}>
                {dbs.map((db) => {
                  const expanded = open.has(db);
                  const list = collections[db];
                  return (
                    <li key={db} role="treeitem" aria-expanded={expanded}>
                      <button
                        type="button"
                        onClick={() => toggleDb(db)}
                        className="flex w-full items-center gap-1.5 px-2 py-1.5 text-start text-xs font-medium text-foreground transition-colors hover:bg-surface focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/60"
                        title={db}
                      >
                        <Icon
                          name={expanded ? 'chevronDown' : 'chevronRight'}
                          size={12}
                          className="shrink-0 text-text-muted rtl:-scale-x-100"
                        />
                        <Icon name="navDatabases" size={13} className="shrink-0 text-text-muted" />
                        <span className="truncate font-mono" dir="ltr">
                          {db}
                        </span>
                      </button>
                      {expanded && (
                        <ul role="group">
                          {list === undefined ? (
                            <li className="py-1 pe-2 ps-9 text-xs text-text-muted">{t('common.loading')}</li>
                          ) : !Array.isArray(list) ? (
                            <li className="py-1 pe-2 ps-9 text-xs text-danger">{browserErrorText(list, 'MongoDB', t)}</li>
                          ) : list.length === 0 ? (
                            <li className="py-1 pe-2 ps-9 text-xs text-text-muted">{t('databases.mongo.noCollections')}</li>
                          ) : (
                            list.map((coll) => {
                              const active = target?.db === db && target.coll === coll;
                              return (
                                <li key={coll} role="treeitem" aria-selected={active}>
                                  <button
                                    type="button"
                                    onClick={() => select({ db, coll })}
                                    className={cn(
                                      'block w-full truncate py-1.5 pe-2 ps-9 text-start font-mono text-xs transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/60',
                                      active
                                        ? 'bg-primary/10 font-medium text-primary'
                                        : 'text-text-secondary hover:bg-surface hover:text-foreground',
                                    )}
                                    dir="ltr"
                                    title={coll}
                                  >
                                    {coll}
                                  </button>
                                </li>
                              );
                            })
                          )}
                        </ul>
                      )}
                    </li>
                  );
                })}
              </ul>
            </nav>

            <div className="flex min-w-0 flex-col gap-3">
              {!target ? (
                <Empty className="flex-1 justify-center py-6">{t('databases.mongo.pickCollection')}</Empty>
              ) : (
                <>
                  <form
                    className="flex flex-col gap-1"
                    onSubmit={(e) => {
                      e.preventDefault();
                      applyFilter();
                    }}
                  >
                    <div className="flex items-center gap-2">
                      <Input
                        controlSize="sm"
                        value={filter}
                        onChange={(e) => {
                          setFilter(e.target.value);
                          setFilterError(null);
                        }}
                        placeholder={FILTER_PLACEHOLDER}
                        aria-label={t('databases.mongo.filter')}
                        aria-invalid={filterError ? true : undefined}
                        aria-describedby={filterError ? 'mongo-filter-error' : undefined}
                        className="font-mono"
                        dir="ltr"
                        spellCheck={false}
                      />
                      {(filter || applied) && (
                        <IconButton
                          size="sm"
                          label={t('databases.mongo.clearFilter')}
                          onClick={() => {
                            setFilter('');
                            setFilterError(null);
                            setApplied('');
                          }}
                          className="shrink-0"
                        >
                          <Icon name="dismiss" size={14} />
                        </IconButton>
                      )}
                      <Button size="sm" type="submit">
                        {t('databases.mongo.apply')}
                      </Button>
                    </div>
                    {filterError && (
                      <FieldError id="mongo-filter-error">{filterError}</FieldError>
                    )}
                  </form>

                  {error ? (
                    error.code === 'stopped' ? (
                      <BrowserState message={t('databases.browse.stopped', { engine: 'MongoDB' })} />
                    ) : (
                      <BrowserState
                        tone="danger"
                        message={browserErrorText(error, 'MongoDB', t)}
                        action={{ label: t('databases.browse.retry'), icon: 'refresh', onClick: () => void loadDocs(target, applied) }}
                      />
                    )
                  ) : loading && docs.length === 0 ? (
                    <SkeletonGroup label={t('common.loading')}><Skeleton className="h-40 rounded-lg" /></SkeletonGroup>
                  ) : docs.length === 0 ? (
                    applied ? (
                      <BrowserState message={t('databases.mongo.noMatches')} />
                    ) : (
                      <BrowserState
                        message={t('databases.mongo.empty', { coll: target.coll })}
                        action={{ label: t('databases.mongo.addDocument'), icon: 'plus', onClick: () => setAdding(true) }}
                      />
                    )
                  ) : (
                    <ul className="flex max-h-[65vh] flex-col gap-2 overflow-auto" aria-busy={loading}>
                      {docs.map((entry, i) => (
                        <DocCard
                          key={typeof entry.doc._id === 'object' ? JSON.stringify(entry.doc._id) : `${String(entry.doc._id)}-${i}`}
                          target={target}
                          entry={entry}
                          onRemoved={onRemoved}
                          onSaved={onSaved}
                        />
                      ))}
                      {total !== null && (
                        <li className="flex items-center justify-between gap-3 px-1 pt-1">
                          <span className="text-xs tabular-nums text-text-muted">
                            {t('databases.mongo.showing', {
                              shown: docs.length.toLocaleString(i18n.language),
                              total: total.toLocaleString(i18n.language),
                            })}
                          </span>
                          {docs.length < total && (
                            <Button size="sm" variant="ghost" busy={moreBusy} onClick={() => void loadMore()}>
                              {t('databases.browse.loadMore')}
                            </Button>
                          )}
                        </li>
                      )}
                    </ul>
                  )}
                </>
              )}
            </div>
          </div>
        )}
      </div>
      <AddDocumentModal
        open={adding}
        target={target}
        onClose={() => setAdding(false)}
        onAdded={(tg) => {
          setAdding(false);
          void onReloadDbs();
          setOpen((prev) => new Set(prev).add(tg.db));
          void loadCollections(tg.db);
          if (target && tg.db === target.db && tg.coll === target.coll) void loadDocs(target, applied);
          else select(tg);
        }}
      />
    </Section>
  );
}

const DocCard = memo(function DocCard({
  target,
  entry,
  onRemoved,
  onSaved,
}: {
  target: Target;
  entry: MongoEntry;
  onRemoved: (entry: MongoEntry) => void;
  onSaved: () => void;
}) {
  const { t } = useTranslation();
  const toast = useToast();
  const { doc, source } = entry;
  const [expanded, setExpanded] = useState(false);
  const [editText, setEditText] = useState<string | null>(null);
  const [editError, setEditError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  useDirtyFlag(editText !== null && source !== null && editText !== editableText(source));
  const [confirmDelete, setConfirmDelete] = useState(false);
  const { fields, more } = docSummary(doc);
  const id = idText(entry);
  const label = idLabel(doc);
  // A short document with an object/array still has more to show than its previews.
  const hasNested = fields.some(([, , kind]) => kind === 'container');

  const fail = (err: unknown) => {
    const e = toBrowserError(err);
    if (e.code === 'gone') onRemoved(entry);
    toast.error(browserErrorText(e, 'MongoDB', t), { reported: false });
  };

  const save = async () => {
    if (editText === null || !source) return;
    const bad = checkObjectText(editText, false);
    if (bad) {
      setEditError(jsonErrorText(bad, t));
      return;
    }
    const change = mongoSave(editText, source);
    if (!change) {
      setEditText(null);
      return;
    }
    setSaving(true);
    try {
      await unwrap(
        'doc' in change
          ? envkit.mongoBrowser.replace(target.db, target.coll, id, change.doc)
          : envkit.mongoBrowser.update(target.db, target.coll, id, change.set, change.unset),
      );
      toast.success(t('databases.mongo.saved'));
      setEditText(null);
      onSaved();
    } catch (err) {
      const e = toBrowserError(err);
      if (e.code === 'badJson') setEditError(browserErrorText(e, 'MongoDB', t));
      else fail(err);
    } finally {
      setSaving(false);
    }
  };

  const copyId = async () => {
    // A refused clipboard (no focus) has nothing to recover: stay quiet.
    if (await copyText(label.text)) toast.success(t('databases.mongo.idCopied'));
  };

  return (
    <li className="rounded-lg border border-border bg-background/40 transition-colors hover:bg-background/60">
      <div className="flex items-center gap-2 border-b border-border py-1 pe-1.5 ps-3">
        <span className="shrink-0 text-xs text-text-muted" dir="ltr">
          {label.objectId ? 'ObjectId' : '_id'}
        </span>
        <code className="min-w-0 truncate font-mono text-xs text-text-secondary" dir="ltr" title={label.text}>
          {label.text}
        </code>
        <IconButton size="sm" label={t('databases.mongo.copyId')} onClick={() => void copyId()} className={QUIET_ICON}>
          <Icon name="copy" size={14} />
        </IconButton>
        {editText === null && (
          <div className="ms-auto flex shrink-0 items-center gap-0.5">
            <IconButton
              size="sm"
              label={source ? t('databases.redis.edit') : t('databases.mongo.cantEdit')}
              disabled={!source}
              onClick={() => source && setEditText(editableText(source))}
              className={QUIET_ICON}
            >
              <Icon name="edit" size={14} />
            </IconButton>
            <IconButton
              size="sm"
              tone="danger"
              label={t('databases.redis.delete')}
              onClick={() => setConfirmDelete(true)}
              className={cn(QUIET_ICON, 'hover:bg-danger/10')}
            >
              <Icon name="trash" size={14} />
            </IconButton>
          </div>
        )}
      </div>
      {editText !== null ? (
        <div className="flex flex-col gap-2 p-3">
          <p className="text-xs text-text-secondary">
            {t('databases.mongo.idReadOnly')}{' '}
            <code className="font-mono text-foreground" dir="ltr">
              {previewValue(doc._id)}
            </code>
          </p>
          <Suspense fallback={<div className="min-h-56" />}>
            <JsonEditor
              value={editText}
              onChange={(v) => {
                setEditText(v);
                setEditError(null);
              }}
              onSave={() => void save()}
              label={t('databases.mongo.document')}
            />
          </Suspense>
          {editError && <FieldError>{editError}</FieldError>}
          <div className="flex flex-wrap justify-end gap-2">
            <Button size="sm" variant="ghost" onClick={() => setEditText(null)} disabled={saving}>
              {t('common.cancel')}
            </Button>
            <Button size="sm" variant="primary" busy={saving} onClick={() => void save()}>
              {t('common.save')}
            </Button>
          </div>
        </div>
      ) : (
        <div className="flex flex-col items-start gap-2 px-3 py-2.5">
          {expanded ? (
            <JsonView entry={entry} />
          ) : fields.length > 0 ? (
            <dl
              className="grid w-full grid-cols-[minmax(4rem,max-content)_minmax(0,1fr)] gap-x-5 gap-y-1 font-mono text-xs"
              dir="ltr"
            >
              {fields.map(([k, v, kind]) => (
                <Fragment key={k}>
                  <dt className="max-w-48 truncate text-text-muted" title={k}>
                    {k}
                  </dt>
                  <dd className={cn('truncate', VALUE_CLASS[kind])} title={v}>
                    {v}
                  </dd>
                </Fragment>
              ))}
            </dl>
          ) : null}
          {(more > 0 || expanded || hasNested) && (
            <button
              type="button"
              onClick={() => setExpanded((v) => !v)}
              aria-expanded={expanded}
              className="-ms-1 inline-flex items-center gap-1 rounded px-1 py-0.5 text-xs text-text-secondary transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
            >
              <Icon name={expanded ? 'chevronDown' : 'chevronRight'} size={12} className="rtl:-scale-x-100" />
              {expanded ? t('databases.mongo.collapse') : more > 0 ? t('databases.mongo.moreFields', { count: more }) : t('databases.mongo.expand')}
            </button>
          )}
        </div>
      )}
      <ConfirmModal
        awaitConfirm
        open={confirmDelete}
        title={t('databases.mongo.deleteTitle')}
        message={t('databases.mongo.deleteConfirm', { id: previewValue(doc._id) })}
        confirmLabel={t('databases.redis.delete')}
        onClose={() => setConfirmDelete(false)}
        onConfirm={async () => {
          try {
            await unwrap(envkit.mongoBrowser.delete(target.db, target.coll, id));
            setConfirmDelete(false);
            onRemoved(entry);
          } catch (err) {
            setConfirmDelete(false);
            fail(err);
          }
        }}
      />
    </li>
  );
});

function AddDocumentModal({
  open,
  target,
  onClose,
  onAdded,
}: {
  open: boolean;
  target: Target | null;
  onClose: () => void;
  onAdded: (target: Target) => void;
}) {
  const { t } = useTranslation();
  const toast = useToast();
  const [db, setDb] = useState('');
  const [coll, setColl] = useState('');
  const [text, setText] = useState(NEW_DOC);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (!open) return;
    setDb(target?.db ?? '');
    setColl(target?.coll ?? '');
    setText(NEW_DOC);
    setError(null);
  }, [open, target]);

  const submit = async () => {
    const bad = checkObjectText(text, false);
    if (bad) {
      setError(jsonErrorText(bad, t));
      return;
    }
    setBusy(true);
    try {
      await unwrap(envkit.mongoBrowser.insert(db.trim(), coll.trim(), text));
      toast.success(t('databases.mongo.added'));
      onAdded({ db: db.trim(), coll: coll.trim() });
    } catch (err) {
      setError(browserErrorText(toBrowserError(err), 'MongoDB', t));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal open={open} onClose={busy ? () => {} : onClose} title={t('databases.mongo.addDocument')} className="max-w-xl">
      <form
        className="flex flex-col gap-4"
        onSubmit={(e) => {
          e.preventDefault();
          if (db.trim() && coll.trim()) void submit();
        }}
      >
        {target ? (
          <p className="text-sm text-text-secondary">
            {t('databases.mongo.addTo')}{' '}
            <code className="font-mono text-foreground" dir="ltr">
              {target.db}.{target.coll}
            </code>
          </p>
        ) : (
          <div className="grid gap-3 sm:grid-cols-2">
            <Field label={t('databases.mongo.database')}>
              <Input value={db} onChange={(e) => setDb(e.target.value)} dir="ltr" className="font-mono" autoFocus />
            </Field>
            <Field label={t('databases.mongo.collection')}>
              <Input value={coll} onChange={(e) => setColl(e.target.value)} dir="ltr" className="font-mono" />
            </Field>
          </div>
        )}
        <Suspense fallback={<div className="min-h-56" />}>
          <JsonEditor
            value={text}
            onChange={(v) => {
              setText(v);
              setError(null);
            }}
            label={t('databases.mongo.document')}
          />
        </Suspense>
        {error && (
          <FieldError>{error}</FieldError>
        )}
        <div className="flex flex-wrap justify-end gap-2">
          <Button size="sm" variant="ghost" onClick={onClose} disabled={busy}>
            {t('common.cancel')}
          </Button>
          <Button size="sm" variant="primary" type="submit" busy={busy} disabled={!db.trim() || !coll.trim()}>
            {t('databases.redis.add')}
          </Button>
        </div>
      </form>
    </Modal>
  );
}
