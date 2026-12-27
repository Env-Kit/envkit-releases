import { memo, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Skeleton, SkeletonGroup } from '@/components/ui/Skeleton';
import { useTranslation } from 'react-i18next';
import type { TFunction } from 'i18next';
import { Button, Empty, Field, FieldError, IconButton, Input, SearchInput, Section, Textarea } from '@/components/ui/primitives';
import { Dropdown } from '@/components/ui/Dropdown';
import { Modal } from '@/components/ui/Modal';
import { OverflowMenu, type OverflowMenuItem } from '@/components/ui/OverflowMenu';
import { Icon } from '@/components/Icon';
import { envkit } from '@/lib/envkit';
import { formatBytes } from '@/lib/format';
import { useToast } from '@/lib/toast';
import { cn } from '@/lib/utils';
import { browserErrorText, toBrowserError, unwrap, type BrowserError } from '@/lib/data-browser';
import {
  buildKeyTree,
  formatDuration,
  formatHitRatio,
  parseEditText,
  prettyJson,
  hasBinary,
  toEditText,
  VALUE_PLACEHOLDER,
  type EditTextError,
  type KeyTreeNode,
} from '@/lib/redis-browser';
import type { RedisInfo, RedisKeyDetails, RedisWritableType } from '@shared/ipc';
import { scanPattern } from '@shared/redis-pattern';
import { BrowserState } from './BrowserState';
import { ConfirmModal } from '@/components/ConfirmModal';

const SEARCH_DEBOUNCE_MS = 250;
const WRITABLE_TYPES: readonly RedisWritableType[] = ['string', 'hash', 'list', 'set', 'zset'];
/** Expand every folder while searching, or when the list is short enough to scan by eye. */
const AUTO_EXPAND_MAX = 50;

type Detail =
  | { state: 'loading' }
  | { state: 'ready'; data: RedisKeyDetails }
  | { state: 'error'; error: BrowserError };

/**
 * Redis data browser: header numbers, a searchable key tree on the left, the
 * selected key's value on the right. No settings, no polling — it fetches on
 * open, on an action and on Refresh.
 */
