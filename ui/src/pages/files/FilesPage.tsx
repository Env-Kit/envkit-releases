/**
 * Files (the Rust app's envkitd only): a file manager for servers over SFTP (the saved SSH
 * sessions of Servers, jump hosts included) and storage over FTP / FTPS (saved here, the
 * password in the system keyring). The rail on the left lists the connections; the
 * picked one's files fill the rest, one tab per open server; "Show this computer" puts the local
 * pane back next to it. The queue below runs the copies. Nothing polls: one long-poll
 * (files.watch) wakes the page when the queue or a connection changes, and it stops while the
 * window is hidden.
 */
import { useCallback, useEffect, useMemo, useRef, useState, type CSSProperties, type PointerEvent as ReactPointerEvent, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { useSearchParams } from 'react-router-dom';
import type { FilesConnView, FilesRoots, FilesSource, StorageConn, StorageKind, XferJob } from '@shared/files';
import type { SshSession, SshSessionsList } from '@shared/ssh';
import { Icon } from '@/components/Icon';
import { Button, Empty, IconButton } from '@/components/ui/primitives';
import { useColumnPrefs } from '@/lib/file-columns';
import { cn } from '@/lib/utils';
import { envkit } from '@/lib/envkit';
import { jobSessions, LOCAL, needsSignIn, pushRecent, removeBookmark, retryAfterSignIn, type Bookmark } from '@/lib/files';
import { allEnvs, envOf } from '@/lib/ssh-env';
import { useToast } from '@/lib/toast';
import { SessionEditor } from '../ssh/SessionEditor';
import { Commander } from './Commander';
import { ConnSidebar, connStateKey, isPlain, storageSub } from './ConnSidebar';
import { localServiceOf } from './s3-presets';
import { commanderKey, FILES_LOCAL_KEY, filesLastSeen, filesPageMemo, paneScroll, pruneCommanders, recallCommander } from './files-memo';
import { QueueDrawer } from './QueueDrawer';
import { StorageEditor } from './StorageEditor';
import { useConfirm } from '@/lib/use-confirm';
import { useContextActions, type ContextAction } from '@/lib/context-actions';
import { useSeenFeature } from '@/lib/seen-feature';
import { afterClose, dropMarker, isOutsideWindow, moveTabTo, onTabsReceived, openTab, setDropSlot, stripIndex, TAB_DRAG_THRESHOLD, tabRef, type FilesTab } from './files-tabs';
import { packFiles } from './files-carry';
import { carry } from '@/lib/tab-carry';
import { ghostDrag, ghostStart, tabDragApi, useTabDropTarget, type GhostDrag } from '@/lib/tab-drag';

export { afterClose, openTab, type FilesTab } from './files-tabs';

const errText = (e: unknown) => (e instanceof Error ? e.message : e && typeof e === 'object' && 'message' in e ? String((e as { message?: unknown }).message ?? '') : String(e));

const BOOKMARKS_KEY = 'envkit.files.bookmarks';
const RECENT_KEY = 'envkit.files.recent';
const QUEUE_KEY = 'envkit.files.queueOpen';
const LOCAL_KEY = FILES_LOCAL_KEY;

function readJson<T>(key: string, fallback: T): T {
  try {
    const v = JSON.parse(localStorage.getItem(key) ?? 'null') as unknown;
    return Array.isArray(v) ? (v as T) : fallback;
  } catch {
    return fallback;
  }
}

/** What Commander shows for an SSH session. */
export function sshSource(s: SshSession): FilesSource {
  return { key: s.id, conn: `ssh:${s.id}`, name: s.name, sub: `${s.user ? `${s.user}@` : ''}${s.host}${s.port && s.port !== 22 ? `:${s.port}` : ''}`, ssh: true, icon: 'server' };
}

/** What Commander shows for a storage connection. */
export function storageSource(c: StorageConn): FilesSource {
  const localService = localServiceOf(c.preset) ?? undefined;
  return { key: c.conn, conn: c.conn, name: c.name, sub: storageSub(c), ssh: false, icon: c.kind === 's3' ? 'box' : 'network', insecure: isPlain(c), ...(localService ? { localService } : {}) };
}

/** A tab being dragged: where the pointer is, where it would land, or out of the window. */
interface TabDrag {
  id: string;
  x: number;
  y: number;
  dx: number;
  out: boolean;
  index: number;
  /** No shell ghost follows the pointer (none here, or it failed): the page draws its own. */
  pageGhost: boolean;
}

/** One strip tab: its right-click menu (the same moves as a drag). */
function FilesTabItem({ actions, children, ...rest }: { actions: () => ContextAction[]; children: ReactNode; className: string; 'data-fv-tab': string; style?: CSSProperties }) {
  const ref = useRef<HTMLDivElement>(null);
  useContextActions(ref, actions);
  return (
    <div ref={ref} data-context-row {...rest}>
      {children}
    </div>
  );
}

const rtl = () => document.documentElement.dir === 'rtl';
const theme = (): 'light' | 'dark' => (document.documentElement.classList.contains('dark') ? 'dark' : 'light');

/**
 * `mode`: the main window's page, or a Files window of its own (files.html): there the tabs come
 * from the shell, and the window closes when its last tab moves away.
 */
export function FilesPage({ mode = 'main' }: { mode?: 'main' | 'window' } = {}) {
  const { t } = useTranslation();
  const toast = useToast();
  const { confirm, dialog } = useConfirm();
  const api = envkit.files;
  const [params, setParams] = useSearchParams();
  const [list, setList] = useState<SshSessionsList | null>(() => filesLastSeen.sessions);
  const [conns, setConns] = useState<FilesConnView[]>(() => filesLastSeen.conns);
  useEffect(() => {
    filesLastSeen.sessions = list;
    filesLastSeen.conns = conns;
  }, [list, conns]);
  const [jobs, setJobs] = useState<XferJob[]>([]);
  const [roots, setRoots] = useState<FilesRoots | null>(null);
  // Kept while on another page (files-memo.ts): the tabs, the one in front, this computer's pane.
  const [tabs, setTabs] = useState<FilesTab[]>(() => filesPageMemo.get().tabs);
  const [activeId, setActiveId] = useState<string | null>(() => filesPageMemo.get().activeId);
  const [localOpen, setLocalOpen] = useState<{ path: string | null; n: number }>(() => filesPageMemo.get().localOpen);
  useEffect(() => {
    filesPageMemo.set({ tabs, activeId, localOpen });
    pruneCommanders([...tabs.map((x) => commanderKey(x.sessionId, x.n)), commanderKey(null, localOpen.n)]);
  }, [tabs, activeId, localOpen]);
  // A tab sent here from another window (files-tabs receiveTab): the kept state already has it.
  useEffect(
    () =>
      onTabsReceived(() => {
        const m = filesPageMemo.get();
        setTabs(m.tabs);
        setActiveId(m.activeId);
      }),
    [],
  );
  const [showLocal, setShowLocalState] = useState(() => localStorage.getItem(LOCAL_KEY) === '1');
  const [editing, setEditing] = useState<number | null>(null);
  const [storage, setStorage] = useState<StorageConn[]>(() => filesLastSeen.storage);
  useEffect(() => {
    filesLastSeen.storage = storage;
  }, [storage]);
  const [storeEdit, setStoreEdit] = useState<{ conn: StorageConn | null; kind: StorageKind; n: number } | null>(null);
  const [columns, setColumns] = useColumnPrefs('files');
  const [bookmarks, setBookmarks] = useState<Bookmark[]>(() => readJson(BOOKMARKS_KEY, []));
  const [recent, setRecent] = useState<string[]>(() => readJson(RECENT_KEY, []));
  const [queueOpen, setQueueOpen] = useState(() => localStorage.getItem(QUEUE_KEY) === '1');
  const [drag, setDrag] = useState<TabDrag | null>(null);
  const stripRef = useRef<HTMLDivElement>(null);
  const dragEnded = useRef(0);
  const tearFeature = useSeenFeature('feat-files-tab-window');
  // Another window's tab dragged over this one: the strip shows where it lands (lib/tab-drag.ts).
  const over = useTabDropTarget('files');
  const envs = useMemo(() => allEnvs(list?.envs, t), [list?.envs, t]);

  const refreshState = useCallback(async () => {
    if (!api) return;
    const [c, j] = await Promise.all([api.conns().catch(() => null), api.jobs().catch(() => null)]);
    if (c) setConns(c);
    if (j) setJobs(j);
  }, [api]);

  const loadSessions = useCallback(
    () =>
      envkit.ssh
        ?.sessions()
        .then((l) => {
          setList(l);
          return l;
        })
        .catch(() => {
          const l = { sessions: [], groups: [] };
          setList((cur) => cur ?? l);
          return l;
        }),
    [],
  );
  const setShowLocal = (on: boolean) => {
    setShowLocalState(on);
    localStorage.setItem(LOCAL_KEY, on ? '1' : '0');
  };

  const loadStorage = useCallback(
    () =>
      api?.storage
        .list()
        .then((r) => {
          setStorage(r.connections);
          return r.connections;
        })
        .catch(() => [] as StorageConn[]),
    [api],
  );

  useEffect(() => {
    if (!api) return;
    void loadSessions();
    void loadStorage();
    void api.roots().then(setRoots, (e) => toast.error(errText(e)));
    void refreshState();
  }, [api, refreshState, toast, loadSessions, loadStorage]);

  // One long-poll at a time while the window is visible; a hidden window waits for it to show.
  useEffect(() => {
    if (!api) return;
    let alive = true;
    let since = 0;
    const visible = () =>
      new Promise<void>((resolve) => {
        if (!document.hidden) return resolve();
        const on = () => {
          if (!document.hidden) {
            document.removeEventListener('visibilitychange', on);
            resolve();
          }
        };
        document.addEventListener('visibilitychange', on);
      });
    void (async () => {
      while (alive) {
        await visible();
        if (!alive) return;
        try {
          const r = await api.watch(since);
          if (!alive) return;
          if (r.seq !== since) {
            since = r.seq;
            await refreshState();
          }
        } catch {
          await new Promise((r) => setTimeout(r, 3000));
        }
      }
    })();
    return () => {
      alive = false;
    };
  }, [api, refreshState]);

  const saveBookmarks = (b: Bookmark[]) => {
    setBookmarks(b);
    localStorage.setItem(BOOKMARKS_KEY, JSON.stringify(b));
  };

  const start = useCallback(
    async (sessionId: string | null, path?: string | null, localPath?: string | null) => {
      if (!sessionId) {
        // This computer: its pane comes back (next to the server shown, or on its own).
        setShowLocalState(true);
        localStorage.setItem(LOCAL_KEY, '1');
        if (localPath) {
          if (activeId) setTabs((ts) => openTab(ts, activeId, null, localPath));
          else setLocalOpen((o) => ({ path: localPath, n: o.n + 1 }));
        }
        return;
      }
      setTabs((ts) => openTab(ts, sessionId, path ?? null, localPath ?? null));
      setActiveId(sessionId);
      if (!api) return;
      setRecent((r) => {
        const next = pushRecent(r, sessionId);
        localStorage.setItem(RECENT_KEY, JSON.stringify(next));
        return next;
      });
      const live = conns.find((c) => c.sessionId === sessionId);
      if (live && live.state.phase !== 'closed' && live.state.phase !== 'failed') return;
      try {
        await api.connect(sessionId);
      } catch (e) {
        toast.error(errText(e));
      }
      void refreshState();
    },
    [api, conns, refreshState, toast, activeId],
  );

  // Resume / Retry open the job's server by themselves; when it needs the user (a password, a
  // host key: the job fails as AUTH) the server's prompt is shown once, and the job is retried as
  // soon as it is connected.
  const continued = useRef(new Set<string>());
  const retryWhenUp = useRef(new Set<string>());
  const signIn = useCallback(
    (j: XferJob) => {
      const sid = jobSessions(j)[0];
      if (!sid) return;
      retryWhenUp.current.add(j.id);
      // Its tab already open: the prompt is there (connect again shows it, without a remount).
      if (tabs.some((x) => x.sessionId === sid)) {
        setActiveId(sid);
        void api?.connect(sid).then(() => void refreshState(), () => undefined);
      } else void start(sid);
    },
    [api, tabs, refreshState, start],
  );
  useEffect(() => {
    if (!api) return;
    for (const j of jobs) {
      if (!continued.current.has(j.id)) continue;
      // (Already AUTH when pressed: the prompt shows at once while the retry waits for it.)
      if (needsSignIn(j)) {
        continued.current.delete(j.id);
        signIn(j);
      } else if (j.state === 'done' || j.state === 'canceled') continued.current.delete(j.id);
    }
    for (const id of retryAfterSignIn(retryWhenUp.current, jobs, conns)) {
      retryWhenUp.current.delete(id);
      api.retry(id).then(() => void refreshState(), (e) => toast.error(errText(e)));
    }
  }, [api, jobs, conns, signIn, refreshState, toast]);

  // Servers → SFTP panel → "Open in Files" (#/files?ssh=<id>&path=<folder>).
  const asked = params.get('ssh');
  const askedPath = params.get('path');
  const handled = useRef<string | null>(null);
  useEffect(() => {
    if (!asked || !list) return;
    const key = `${asked}\n${askedPath ?? ''}`;
    if (handled.current === key) return;
    handled.current = key;
    if (list.sessions.some((s) => s.id === asked)) void start(asked, askedPath);
    setParams({}, { replace: true });
  }, [asked, askedPath, list, start, setParams]);

  // A MinIO / SILO card's "Browse buckets" (#/files?storage=<conn>).
  const askedStore = params.get('storage');
  useEffect(() => {
    if (!askedStore || !storage.some((c) => c.conn === askedStore)) return;
    void start(askedStore);
    setParams({}, { replace: true });
  }, [askedStore, storage, start, setParams]);

  if (!api) return <Empty>{t('files.unavailable')}</Empty>;

  const sessions = list?.sessions ?? [];
  const byId = new Map(sessions.map((x) => [x.id, x]));
  const storeByConn = new Map(storage.map((x) => [x.conn, x]));
  const sourceOf = (key: string): FilesSource | null => {
    const s = byId.get(key);
    if (s) return sshSource(s);
    const c = storeByConn.get(key);
    return c ? storageSource(c) : null;
  };
  const shownTabs = tabs.filter((x) => byId.has(x.sessionId) || storeByConn.has(x.sessionId));
  const active = shownTabs.find((x) => x.sessionId === activeId) ?? null;
  const connName = (conn: string) => (conn === LOCAL ? t('files.thisComputer') : (conns.find((c) => c.conn === conn)?.name ?? storeByConn.get(conn)?.name ?? conn));
  const deleteStorage = async (c: StorageConn) => {
    if (!(await confirm({ title: t('files.store.deleteTitle', { name: c.name }), message: t('files.store.deleteBody'), confirmLabel: t('files.store.delete'), variant: 'danger' }))) return;
    try {
      await api.storage.remove(c.id);
      closeTab(c.conn);
      void loadStorage();
    } catch (e) {
      toast.error(errText(e));
    }
  };
  const duplicateStorage = async (c: StorageConn) => {
    try {
      const d = await api.storage.duplicate(c.id);
      await loadStorage();
      setStoreEdit({ conn: d, kind: d.kind, n: Date.now() });
    } catch (e) {
      toast.error(errText(e));
    }
  };
  const toggleQueue = () =>
    setQueueOpen((v) => {
      localStorage.setItem(QUEUE_KEY, v ? '0' : '1');
      return !v;
    });
  const closeTab = (id: string) => {
    setActiveId(afterClose(shownTabs, id, activeId));
    setTabs((ts) => ts.filter((x) => x.sessionId !== id));
  };
  const win = api.window;
  const windowMode = mode === 'window';
  /** A tab leaves for another window (a new one, or `to`); a Files window whose last tab went closes. */
  const moveOut = async (tab: FilesTab, dest: { to: 'new'; at?: { x: number; y: number } } | { to: string }) => {
    if (!win) return;
    tearFeature.markSeen();
    const last = shownTabs.length <= 1;
    // What it shows goes with it (files-carry.ts): the other window draws it at once, then refreshes.
    const key = commanderKey(tab.sessionId, tab.n);
    await carry(
      `files:${tab.sessionId}`,
      packFiles({
        commander: recallCommander(key),
        scroll: [paneScroll.get(`${key}:0`) ?? 0, paneScroll.get(`${key}:1`) ?? 0],
        columns,
        showLocal,
        session: byId.get(tab.sessionId) ?? null,
        storage: storeByConn.get(tab.sessionId) ?? null,
        conn: conns.find((c) => c.sessionId === tab.sessionId) ?? null,
      }),
    );
    try {
      if (dest.to === 'new') await win.open(theme(), 'at' in dest && dest.at ? dest.at : null, tabRef(tab));
      else await win.sendTab(dest.to, tabRef(tab));
    } catch (e) {
      toast.error(errText(e));
      return;
    }
    closeTab(tab.sessionId);
    if (windowMode && last) void win.close().catch(() => undefined);
  };
  /** Let go outside the window: the Files window under the pointer takes it, else a new one opens there. */
  const dropOut = async (tab: FilesTab) => {
    const at = await win?.dropAt().catch(() => null);
    if (!at) return;
    if (at.window) {
      if (at.window !== win?.label()) await moveOut(tab, { to: at.window });
      return;
    }
    // A Files window's only tab already has a window of its own.
    if (windowMode && shownTabs.length < 2) return;
    await moveOut(tab, { to: 'new', at: { x: at.x, y: at.y } });
  };
  const tabActions = (x: FilesTab): ContextAction[] => [
    ...(win && (!windowMode || shownTabs.length > 1)
      ? [{ id: 'moveNew', label: t('files.tabMenu.moveNew'), icon: 'external' as const, isNew: !tearFeature.seen, onSelect: () => void moveOut(x, { to: 'new' }) }]
      : []),
    ...(win && windowMode ? [{ id: 'moveMain', label: t('files.tabMenu.moveMain'), icon: 'external' as const, onSelect: () => void moveOut(x, { to: 'main' }) }] : []),
    { id: 'close', label: t('files.tabMenu.close'), icon: 'dismiss', separatorBefore: !!win, onSelect: () => closeTab(x.sessionId) },
  ];
  // Drag a tab along the strip to reorder it, or out of the window (Chrome-style). Pointer
  // events, not HTML5 drag-and-drop: Tauri's file-drop handler takes those in the window.
  const startDrag = (e: ReactPointerEvent<HTMLElement>, x: FilesTab) => {
    if (e.button !== 0 || drag) return;
    const id = x.sessionId;
    const from = shownTabs.findIndex((y) => y.sessionId === id);
    const x0 = e.clientX;
    const y0 = e.clientY;
    let moving = false;
    let last: TabDrag | null = null;
    // Out of the window, the shell's ghost follows the pointer (lib/tab-drag.ts); started the
    // first time the tab leaves, so a drag along the strip opens nothing.
    const name = sourceOf(id)?.name ?? '';
    const ghost: GhostDrag = ghostDrag(win ? tabDragApi() : null, () => ghostStart('files', name, t('tabDrag.newWindow'), t('tabDrag.moveHere')), () => {
      if (last) setDrag((last = { ...last, pageGhost: ghost.pageGhost }));
    });
    const boxes = () => Array.from(stripRef.current?.querySelectorAll<HTMLElement>('[data-fv-tab]') ?? []).map((b) => b.getBoundingClientRect());
    const onMove = (ev: PointerEvent) => {
      if (!moving && Math.hypot(ev.clientX - x0, ev.clientY - y0) < TAB_DRAG_THRESHOLD) return;
      moving = true;
      const out = !!win && isOutsideWindow(ev.clientX, ev.clientY, window.innerWidth, window.innerHeight);
      ghost.setOut(out);
      last = { id, x: ev.clientX, y: ev.clientY, dx: ev.clientX - x0, out, index: out ? from : stripIndex(ev.clientX, boxes(), rtl(), from), pageGhost: ghost.pageGhost };
      setDrag(last);
    };
    const finish = (commit: boolean) => {
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
      window.removeEventListener('pointercancel', onCancel);
      window.removeEventListener('keydown', onKey, true);
      window.removeEventListener('blur', onCancel);
      ghost.end();
      setDrag(null);
      if (!moving || !last) return;
      // The click that ends a drag doesn't also pick the tab.
      dragEnded.current = Date.now();
      if (!commit) return;
      const end = last;
      if (end.out) void dropOut(x);
      else if (end.index !== from) {
        const order = moveTabTo(shownTabs, id, end.index).map((y) => y.sessionId);
        setTabs((ts) => [...order.flatMap((sid) => ts.filter((y) => y.sessionId === sid)), ...ts.filter((y) => !order.includes(y.sessionId))]);
      }
    };
    const onUp = () => finish(true);
    const onCancel = () => finish(false);
    const onKey = (ev: KeyboardEvent) => {
      if (ev.key !== 'Escape') return;
      ev.preventDefault();
      ev.stopPropagation();
      finish(false);
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp);
    window.addEventListener('pointercancel', onCancel);
    window.addEventListener('keydown', onKey, true);
    window.addEventListener('blur', onCancel);
  };
  const commander = (source: FilesSource | null, tab: FilesTab | null, key: string) => (
    <Commander
      key={key}
      source={source}
      view={source ? (conns.find((c) => c.sessionId === source.key) ?? null) : null}
      env={source?.ssh ? envOf(byId.get(source.key) ?? null, envs) : null}
      roots={roots && (tab ? tab.localPath : localOpen.path) ? { ...roots, home: (tab ? tab.localPath : localOpen.path)! } : roots}
      jobs={jobs}
      startPath={tab?.path ?? null}
      bookmarks={bookmarks}
      onBookmarks={saveBookmarks}
      showLocal={showLocal}
      columns={columns}
      onColumns={setColumns}
      onJobsChanged={() => void refreshState()}
      onQueueOpen={() => {
        if (!queueOpen) toggleQueue();
      }}
      memoKey={key}
    />
  );

  // The marker: between the tabs the pointer is over (the arriving tab lands there).
  const marker = (() => {
    const strip = stripRef.current;
    if (!over || !strip) return null;
    const m = dropMarker(over.x, Array.from(strip.querySelectorAll<HTMLElement>('[data-fv-tab]')).map((b) => b.getBoundingClientRect()), rtl());
    if (!m) return null;
    // The next tab from that window lands here (files-tabs receiveTab).
    setDropSlot(m.index);
    const r = strip.getBoundingClientRect();
    return { index: m.index, left: m.at - r.left + strip.scrollLeft - 1 };
  })();

  return (
    <div className="fv-root">
      {/* A Files window holds torn-off tabs only: the connections rail stays in the main window. */}
      {!windowMode && <ConnSidebar
        sessions={sessions}
        storage={storage}
        envs={envs}
        conns={conns}
        recent={recent}
        bookmarks={bookmarks}
        activeId={active?.sessionId ?? null}
        openIds={new Set(shownTabs.map((x) => x.sessionId))}
        loaded={!!list}
        showLocal={showLocal}
        onToggleLocal={setShowLocal}
        onOpen={(id, path) => void start(id, path)}
        onOpenLocal={(path) => void start(null, null, path)}
        onRemoveBookmark={(b) => saveBookmarks(removeBookmark(bookmarks, b))}
        onNew={(kind) => (kind === 'ssh' ? setEditing(Date.now()) : setStoreEdit({ conn: null, kind, n: Date.now() }))}
        onEditStorage={(c) => setStoreEdit({ conn: c, kind: c.kind, n: Date.now() })}
        onDuplicateStorage={(c) => void duplicateStorage(c)}
        onDeleteStorage={(c) => void deleteStorage(c)}
      />}
      <div className="fv-main">
        {shownTabs.length > 0 && (
          <div ref={stripRef} className={cn('fv-tabs', windowMode && 'app-drag', marker && 'is-drop')} role="tablist" aria-label={t('files.tabs')}>
            {shownTabs.map((x) => {
              const s = sourceOf(x.sessionId)!;
              const on = x.sessionId === active?.sessionId;
              const state = connStateKey(conns.find((c) => c.sessionId === x.sessionId));
              const env = s.ssh ? envOf(byId.get(x.sessionId) ?? null, envs) : null;
              const dragged = drag?.id === x.sessionId;
              return (
                <FilesTabItem
                  key={x.sessionId}
                  data-fv-tab={x.sessionId}
                  className={cn('fv-tab app-no-drag', on && 'on', dragged && 'dragging', dragged && drag?.out && 'is-out')}
                  style={dragged && drag && !drag.out ? { transform: `translateX(${drag.dx}px)`, zIndex: 2 } : undefined}
                  actions={() => tabActions(x)}
                >
                  <button
                    type="button"
                    role="tab"
                    aria-selected={on}
                    className="fv-tab-btn"
                    onPointerDown={(e) => startDrag(e, x)}
                    onClick={() => {
                      if (Date.now() - dragEnded.current < 300) return;
                      setActiveId(x.sessionId);
                    }}
                    onAuxClick={(e) => {
                      if (e.button === 1) closeTab(x.sessionId);
                    }}
                    title={state ? `${s.name} (${t(`files.side.state.${state}`)})` : s.name}
                  >
                    <span className={cn('fv-tab-dot', state)} style={env ? { background: env.color } : undefined} aria-hidden />
                    <span className="ssh-trunc">{s.name}</span>
                  </button>
                  <IconButton size="xs" label={t('ssh.closeTab', { name: s.name })} className="fv-tab-x" onClick={() => closeTab(x.sessionId)}>
                    <Icon name="dismiss" size={12} />
                  </IconButton>
                </FilesTabItem>
              );
            })}
            {marker && <span className="fv-drop-marker" aria-hidden style={{ left: marker.left }} />}
          </div>
        )}
        {over && !shownTabs.length && <div className="fv-drop-ring" aria-hidden />}
        {drag?.out && drag.pageGhost && (
          <div className="fv-tab-ghost" aria-hidden style={{ left: Math.max(4, Math.min(window.innerWidth - 220, drag.x + 12)), top: Math.max(4, Math.min(window.innerHeight - 40, drag.y + 12)) }}>
            <Icon name="external" size={13} />
            <span className="ssh-trunc">{sourceOf(drag.id)?.name ?? ''}</span>
            <span className="fv-tab-ghost-hint">{t('files.tabMenu.dragOut')}</span>
          </div>
        )}
        <div className="fv-stage">
          {shownTabs.map((x) => (
            <div key={x.sessionId} className="fv-tabpanel" hidden={x.sessionId !== active?.sessionId}>
              {commander(sourceOf(x.sessionId), x, commanderKey(x.sessionId, x.n))}
            </div>
          ))}
          {!active &&
            (showLocal ? (
              <div className="fv-tabpanel">{commander(null, null, commanderKey(null, localOpen.n))}</div>
            ) : (
              <div className="fv-empty">
                <span className="fv-empty-ic" aria-hidden>
                  <Icon name="server" size={22} />
                </span>
                <h3>{sessions.length || storage.length ? t('files.empty.pickTitle') : t('files.empty.noneTitle')}</h3>
                <p>{sessions.length || storage.length ? t('files.empty.pickBody') : t('files.empty.noneBody')}</p>
                <div className="flex flex-wrap justify-center gap-2">
                  <Button variant={sessions.length || storage.length ? 'ghost' : 'primary'} onClick={() => setEditing(Date.now())}>
                    <Icon name="plus" size={14} />
                    {t('files.side.new')}
                  </Button>
                  <Button variant="ghost" onClick={() => setStoreEdit({ conn: null, kind: 'ftp', n: Date.now() })}>
                    <Icon name="network" size={14} />
                    {t('files.store.add.ftp')}
                  </Button>
                  <Button variant="ghost" onClick={() => setStoreEdit({ conn: null, kind: 's3', n: Date.now() })}>
                    <Icon name="box" size={14} />
                    {t('files.store.add.s3')}
                  </Button>
                  <Button variant="ghost" onClick={() => setShowLocal(true)}>
                    <Icon name="monitor" size={14} />
                    {t('files.empty.local')}
                  </Button>
                </div>
              </div>
            ))}
        </div>
        <QueueDrawer
          jobs={jobs}
          open={queueOpen}
          onToggle={toggleQueue}
          connName={connName}
          onChanged={() => void refreshState()}
          onContinue={(j) => continued.current.add(j.id)}
          onSignIn={signIn}
        />
      </div>
      {editing !== null && (
        <SessionEditor
          key={editing}
          open
          session={null}
          groups={list?.groups ?? []}
          sessions={sessions}
          envs={envs}
          onEnvsChanged={() => void loadSessions()}
          onClose={() => setEditing(null)}
          onSaved={(s) => {
            setEditing(null);
            void loadSessions()?.then(() => void start(s.id));
          }}
        />
      )}
      {storeEdit && (
        <StorageEditor
          key={storeEdit.n}
          conn={storeEdit.conn}
          kind={storeEdit.kind}
          onClose={() => setStoreEdit(null)}
          onSaved={(c) => {
            const fresh = !storeEdit.conn;
            setStoreEdit(null);
            void loadStorage()?.then(() => {
              // A new connection opens; a changed one that was open signs in again.
              if (fresh || tabs.some((x) => x.sessionId === c.conn)) void start(c.conn);
            });
          }}
        />
      )}
      {dialog}
    </div>
  );
}