export function RedisBrowser({ onStart, starting }: { onStart: () => void; starting: boolean }) {
  const { t, i18n } = useTranslation();
  const toast = useToast();
  const lang = i18n.language;
  const [db, setDb] = useState(0);
  const [info, setInfo] = useState<RedisInfo | null>(null);
  const [query, setQuery] = useState('');
  const [search, setSearch] = useState('');
  const [keys, setKeys] = useState<string[]>([]);
  const [cursor, setCursor] = useState('0');
  const [listing, setListing] = useState(true);
  const [moreBusy, setMoreBusy] = useState(false);
  const [error, setError] = useState<BrowserError | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [detail, setDetail] = useState<Detail | null>(null);
  const [toggled, setToggled] = useState<ReadonlySet<string>>(new Set());
  const [adding, setAdding] = useState(false);
  const [flushing, setFlushing] = useState(false);
  const listSeq = useRef(0);
  const detailSeq = useRef(0);

  useEffect(() => {
    const id = setTimeout(() => setSearch(query), SEARCH_DEBOUNCE_MS);
    return () => clearTimeout(id);
  }, [query]);

  const loadInfo = useCallback(async () => {
    try {
      setInfo(await unwrap(envkit.redisBrowser.info()));
    } catch (err) {
      setError(toBrowserError(err));
    }
  }, []);

  const loadKeys = useCallback(async () => {
    const seq = ++listSeq.current;
    setListing(true);
    try {
      const page = await unwrap(envkit.redisBrowser.scan(db, search));
      if (seq !== listSeq.current) return;
      setKeys(page.keys);
      setCursor(page.cursor);
      setError(null);
    } catch (err) {
      if (seq === listSeq.current) setError(toBrowserError(err));
    } finally {
      if (seq === listSeq.current) setListing(false);
    }
  }, [db, search]);

  const reload = useCallback(() => {
    void loadInfo();
    void loadKeys();
  }, [loadInfo, loadKeys]);

  useEffect(() => {
    void loadInfo();
  }, [loadInfo]);
  useEffect(() => {
    void loadKeys();
  }, [loadKeys]);

  const loadMore = async () => {
    const seq = listSeq.current;
    setMoreBusy(true);
    try {
      const page = await unwrap(envkit.redisBrowser.scan(db, search, cursor));
      if (seq !== listSeq.current) return;
      setKeys((prev) => [...new Set([...prev, ...page.keys])]);
      setCursor(page.cursor);
    } catch (err) {
      setError(toBrowserError(err));
    } finally {
      setMoreBusy(false);
    }
  };

  const dropKey = useCallback((key: string) => {
    setKeys((prev) => prev.filter((k) => k !== key));
    setSelected((s) => (s === key ? null : s));
  }, []);

  const open = useCallback(
    async (key: string) => {
      const seq = ++detailSeq.current;
      setSelected(key);
      setDetail({ state: 'loading' });
      try {
        const data = await unwrap(envkit.redisBrowser.get(db, key));
        if (seq === detailSeq.current) setDetail({ state: 'ready', data });
      } catch (err) {
        if (seq !== detailSeq.current) return;
        const e = toBrowserError(err);
        if (e.code === 'gone') {
          dropKey(key);
          toast.info(t('databases.redis.keyGone'));
          setDetail(null);
        } else {
          setDetail({ state: 'error', error: e });
        }
      }
    },
    [db, dropKey, t, toast],
  );

  const changeDb = (next: number) => {
    setDb(next);
    setSelected(null);
    setDetail(null);
  };

  const tree = useMemo(() => buildKeyTree(keys), [keys]);
  const autoExpand = search.trim() !== '' || keys.length <= AUTO_EXPAND_MAX;
  const toggle = useCallback((id: string) => {
    setToggled((prev) => {
      const next = new Set(prev);
      if (!next.delete(id)) next.add(id);
      return next;
    });
  }, []);

  if (error && !keys.length && error.code === 'stopped') {
    return (
      <BrowserState
        message={t('databases.browse.stopped', { engine: 'Redis' })}
        action={{ label: t('common.start'), icon: 'play', primary: true, busy: starting, onClick: onStart }}
      />
    );
  }
  if (error && !keys.length) {
    return (
      <BrowserState
        tone="danger"
        message={browserErrorText(error, 'Redis', t)}
        action={{ label: t('databases.browse.retry'), icon: 'refresh', onClick: reload }}
      />
    );
  }

  const dbs = [...new Set([...(info?.dbsWithKeys ?? []), db])].sort((a, b) => a - b);
  const hits = formatHitRatio(info?.hitRatio ?? null, lang);
  const menu: OverflowMenuItem[] = [
    { id: 'flush', label: t('databases.redis.flushDb', { db }), icon: 'trash', danger: true, onSelect: () => setFlushing(true) },
  ];
  const empty = !listing && keys.length === 0;

  return (
    <Section>
      <div className="flex flex-col gap-4">
        <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
          <dl className="flex flex-wrap items-center gap-x-4 gap-y-1 text-xs text-text-secondary">
            <Stat label={t('databases.redis.keys')} value={info ? info.keys.toLocaleString(lang) : '…'} />
            <Stat label={t('databases.redis.memory')} value={info ? formatBytes(info.usedMemoryBytes) : '…'} />
            <Stat label={t('databases.redis.hits')} value={hits ?? '—'} />
          </dl>
          <div className="ms-auto flex items-center gap-2">
            {dbs.length > 1 && (
              <Dropdown
                controlSize="sm"
                value={String(db)}
                onChange={(v) => changeDb(Number(v))}
                ariaLabel={t('databases.redis.database')}
                className="w-40"
                options={dbs.map((n) => ({ value: String(n), label: t('databases.redis.dbOption', { db: n }) }))}
              />
            )}
            <IconButton size="sm" label={t('databases.reload')} busy={listing} onClick={reload}>
              <Icon name="refresh" />
            </IconButton>
            <Button size="sm" onClick={() => setAdding(true)}>
              <Icon name="plus" />
              {t('databases.redis.addKey')}
            </Button>
            <OverflowMenu items={menu} label={t('databases.browse.more')} size="sm" />
          </div>
        </div>

        {empty && !search.trim() ? (
          <BrowserState
            message={t('databases.redis.empty', { db })}
            action={{ label: t('databases.redis.addKey'), icon: 'plus', onClick: () => setAdding(true) }}
          />
        ) : (
          <div className="grid min-h-80 gap-4 md:grid-cols-[minmax(14rem,2fr)_3fr]">
            <div className="flex min-w-0 flex-col gap-2">
              <SearchInput
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder={t('databases.redis.search')}
                aria-label={t('databases.redis.search')}
                aria-describedby="redis-search-hint"
                dir="ltr"
              />
              <SearchPatternHint id="redis-search-hint" query={query} />
              <div className="max-h-[60vh] min-h-40 overflow-auto rounded-lg border border-border" aria-busy={listing}>
                {empty ? (
                  <p className="p-3 text-sm text-text-muted">{t('databases.redis.noMatches', { query: search.trim() })}</p>
                ) : (
                  <ul role="tree" aria-label={t('databases.redis.keys')} className="py-1">
                    {tree.map((node) => (
                      <TreeRow
                        key={node.id}
                        node={node}
                        depth={0}
                        autoExpand={autoExpand}
                        toggled={toggled}
                        selected={selected}
                        onToggle={toggle}
                        onOpen={open}
                      />
                    ))}
                  </ul>
                )}
                {cursor !== '0' && !listing && (
                  <div className="border-t border-border p-2">
                    <Button size="sm" variant="ghost" busy={moreBusy} onClick={() => void loadMore()} className="w-full">
                      {t('databases.browse.loadMore')}
                    </Button>
                  </div>
                )}
              </div>
            </div>
            <ValuePane
              db={db}
              keyName={selected}
              detail={detail}
              onReload={(key) => void open(key)}
              onDeleted={(key) => {
                dropKey(key);
                setDetail(null);
                void loadInfo();
              }}
            />
          </div>
        )}
      </div>
      <AddKeyModal
        open={adding}
        db={db}
        onClose={() => setAdding(false)}
        onAdded={(key) => {
          setAdding(false);
          setKeys((prev) => (prev.includes(key) ? prev : [...prev, key]));
          void loadInfo();
          void open(key);
        }}
      />
      <FlushModal
        open={flushing}
        db={db}
        onClose={() => setFlushing(false)}
        onFlushed={() => {
          setFlushing(false);
          setSelected(null);
          setDetail(null);
          reload();
        }}
      />
    </Section>
  );
}

/** Under the search field: the SCAN pattern a query becomes, or how search works. */
export function SearchPatternHint({ id, query }: { id: string; query: string }) {
  const { t } = useTranslation();
  return (
    <p id={id} className="text-xs text-text-muted">
      {query.trim() ? (
        <>
          {t('databases.redis.pattern')}{' '}
          <code className="font-mono text-foreground" dir="ltr">
            {scanPattern(query)}
          </code>
        </>
      ) : (
        t('databases.redis.searchHint')
      )}
    </p>
  );
}

function Stat({ label, value }: { label: string; value: string }) {
  return (
    <div className="flex items-center gap-1.5">
      <dt className="text-text-muted">{label}</dt>
      <dd className="font-mono text-foreground" dir="ltr">
        {value}
      </dd>
    </div>
  );
}

const TreeRow = memo(function TreeRow({
  node,
  depth,
  autoExpand,
  toggled,
  selected,
  onToggle,
  onOpen,
}: {
  node: KeyTreeNode;
  depth: number;
  autoExpand: boolean;
  toggled: ReadonlySet<string>;
  selected: string | null;
  onToggle: (id: string) => void;
  onOpen: (key: string) => void;
}) {
  const indent = { paddingInlineStart: `${0.5 + depth * 1}rem` };
  if (node.key !== undefined) {
    const active = node.key === selected;
    return (
      <li role="treeitem" aria-selected={active}>
        <button
          type="button"
          onClick={() => onOpen(node.key!)}
          style={indent}
          className={cn(
            'block w-full truncate py-1 pe-2 text-start font-mono text-xs transition-colors hover:bg-surface focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60',
            active ? 'bg-primary/10 text-primary' : 'text-foreground',
          )}
          dir="ltr"
          title={node.key}
        >
          {node.key}
        </button>
      </li>
    );
  }
  const expanded = autoExpand !== toggled.has(node.id);
  return (
    <li role="treeitem" aria-expanded={expanded}>
      <button
        type="button"
        onClick={() => onToggle(node.id)}
        style={indent}
        className="flex w-full items-center gap-1 py-1 pe-2 text-start text-xs text-text-secondary transition-colors hover:bg-surface focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
      >
        <Icon name={expanded ? 'chevronDown' : 'chevronRight'} size={12} className="shrink-0 rtl:-scale-x-100" />
        <span className="truncate font-mono" dir="ltr">
          {node.label}
        </span>
        <span className="shrink-0 text-text-muted">({node.count})</span>
      </button>
      {expanded && (
        <ul role="group">
          {node.children!.map((child) => (
            <TreeRow
              key={child.id}
              node={child}
              depth={depth + 1}
              autoExpand={autoExpand}
              toggled={toggled}
              selected={selected}
              onToggle={onToggle}
              onOpen={onOpen}
            />
          ))}
        </ul>
      )}
    </li>
  );
});

function editErrorText(error: EditTextError, type: RedisWritableType, t: TFunction): string {
  if (error === 'json') return t('databases.redis.invalidJson');
  if (error === 'empty') return t('databases.redis.emptyValue');
  return t('databases.redis.wrongShape', { example: VALUE_PLACEHOLDER[type] });
}

function ValuePane({
  db,
  keyName,
  detail,
  onReload,
  onDeleted,
}: {
  db: number;
  keyName: string | null;
  detail: Detail | null;
  onReload: (key: string) => void;
  onDeleted: (key: string) => void;
}) {
  const { t, i18n } = useTranslation();
  const toast = useToast();
  const [editText, setEditText] = useState<string | null>(null);
  const [editError, setEditError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [customTtl, setCustomTtl] = useState(false);

  // A different key (or a fresh read) leaves edit mode.
  useEffect(() => {
    setEditText(null);
    setEditError(null);
  }, [keyName, detail]);

  if (!keyName || !detail) {
    return (
      <Empty className="justify-center py-6">{t('databases.redis.pickKey')}</Empty>
    );
  }
  if (detail.state === 'loading') {
    return <SkeletonGroup label={t('common.loading')}><Skeleton className="h-48 rounded-lg" /></SkeletonGroup>;
  }
  if (detail.state === 'error') {
    return (
      <BrowserState
        tone="danger"
        message={browserErrorText(detail.error, 'Redis', t)}
        action={{ label: t('databases.browse.retry'), icon: 'refresh', onClick: () => onReload(keyName) }}
      />
    );
  }

  const d = detail.data;
  const binary = hasBinary(d);
  const editable = d.type !== 'stream' && !d.truncated && !binary;
  const fail = (err: unknown) => {
    const e = toBrowserError(err);
    if (e.code === 'gone') onDeleted(keyName);
    toast.error(browserErrorText(e, 'Redis', t), { reported: false });
  };

  const save = async () => {
    if (editText === null || d.type === 'stream') return;
    const parsed = parseEditText(d.type, editText);
    if (!parsed.ok) {
      setEditError(editErrorText(parsed.error, d.type, t));
      return;
    }
    setSaving(true);
    try {
      await unwrap(envkit.redisBrowser.set(db, keyName, parsed.value, 'replace'));
      toast.success(t('databases.redis.saved'));
      onReload(keyName);
    } catch (err) {
      fail(err);
    } finally {
      setSaving(false);
    }
  };

  const setExpiry = async (seconds: number | null) => {
    try {
      await unwrap(envkit.redisBrowser.expire(db, keyName, seconds));
      onReload(keyName);
    } catch (err) {
      fail(err);
    }
  };

  const ttlMenu: OverflowMenuItem[] = [
    { id: 'none', label: t('databases.redis.ttlNone'), onSelect: () => void setExpiry(null) },
    { id: 'hour', label: t('databases.redis.ttlHour'), onSelect: () => void setExpiry(3_600) },
    { id: 'day', label: t('databases.redis.ttlDay'), onSelect: () => void setExpiry(86_400) },
    { id: 'custom', label: t('databases.redis.ttlCustom'), onSelect: () => setCustomTtl(true) },
  ];

  return (
    <div className="flex min-w-0 flex-col gap-3">
      <div className="flex min-w-0 flex-col gap-1">
        <h3 className="break-all font-mono text-sm font-semibold text-foreground" dir="ltr">
          {keyName}
        </h3>
        <div className="flex flex-wrap items-center gap-x-2 text-xs text-text-secondary">
          <span className="font-mono" dir="ltr">
            {d.type}
          </span>
          <span aria-hidden="true">·</span>
          <span>
            {d.ttlSeconds === null
              ? t('databases.redis.noExpiry')
              : t('databases.redis.expiresIn', { time: formatDuration(d.ttlSeconds, i18n.language) })}
          </span>
          <OverflowMenu items={ttlMenu} label={t('databases.redis.expiry')} size="sm" />
        </div>
      </div>

      {d.truncated && (
        <p className="text-xs text-text-muted">
          {d.type === 'string'
            ? t('databases.redis.truncatedString', { size: formatBytes(d.length) })
            : t('databases.redis.truncatedItems', { shown: d.value.length, total: d.length.toLocaleString(i18n.language) })}
        </p>
      )}
      {d.type === 'stream' && <p className="text-xs text-text-muted">{t('databases.redis.streamReadOnly')}</p>}
      {binary && d.type !== 'stream' && <p className="text-xs text-text-muted">{t('databases.redis.binaryReadOnly')}</p>}

      {editText !== null ? (
        <div className="flex flex-col gap-2">
          <Textarea
            value={editText}
            onChange={(e) => {
              setEditText(e.target.value);
              setEditError(null);
            }}
            rows={12}
            className="font-mono text-xs"
            dir="ltr"
            spellCheck={false}
            aria-label={t('databases.redis.value')}
            aria-invalid={editError ? true : undefined}
            aria-describedby={editError ? 'redis-edit-error' : undefined}
          />
          {editError && (
            <FieldError id="redis-edit-error">{editError}</FieldError>
          )}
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
        <>
          <ValueView details={d} />
          <div className="flex flex-wrap justify-end gap-2">
            {editable && (
              <Button size="sm" onClick={() => setEditText(toEditText(d))}>
                <Icon name="edit" />
                {t('databases.redis.edit')}
              </Button>
            )}
            <Button size="sm" variant="danger" onClick={() => setConfirmDelete(true)}>
              <Icon name="trash" />
              {t('databases.redis.delete')}
            </Button>
          </div>
        </>
      )}

      <ConfirmModal
        awaitConfirm
        open={confirmDelete}
        title={t('databases.redis.deleteTitle')}
        message={t('databases.redis.deleteConfirm', { key: keyName })}
        confirmLabel={t('databases.redis.delete')}
        onClose={() => setConfirmDelete(false)}
        onConfirm={async () => {
          try {
            await unwrap(envkit.redisBrowser.delete(db, keyName));
            setConfirmDelete(false);
            onDeleted(keyName);
          } catch (err) {
            fail(err);
          }
        }}
      />
      <CustomTtlModal
        open={customTtl}
        onClose={() => setCustomTtl(false)}
        onSet={async (seconds) => {
          setCustomTtl(false);
          await setExpiry(seconds);
        }}
      />
    </div>
  );
}

/** A key's value, read-first, by type. */
function ValueView({ details: d }: { details: RedisKeyDetails }) {
  const { t } = useTranslation();
  const box = 'max-h-[50vh] overflow-auto rounded-lg border border-border bg-background/40 p-3 font-mono text-xs text-foreground';
  if (d.type === 'string') {
    return (
      <pre className={cn(box, 'whitespace-pre-wrap break-all')} dir="ltr">
        {prettyJson(d.value) ?? d.value}
      </pre>
    );
  }
  if (d.type === 'list' || d.type === 'set') {
    return (
      <ol className={box} dir="ltr">
        {d.value.map((v, i) => (
          <li key={i} className="flex gap-3 py-0.5">
            {d.type === 'list' && <span className="w-8 shrink-0 text-end text-text-muted">{i}</span>}
            <span className="break-all">{v}</span>
          </li>
        ))}
      </ol>
    );
  }
  if (d.type === 'stream') {
    return (
      <ol className={box} dir="ltr">
        {d.value.map((e) => (
          <li key={e.id} className="py-1">
            <span className="text-text-muted">{e.id}</span>
            {e.fields.map(([k, v], i) => (
              <div key={i} className="ps-4 break-all">
                {k}: {v}
              </div>
            ))}
          </li>
        ))}
      </ol>
    );
  }
  const [left, right] =
    d.type === 'hash' ? [t('databases.redis.field'), t('databases.redis.value')] : [t('databases.redis.member'), t('databases.redis.score')];
  return (
    <div className={box} dir="ltr">
      <table className="w-full border-collapse text-start">
        <thead>
          <tr className="text-text-muted">
            <th className="pe-3 pb-1 text-start font-normal">{left}</th>
            <th className="pb-1 text-start font-normal">{right}</th>
          </tr>
        </thead>
        <tbody>
          {d.value.map(([a, b], i) => (
            <tr key={i} className="align-top">
              <td className="break-all pe-3 py-0.5">{a}</td>
              <td className="break-all py-0.5">{b}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function FlushModal({
  open,
  db,
  onClose,
  onFlushed,
}: {
  open: boolean;
  db: number;
  onClose: () => void;
  onFlushed: () => void;
}) {
  const { t } = useTranslation();
  const toast = useToast();
  const [typed, setTyped] = useState('');
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (open) setTyped('');
  }, [open]);
  const flush = async () => {
    setBusy(true);
    try {
      await unwrap(envkit.redisBrowser.flushDb(db));
      toast.success(t('databases.redis.flushed', { db }));
      onFlushed();
    } catch (err) {
      toast.error(browserErrorText(toBrowserError(err), 'Redis', t), { reported: false });
    } finally {
      setBusy(false);
    }
  };
  return (
    <Modal open={open} onClose={busy ? () => {} : onClose} title={t('databases.redis.flushTitle', { db })}>
      <form
        className="flex flex-col gap-4"
        onSubmit={(e) => {
          e.preventDefault();
          if (typed.trim() === String(db)) void flush();
        }}
      >
        <p className="text-sm text-text-secondary">{t('databases.redis.flushConfirm', { db })}</p>
        <Field label={t('databases.redis.flushType', { db })}>
          <Input value={typed} onChange={(e) => setTyped(e.target.value)} inputMode="numeric" autoFocus dir="ltr" />
        </Field>
        <div className="flex flex-wrap justify-end gap-2">
          <Button size="sm" variant="ghost" onClick={onClose} disabled={busy}>
            {t('common.cancel')}
          </Button>
          <Button size="sm" variant="danger" type="submit" busy={busy} disabled={typed.trim() !== String(db)}>
            {t('databases.redis.flush')}
          </Button>
        </div>
      </form>
    </Modal>
  );
}

function CustomTtlModal({
  open,
  onClose,
  onSet,
}: {
  open: boolean;
  onClose: () => void;
  onSet: (seconds: number) => Promise<void>;
}) {
  const { t } = useTranslation();
  const [value, setValue] = useState('');
  const seconds = Number(value);
  const valid = Number.isInteger(seconds) && seconds >= 1;
  useEffect(() => {
    if (open) setValue('');
  }, [open]);
  return (
    <Modal open={open} onClose={onClose} title={t('databases.redis.ttlCustomTitle')}>
      <form
        className="flex flex-col gap-4"
        onSubmit={(e) => {
          e.preventDefault();
          if (valid) void onSet(seconds);
        }}
      >
        <Field label={t('databases.redis.ttlSeconds')}>
          <Input type="number" min={1} step={1} value={value} onChange={(e) => setValue(e.target.value)} autoFocus dir="ltr" />
        </Field>
        <div className="flex flex-wrap justify-end gap-2">
          <Button size="sm" variant="ghost" onClick={onClose}>
            {t('common.cancel')}
          </Button>
          <Button size="sm" variant="primary" type="submit" disabled={!valid}>
            {t('common.save')}
          </Button>
        </div>
      </form>
    </Modal>
  );
}

function AddKeyModal({
  open,
  db,
  onClose,
  onAdded,
}: {
  open: boolean;
  db: number;
  onClose: () => void;
  onAdded: (key: string) => void;
}) {
  const { t } = useTranslation();
  const [name, setName] = useState('');
  const [type, setType] = useState<RedisWritableType>('string');
  const [text, setText] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (!open) return;
    setName('');
    setType('string');
    setText('');
    setError(null);
  }, [open]);

  const submit = async () => {
    const parsed = parseEditText(type, text);
    if (!parsed.ok) {
      setError(editErrorText(parsed.error, type, t));
      return;
    }
    setBusy(true);
    try {
      await unwrap(envkit.redisBrowser.set(db, name, parsed.value, 'create'));
      onAdded(name);
    } catch (err) {
      setError(browserErrorText(toBrowserError(err), 'Redis', t));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal open={open} onClose={busy ? () => {} : onClose} title={t('databases.redis.addKey')} className="max-w-lg">
      <form
        className="flex flex-col gap-4"
        onSubmit={(e) => {
          e.preventDefault();
          if (name) void submit();
        }}
      >
        <Field label={t('databases.redis.keyName')}>
          <Input value={name} onChange={(e) => setName(e.target.value)} autoFocus dir="ltr" className="font-mono" />
        </Field>
        <Field label={t('databases.redis.type')}>
          <Dropdown
            value={type}
            onChange={setType}
            options={WRITABLE_TYPES.map((ty) => ({ value: ty, label: ty }))}
          />
        </Field>
        <Field label={t('databases.redis.value')}>
          <Textarea
            value={text}
            onChange={(e) => {
              setText(e.target.value);
              setError(null);
            }}
            rows={6}
            placeholder={VALUE_PLACEHOLDER[type]}
            className="font-mono text-xs"
            dir="ltr"
            spellCheck={false}
          />
        </Field>
        {error && (
          <FieldError>{error}</FieldError>
        )}
        <div className="flex flex-wrap justify-end gap-2">
          <Button size="sm" variant="ghost" onClick={onClose} disabled={busy}>
            {t('common.cancel')}
          </Button>
          <Button size="sm" variant="primary" type="submit" busy={busy} disabled={!name}>
            {t('databases.redis.add')}
          </Button>
        </div>
      </form>
    </Modal>
  );
}
