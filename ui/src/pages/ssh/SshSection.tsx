/**
 * Servers (the sidebar's Servers): the SSH section, MobaXterm-like. A tab strip with the
 * Sessions home first, then one tab per open terminal, or per group of split panes. Tabs live in
 * envkitd, so they survive leaving the page, a window reload and the window's unload; this page
 * lists them again on mount. The split layout lives there too (lib/ssh-layout-store.ts).
 * `?<source>=<id>&host=<ip>&name=<n>` (server-sources.ts) opens that ready server straight away.
 *
 * Engine: envkit-core ssh/ (window-only ops, never MCP or telemetry).
 */
import { memo, useCallback, useEffect, useMemo, useRef, useState, type CSSProperties } from 'react';
import { useTranslation } from 'react-i18next';
import { useSearchParams } from 'react-router-dom';
import type { SshEnvTag, SshLayoutGroup, SshSession, SshSessionsList, SshTabView } from '@shared/ssh';
import { extensions } from '@extensions';
import { ExtensionDialogs } from '@/extensions/Part';
import { Icon } from '@/components/Icon';
import { Modal } from '@/components/ui/Modal';
import { OverflowMenu, type OverflowMenuItem } from '@/components/ui/OverflowMenu';
import { Button, Input, NewDot } from '@/components/ui/primitives';
import { copyText } from '@/lib/clipboard';
import { useContextActions, type ContextAction } from '@/lib/context-actions';
import { envkit } from '@/lib/envkit';
import { phaseTone, pendingTab, sshTabs, tabTitle, tabsToClose, useSshTabs } from '@/lib/ssh';
import { loadReadySessions, readyRequest, sourceFields, sourceOf, type ReadySession } from '@/lib/server-sources';
import { canDropTab, canSplit, detachTab, dropTab, dropWindow, groupsInWindow, MAIN_WINDOW, placeGroup, pruneWindows, focusNeighbor, focusTab, groupOf, groupsFor, MAX_PANES, mirrorSide, panes, replaceTab, resizeGroup, resizeTab, splitTab, swapNext, toggleZoom, close as closePaneOf, type NodePath } from '@/lib/ssh-layout';
import { renameTab, sshLayout, useSshLayout } from '@/lib/ssh-layout-store';
import { useSeenFeature } from '@/lib/seen-feature';
import { appModifier, paneCommand, paneShortcutLabel, type PaneCommand } from '@/lib/terminal-keys';
import { useToast } from '@/lib/toast';
import { requestSnippetPicker } from '@/lib/ssh-snippets';
import { allEnvs, envOf, tabColor } from '@/lib/ssh-env';
import { useSlidingIndicator } from '@/lib/use-sliding-indicator';
import { useVisibilityPausedInterval } from '@/lib/use-visibility-paused-interval';
import { cn } from '@/lib/utils';
import { PanePicker, type PickItem } from './PanePicker';
import { linkedView, SessionsHome, type ConnectRequest } from './SessionsHome';
import { TabView, type PaneControl, type PanePick } from './TabView';
import { usePaneDrag, type DragSource, type DragTarget, type PaneDrag } from './usePaneDrag';
import { disposeKeptTerminal } from './term-cache';
import { closePlan, MAX_WINDOWS, moveTargets, windowNumber, type MoveTarget } from './window-menu';
import { hasUnsavedFile } from '@/lib/ssh-unsaved';
import { useSshCapsReady } from '@/lib/ssh-caps';
import { sshCarry } from '@/lib/ssh-tab-memo';
import { carry } from '@/lib/tab-carry';
import { ghostStart, useTabDropTarget } from '@/lib/tab-drag';

const errText = (e: unknown) => (e instanceof Error ? e.message : e && typeof e === 'object' && 'message' in e ? String((e as { message?: unknown }).message ?? '') : String(e));
const isMac = () => /Macintosh|Mac OS X/.test(navigator.userAgent);

interface StripTabProps {
  /** The group's focused pane. */
  view: SshTabView;
  group: SshLayoutGroup;
  title: string;
  index: number;
  active: boolean;
  fresh: boolean;
  /** Panes in the group (more than one: split). */
  count: number;
  actions: (view: SshTabView) => ContextAction[];
  onClose: (group: SshLayoutGroup) => void;
  /** The top line's color: the session's color, else its environment tag's. */
  line?: string;
  env?: SshEnvTag | null;
  /** A press: maybe a drag onto a pane of the tab in front (one-pane tabs only). */
  onDragStart?: (e: React.PointerEvent<HTMLElement>) => void;
  dragged?: boolean;
}

/** One strip tab (a terminal, or a group of split panes); right-click, the Menu key or Shift+F10 opens its menu. */
const StripTab = memo(function StripTab({ view: x, group, title, index, active, fresh, count, actions, onClose, line, env, onDragStart, dragged }: StripTabProps) {
  const { t } = useTranslation();
  const ref = useRef<HTMLDivElement>(null);
  useContextActions(ref, () => actions(x));
  return (
    <div
      ref={ref}
      role="tab"
      aria-selected={active}
      tabIndex={0}
      className={cn('ssh-stab', active && 'on', fresh && 'is-new', line && 'has-line', env?.warn && 'warn', dragged && 'is-dragged')}
      style={line ? ({ '--ssh-tab-line': line } as CSSProperties) : undefined}
      onPointerDown={onDragStart}
      onClick={() => sshTabs.front(x.tab)}
      onKeyDown={(e) => e.key === 'Enter' && sshTabs.front(x.tab)}
      onAuxClick={(e) => {
        // Middle click closes, as in a browser.
        if (e.button === 1) {
          e.preventDefault();
          onClose(group);
        }
      }}
      title={env ? `${x.user}@${x.host}:${x.port} · ${env.warn ? t('ssh.env.warnTitle', { name: env.name }) : env.name}` : `${x.user}@${x.host}:${x.port}`}
    >
      <span className={cn('ssh-cd', phaseTone(x.state.phase))} aria-hidden />
      <span className="ssh-tname ssh-ltr">{title}</span>
      {count > 1 && (
        <span className="ssh-stab-panes" aria-label={t('ssh.split.panes', { count })} title={t('ssh.split.panes', { count })}>
          <Icon name="splitRight" size={12} />
          {count}
        </span>
      )}
      {index < 9 && <span className="text-2xs text-text-muted">{index + 1}</span>}
      <span
        role="button"
        tabIndex={0}
        className="ssh-x"
        aria-label={t('ssh.closeTab', { name: title })}
        onClick={(e) => {
          e.stopPropagation();
          onClose(group);
        }}
        onKeyDown={(e) => {
          if (e.key === 'Enter') {
            e.stopPropagation();
            onClose(group);
          }
        }}
      >
        <Icon name="dismiss" size={12} />
      </span>
    </div>
  );
});

/** What connecting a saved session asks for. */
function sessionRequest(s: SshSession): ConnectRequest {
  return { sessionId: s.id, label: { name: s.name, host: s.host, port: s.port ?? 22, user: s.user ?? '', auth: s.auth } };
}

/** The same server again (Duplicate, a split's "Same server again"): a connection of its own. */
function sameRequest(x: SshTabView): ConnectRequest {
  return {
    sessionId: x.sessionId ?? undefined,
    quick: x.sessionId ? undefined : { host: x.host, port: x.port, user: x.user, auth: x.auth, name: x.name, ...sourceFields(x) },
    label: { name: x.name, host: x.host, port: x.port, user: x.user, auth: x.auth, ...sourceFields(x) },
  };
}

/** While a tab or pane is dragged: where it lands (a wash over that part of the pane) and a label at the pointer. */
function DragLayer({ drag }: { drag: PaneDrag }) {
  const { t } = useTranslation();
  const tg = drag.target;
  const what = !tg ? null : tg.kind === 'strip' ? t('ssh.split.toTab') : tg.kind === 'out' ? t('ssh.tabMenu.moveNew') : t(`ssh.drop.${tg.zone}`);
  // Out of the window the shell's ghost follows the pointer instead (never both).
  if (tg?.kind === 'out' && !drag.pageGhost) return null;
  return (
    <>
      {tg?.kind === 'pane' && <div className={cn('ssh-drop', tg.zone === 'swap' && 'is-swap')} aria-hidden style={{ left: tg.box.left, top: tg.box.top, width: tg.box.width, height: tg.box.height }} />}
      <div className={cn('ssh-dragchip', what && 'ok')} style={{ left: drag.x + 14, top: drag.y + 14 }} role="status" aria-live="polite">
        <span className="ssh-ltr truncate">{drag.source.label}</span>
        {what && <span className="dest">{what}</span>}
      </div>
    </>
  );
}

/** Split panes' keys, in the shortcuts list (the strip's Split menu). */
function KeysDialog({ open, onClose }: { open: boolean; onClose: () => void }) {
  const { t } = useTranslation();
  const mac = isMac();
  const rows: [string, string][] = [
    [t('ssh.keys.splitRight'), paneShortcutLabel('splitRight', mac)],
    [t('ssh.keys.splitDown'), paneShortcutLabel('splitDown', mac)],
    [t('ssh.keys.focus'), paneShortcutLabel('focus', mac)],
    [t('ssh.keys.resize'), paneShortcutLabel('resize', mac)],
    [t('ssh.keys.zoom'), paneShortcutLabel('zoom', mac)],
    [t('ssh.keys.close'), paneShortcutLabel('close', mac)],
    [t('ssh.keys.broadcast'), paneShortcutLabel('broadcast', mac)],
  ];
  return (
    <Modal open={open} onClose={onClose} title={t('ssh.keys.title')} guardChanges={false} focusPanel>
      <table className="ssh-keys">
        <tbody>
          {rows.map(([what, keys]) => (
            <tr key={what}>
              <td>{what}</td>
              <td>
                <kbd className="ssh-ltr">{keys}</kbd>
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      <p className="m-0 mt-3 text-xs text-text-muted">{t('ssh.keys.note')}</p>
    </Modal>
  );
}

/**
 * `mode="window"`: a torn-off window (ssh.html, ssh-window.tsx). It shows only
 * the groups the layout doc places in it, has no Sessions home ("+" opens a picker here) and asks
 * before it closes with connected sessions. Main shows every group no open window holds.
 */
export function SshSection({ mode = 'main' }: { mode?: 'main' | 'window' } = {}) {
  // Feature checks (caps) read envkitd's op list: drawn before it came in, a new window had them all off.
  const ready = useSshCapsReady();
  if (!ready) return <div className="flex-1" aria-busy="true" />;
  return <SshSectionBody mode={mode} />;
}

function SshSectionBody({ mode }: { mode: 'main' | 'window' }) {
  const { t } = useTranslation();
  const toast = useToast();
  const api = envkit.ssh;
  const winApi = api?.window;
  const label = mode === 'window' && winApi ? winApi.label() : MAIN_WINDOW;
  // The torn-off windows open now (main hides what they show; the "Move to window" items).
  const [liveWins, setLiveWins] = useState<string[]>([]);
  const liveSet = useMemo(() => new Set(liveWins), [liveWins]);
  // A torn-off window: the picker for a new tab here, and the close question.
  const [newPick, setNewPick] = useState(false);
  const [closeWin, setCloseWin] = useState<{ connected: string[]; all: string[] } | null>(null);
  const tearFeature = useSeenFeature('feat-ssh-tearoff');
  const snap = useSshTabs();
  const { tabs, active } = snap;
  const layout = useSshLayout();
  const [renaming, setRenaming] = useState<{ tab: string; text: string } | null>(null);
  const [data, setData] = useState<SshSessionsList | null>(null);
  const [ready, setReady] = useState<ReadySession[]>([]);
  const [busy, setBusy] = useState<string | null>(null);
  const [params, setParams] = useSearchParams();
  // A new pane's picker (or Open session here), and whether its connect is on the way.
  const [pick, setPick] = useState<PanePick | null>(null);
  const [pickBusy, setPickBusy] = useState(false);
  // Closing a strip tab whose split has more than one connected session: asked once.
  const [closeAsk, setCloseAsk] = useState<string[] | null>(null);
  const [keysOpen, setKeysOpen] = useState(false);
  const splitFeature = useSeenFeature('feat-ssh-split');
  const dragFeature = useSeenFeature('feat-ssh-split-drag');

  const order = useMemo(() => tabs.map((x) => x.tab), [tabs]);
  const groups = useMemo(() => groupsFor(layout, order), [layout, order]);
  // The groups this window shows (the strip).
  const shown = useMemo(() => groupsInWindow(layout, groups, label, liveSet), [layout, groups, label, liveSet]);
  const views = useMemo(() => Object.fromEntries(tabs.map((x) => [x.tab, x])) as Record<string, SshTabView>, [tabs]);
  const frontGroup = active ? groupOf(shown, active) : null;
  // What the handlers read (they outlive a render: menus, async connects).
  const live = useRef({ layout, order, groups, shown, views, frontGroup, liveWins });
  live.current = { layout, order, groups, shown, views, frontGroup, liveWins };

  const reload = useCallback(() => {
    void api
      ?.sessions()
      .then(setData)
      .catch((e) => toast.error(errText(e), { reported: false }));
  }, [api, toast]);

  const reloadTabs = useCallback(() => {
    void api
      ?.tabs()
      .then((l) => sshTabs.replace(l))
      .catch(() => {});
  }, [api]);

  // Sessions saved, moved, deleted or imported in another window: this list follows.
  useEffect(() => api?.onSessions?.(reload), [api, reload]);

  // The tab layout (names, splits) from envkitd, and every window's changes to it.
  useEffect(() => {
    const sync = () => sshTabs.setTitles(sshLayout.get().titles);
    sync();
    const off = sshLayout.subscribe(sync);
    const stop = sshLayout.start(api);
    return () => {
      off();
      stop();
    };
  }, [api]);

  // Torn-off windows: which are open; main gives a closed window's groups back to itself.
  useEffect(() => {
    if (!winApi) return;
    const main = mode === 'main';
    void winApi
      .list()
      .then((l) => {
        setLiveWins(l);
        if (main) sshLayout.update((d) => pruneWindows(d, l)).catch(() => {});
      })
      .catch(() => {});
    return winApi.onWindows((ev) => {
      setLiveWins(ev.windows);
      if (main && ev.closed) sshLayout.update((d) => pruneWindows(d, ev.windows)).catch(() => {});
    });
  }, [winApi, mode]);

  // A tab shown in another window now: its terminal (kept for tab switches) and stream go here.
  useEffect(() => {
    const here = new Set(shown.flatMap((g) => panes(g.tree)));
    for (const tab of order) if (!here.has(tab)) disposeKeptTerminal(tab);
  }, [shown, order]);

  useEffect(() => {
    reload();
    reloadTabs();
    void loadReadySessions().then(setReady);
  }, [reload, reloadTabs]);
  // The strip's dots for the tabs not in front (the ones in front get their own events).
  useVisibilityPausedInterval(reloadTabs, 5000);

  /** Opens a tab (connecting in envkitd); its id, or null when it couldn't be opened (said in a toast). */
  const openTab = useCallback(
    async (r: ConnectRequest): Promise<string | null> => {
      if (!api) return null;
      try {
        const { tab } = await api.connect({ sessionId: r.sessionId, quick: r.quick, password: r.password, save: r.save });
        if (r.sessionId) reload();
        return tab;
      } catch (e) {
        toast.error(errText(e), { reported: false });
        return null;
      }
    },
    [api, reload, toast],
  );

  const connect = useCallback(
    async (r: ConnectRequest) => {
      setBusy(r.sessionId ?? sourceOf(r.quick)?.id ?? 'quick');
      const tab = await openTab(r);
      if (tab) {
        // A torn-off window keeps what it opens (main shows every tab no window holds).
        if (label !== MAIN_WINDOW) sshLayout.update((d) => placeGroup(d, [...live.current.order, tab], tab, label)).catch(() => {});
        sshTabs.upsert(pendingTab(tab, { ...r.label, sessionId: r.sessionId ?? null }), true);
      }
      setBusy(null);
    },
    [openTab, label],
  );

  // ?view=<id>: the home in front, on that list.
  useEffect(() => {
    if (linkedView(params)) sshTabs.front(null);
  }, [params]);

  // A link to a ready server: that server, once.
  const handled = useRef<string | null>(null);
  useEffect(() => {
    const source = extensions.serverSources.find((s) => params.get(s.id));
    const id = source && params.get(source.id);
    const host = params.get('host');
    if (!id || !host || handled.current === id) return;
    handled.current = id;
    const name = params.get('name') || host;
    setParams({}, { replace: true });
    const open = tabs.find((x) => sourceOf(x)?.source === source && sourceOf(x)?.id === id && x.state.phase !== 'closed' && x.state.phase !== 'failed');
    if (open) return sshTabs.front(open.tab);
    void connect(readyRequest({ id, name, host, source }));
  }, [params, setParams, tabs, connect]);

  const layoutError = useCallback((e: unknown) => toast.error(errText(e), { reported: false }), [toast]);

  /** Ends one tab; in a split its pane goes and the pane envkitd focuses next is in front. */
  const close = useCallback(
    async (id: string) => {
      const g = groupOf(live.current.groups, id);
      const rest = g && panes(g.tree).length > 1 ? closePaneOf(g.tree, id) : null;
      const next = rest ? (g!.focus !== id && panes(rest).includes(g!.focus) ? g!.focus : panes(rest)[0]) : null;
      setPick((p) => (p && (p.at === id || (g && p.groupId === g.id && p.mode === 'replace')) ? null : p));
      const wasFront = sshTabs.get().active === id;
      sshTabs.remove(id);
      if (next && wasFront) sshTabs.front(next);
      try {
        await api?.close(id);
      } catch {
        /* already gone */
      }
    },
    [api],
  );

  /** A strip tab's ×: every pane of its group (asked once when more than one is connected). */
  const closeGroup = useCallback(
    (g: SshLayoutGroup) => {
      const ids = panes(g.tree);
      const connected = ids.filter((id) => live.current.views[id]?.state.phase === 'connected').length;
      if (connected > 1) setCloseAsk(ids);
      else ids.forEach((id) => void close(id));
    },
    [close],
  );

  const rtl = () => document.documentElement.dir === 'rtl';

  /** Opens a new pane next to `at` with the picker in it (nothing connects until a pick). */
  const startSplit = useCallback(
    (at: string, dir: 'right' | 'down') => {
      splitFeature.markSeen();
      const { layout: d, order: o, groups: gs } = live.current;
      const g = groupOf(gs, at);
      if (!g) return;
      if (!canSplit(d, o, at)) {
        toast.info(t('ssh.split.max', { n: MAX_PANES }));
        return;
      }
      sshTabs.front(at);
      // "Right" is what the user sees: in a right-to-left window that is the tree's start.
      setPick({ groupId: g.id, mode: 'split', at, dir: dir === 'right' ? 'row' : 'col', before: dir === 'right' && rtl() });
    },
    [splitFeature, t, toast],
  );

  const onPicked = useCallback(
    async (item: PickItem) => {
      const p = pick;
      if (!p) return;
      const at = live.current.views[p.at];
      const req = item.same ? (at ? sameRequest(at) : null) : item.session ? sessionRequest(item.session) : null;
      if (!req) return;
      setPickBusy(true);
      const tab = await openTab(req);
      setPickBusy(false);
      if (!tab) return;
      setPick(null);
      const before = live.current.order;
      // The layout first, then the tab: the new tab never shows as a strip tab of its own.
      if (p.mode === 'split') sshLayout.update((d) => splitTab(d, before, p.at, p.dir, tab, p.before)).catch(layoutError);
      else sshLayout.update((d) => replaceTab(d, before, p.at, tab)).catch(layoutError);
      sshTabs.upsert(pendingTab(tab, { ...req.label, sessionId: req.sessionId ?? null }), false);
      sshTabs.front(tab);
      if (p.mode === 'replace') void close(p.at);
    },
    [pick, openTab, close, layoutError],
  );

  const focusPane = useCallback((tab: string) => {
    const { order: o, groups: gs } = live.current;
    setPick((p) => (p && p.mode === 'split' ? null : p));
    const g = groupOf(gs, tab);
    if (g && panes(g.tree).length > 1 && g.focus !== tab) sshLayout.update((x) => focusTab(x, o, tab)).catch(() => {});
    if (sshTabs.get().active !== tab) sshTabs.front(tab);
  }, []);

  const command = useCallback(
    (cmd: PaneCommand, from: string) => {
      const { layout: d, order: o } = live.current;
      if (cmd.kind === 'split') return startSplit(from, cmd.dir);
      if (cmd.kind === 'close') return void close(from);
      if (cmd.kind === 'zoom') return void sshLayout.update((x) => toggleZoom(x, o, from)).catch(layoutError);
      const side = mirrorSide(cmd.side, rtl());
      if (cmd.kind === 'resize') return void sshLayout.update((x) => resizeTab(x, o, from, side)).catch(layoutError);
      const next = focusNeighbor(d, o, from, side);
      if (!next) return;
      sshLayout.update((x) => focusNeighbor(x, o, from, side)?.doc ?? null).catch(() => {});
      sshTabs.front(next.tab);
    },
    [startSplit, close, layoutError],
  );

  // Drag a strip tab or a pane's header onto a pane (split there, or swap), or a pane onto the strip.
  const onDrop = useCallback(
    (src: DragSource, target: DragTarget) => {
      const { order: o } = live.current;
      setPick(null);
      if (target.kind === 'out') return void dropOut.current(src.tab);
      if (target.kind === 'strip') sshLayout.update((d) => detachTab(d, o, src.tab)).catch(layoutError);
      else sshLayout.update((d) => dropTab(d, o, src.tab, target.tab, target.edge)).catch(layoutError);
      sshTabs.front(src.tab);
    },
    [layoutError],
  );
  const paneDrag = usePaneDrag({
    allowed: (src, target) => canDropTab(live.current.layout, live.current.order, src.tab, target),
    onDrop,
    onStart: dragFeature.markSeen,
    canLeave: () => !!winApi?.dropAt,
    ghost: (src) => ghostStart('ssh', src.label, t('tabDrag.newWindow'), t('tabDrag.moveHere')),
  });
  // Another window's tab dragged over this one: the strip lights up (it joins this window).
  const dropOver = useTabDropTarget('ssh');
  const dragStart = useRef(paneDrag.start);
  dragStart.current = paneDrag.start;
  const dragging = paneDrag.drag?.source.tab ?? null;

  /** A strip tab's group goes to a new window, another open window or back to main (no reconnect: that window attaches). */
  const moveGroup = useCallback(
    async (tab: string, m: MoveTarget, at?: { x: number; y: number }) => {
      tearFeature.markSeen();
      const { order: o, groups: gs, liveWins: wins } = live.current;
      const g = groupOf(gs, tab);
      if (!g || !winApi) return;
      if (hasUnsavedFile(panes(g.tree))) {
        toast.info(t('ssh.window.unsavedFile'));
        return;
      }
      // Each pane's files panel and status go with it (lib/ssh-tab-memo.ts): no empty panel there.
      const { noPanel } = sshTabs.get();
      await Promise.all(panes(g.tree).map((id) => carry(`ssh:${id}`, sshCarry(id, !!noPanel[id]))));
      if (m.to !== 'new') {
        sshLayout.update((d) => placeGroup(d, o, tab, m.to === 'main' ? MAIN_WINDOW : m.label)).catch(layoutError);
        return;
      }
      if (wins.length >= MAX_WINDOWS) {
        toast.info(t('ssh.window.max', { n: MAX_WINDOWS }));
        return;
      }
      let to: string;
      try {
        to = await winApi.open(document.documentElement.classList.contains('dark') ? 'dark' : 'light', at);
      } catch (e) {
        toast.error(errText(e), { reported: false });
        return;
      }
      // A label used before (a window that closed while no main page heard it) starts empty.
      sshLayout.update((d) => placeGroup(dropWindow(d, to) ?? d, o, tab, to)).catch(layoutError);
    },
    [tearFeature, winApi, toast, t, layoutError],
  );

  // A strip tab let go outside the window: it joins the EnvKit window under the pointer, or a new
  // window opens there. The only tab of a torn-off window has nowhere new to go (it is one).
  const dropOut = useRef<(tab: string) => Promise<void>>(async () => {});
  dropOut.current = async (tab: string) => {
    const at = await winApi?.dropAt().catch(() => null);
    if (!at) return;
    if (at.window) {
      if (at.window === label) return;
      return moveGroup(tab, at.window === MAIN_WINDOW ? { to: 'main' } : { to: 'window', label: at.window, n: windowNumber(at.window) });
    }
    if (label !== MAIN_WINDOW && live.current.shown.length < 2) return;
    return moveGroup(tab, { to: 'new' }, { x: at.x, y: at.y });
  };

  // A torn-off window: its title, a tab in front, closing when its last tab went, the close question.
  const windowMode = label !== MAIN_WINDOW;
  useEffect(() => {
    if (windowMode) document.title = t('ssh.window.title', { n: windowNumber(label) });
  }, [windowMode, label, t]);
  useEffect(() => {
    if (windowMode && !frontGroup && shown.length && !newPick) sshTabs.front(shown[0].focus);
  }, [windowMode, frontGroup, shown, newPick]);
  const hadGroups = useRef(false);
  useEffect(() => {
    if (!windowMode) return;
    if (shown.length) hadGroups.current = true;
    else if (hadGroups.current) void winApi?.close('close').catch(() => {});
  }, [windowMode, shown.length, winApi]);
  useEffect(() => {
    if (!windowMode || !winApi) return;
    return winApi.onCloseRequested(() => {
      const { shown: mine, views: vs } = live.current;
      const plan = closePlan(mine.flatMap((g) => panes(g.tree)).flatMap((id) => (vs[id] ? [vs[id]] : [])));
      if (plan.ask) {
        void winApi.close('asking').catch(() => {});
        setCloseWin(plan);
        return;
      }
      // Nothing connected: the window closes and its dead tabs go with it.
      for (const id of plan.all) void api?.close(id).catch(() => {});
      void winApi.close('close').catch(() => {});
    });
  }, [windowMode, winApi, api]);
  const keepInMain = async () => {
    setCloseWin(null);
    await sshLayout.update((d) => dropWindow(d, label)).catch(() => {});
    void winApi?.close('close').catch(() => {});
  };
  const endWindowSessions = async () => {
    const all = closeWin?.all ?? [];
    setCloseWin(null);
    await Promise.all(all.map((id) => close(id)));
    void winApi?.close('close').catch(() => {});
  };

  // A new tab in a torn-off window ("+", or the empty window).
  const onNewPicked = useCallback(
    async (item: PickItem) => {
      if (!item.session) return;
      setPickBusy(true);
      await connect(sessionRequest(item.session));
      setPickBusy(false);
      setNewPick(false);
    },
    [connect],
  );

  // A tab's right-click menu.
  const reconnect = async (x: SshTabView) => {
    try {
      await api?.reconnect(x.tab);
      sshTabs.patch(x.tab, { state: { phase: 'connecting' } });
      sshTabs.front(x.tab);
    } catch (e) {
      toast.error(errText(e), { reported: false });
    }
  };
  const mac = isMac();
  /** The pane a lone strip tab joins with "Add to the split in front" (null: not offered). */
  const joinTarget = (tab: string): string | null => {
    const { layout: d, order: o, frontGroup: fg } = live.current;
    if (!fg || panes(fg.tree).includes(tab)) return null;
    return canDropTab(d, o, tab, fg.focus).edges ? fg.focus : null;
  };
  const tabActions = (x: SshTabView): ContextAction[] => {
    const { shown: gs, liveWins: wins } = live.current;
    const order = gs.map((g) => g.id);
    const moves = winApi ? moveTargets(label, wins, gs.length) : [];
    const g = groupOf(gs, x.tab);
    const gid = g?.id ?? '';
    const down = x.state.phase === 'closed' || x.state.phase === 'failed';
    const panelHidden = !!sshTabs.get().noPanel[x.tab];
    const right = tabsToClose(order, gid, 'right');
    const closeIds = (ids: string[]) => ids.forEach((id) => gs.find((y) => y.id === id) && closeGroup(gs.find((y) => y.id === id)!));
    return [
      { id: 'dup', label: t('ssh.tabMenu.duplicate'), icon: 'duplicate', onSelect: () => void connect(sameRequest(x)) },
      { id: 'reconnect', label: t('ssh.reconnect'), icon: 'refresh', disabled: !down, onSelect: () => void reconnect(x) },
      { id: 'rename', label: t('ssh.tabMenu.rename'), icon: 'edit', onSelect: () => setRenaming({ tab: x.tab, text: tabTitle(sshTabs.get(), x) }) },
      { id: 'host', label: t('ssh.tabMenu.copyHost'), icon: 'copy', onSelect: () => void copyText(x.host).then((ok) => ok && toast.success(t('ssh.copied'))) },
      ...(api?.snippets && api.caps?.().snippets
        ? [
            {
              id: 'snippets',
              label: t('ssh.tabMenu.snippets'),
              icon: 'code' as const,
              onSelect: () => {
                sshTabs.front(x.tab);
                requestSnippetPicker(x.tab);
              },
            },
          ]
        : []),
      { id: 'splitRight', label: t('ssh.split.right'), icon: 'splitRight', shortcut: paneShortcutLabel('splitRight', mac), separatorBefore: true, onSelect: () => startSplit(x.tab, 'right') },
      { id: 'splitDown', label: t('ssh.split.down'), icon: 'splitDown', shortcut: paneShortcutLabel('splitDown', mac), onSelect: () => startSplit(x.tab, 'down') },
      ...(joinTarget(x.tab)
        ? [
            {
              id: 'join',
              label: t('ssh.split.join'),
              icon: 'splitRight' as const,
              onSelect: () => {
                const to = joinTarget(x.tab);
                if (to) onDrop({ kind: 'tab', tab: x.tab, label: '' }, { kind: 'pane', tab: to, zone: 'right', edge: mirrorSide('right', rtl()), box: { left: 0, top: 0, width: 0, height: 0 } });
              },
            },
          ]
        : []),
      {
        id: 'files',
        label: panelHidden ? t('ssh.tabMenu.showFiles') : t('ssh.tabMenu.hideFiles'),
        icon: 'panelLeft',
        separatorBefore: true,
        onSelect: () => {
          sshTabs.front(x.tab);
          sshTabs.togglePanel(x.tab);
        },
      },
      ...moves.map(
        (m, i): ContextAction => ({
          id: m.to === 'window' ? `move-${m.label}` : `move-${m.to}`,
          label: m.to === 'new' ? t('ssh.tabMenu.moveNew') : m.to === 'main' ? t('ssh.tabMenu.moveMain') : t('ssh.tabMenu.moveTo', { n: m.n }),
          icon: 'windowOut',
          separatorBefore: i === 0,
          isNew: m.to === 'new' && !tearFeature.seen,
          onSelect: () => void moveGroup(x.tab, m),
        }),
      ),
      { id: 'close', label: t('ssh.tabMenu.close'), icon: 'dismiss', separatorBefore: true, onSelect: () => g && closeGroup(g) },
      { id: 'others', label: t('ssh.tabMenu.closeOthers'), icon: 'closeOthers', disabled: order.length < 2, onSelect: () => closeIds(tabsToClose(order, gid, 'others')) },
      { id: 'right', label: t('ssh.tabMenu.closeRight'), icon: 'closeRight', disabled: right.length === 0, onSelect: () => closeIds(right) },
    ];
  };

  // The ⋯ menu on a pane's header (split groups).
  const paneMenu = useCallback(
    (x: SshTabView): OverflowMenuItem[] => {
      const g = groupOf(live.current.groups, x.tab);
      const zoomed = !!g && g.zoom === x.tab;
      const full = !canSplit(live.current.layout, live.current.order, x.tab);
      const maxHint = full ? t('ssh.split.max', { n: MAX_PANES }) : undefined;
      return [
        { id: 'splitRight', label: t('ssh.split.right'), icon: 'splitRight', disabled: full, hint: maxHint, title: paneShortcutLabel('splitRight', isMac()), onSelect: () => startSplit(x.tab, 'right') },
        { id: 'splitDown', label: t('ssh.split.down'), icon: 'splitDown', disabled: full, hint: maxHint, title: paneShortcutLabel('splitDown', isMac()), onSelect: () => startSplit(x.tab, 'down') },
        { id: 'openHere', label: t('ssh.split.openHere'), icon: 'terminal', onSelect: () => g && setPick({ groupId: g.id, mode: 'replace', at: x.tab }) },
        { id: 'zoom', label: zoomed ? t('ssh.split.unzoom') : t('ssh.split.zoom'), icon: zoomed ? 'paneUnzoom' : 'paneZoom', title: paneShortcutLabel('zoom', isMac()), onSelect: () => command({ kind: 'zoom' }, x.tab) },
        { id: 'swapNext', label: t('ssh.split.swapNext'), icon: 'paneSwap', onSelect: () => void sshLayout.update((d) => swapNext(d, live.current.order, x.tab)).catch(layoutError) },
        { id: 'toTab', label: t('ssh.split.toTab'), icon: 'windowOut', onSelect: () => onDrop({ kind: 'pane', tab: x.tab, label: '' }, { kind: 'strip' }) },
        { id: 'rename', label: t('ssh.tabMenu.rename'), icon: 'edit', onSelect: () => setRenaming({ tab: x.tab, text: tabTitle(sshTabs.get(), x) }) },
        { id: 'close', label: t('ssh.split.closePane'), icon: 'dismiss', danger: true, title: paneShortcutLabel('close', isMac()), onSelect: () => void close(x.tab) },
      ];
    },
    [t, startSplit, command, close, onDrop, layoutError],
  );

  // A tab of a saved session shows its color or environment tag (ready servers and quick-connect tabs: none).
  const envs = api?.caps?.().envs ? allEnvs(data?.envs, t) : [];
  const sessionOf = (x: SshTabView) => (x.sessionId ? (data?.sessions.find((s) => s.id === x.sessionId) ?? null) : null);
  const envFor = (x: SshTabView) => envOf(sessionOf(x), envs);
  const envRef = useRef(envFor);
  envRef.current = envFor;
  const titleRef = useRef((x: SshTabView) => tabTitle(snap, x));
  titleRef.current = (x: SshTabView) => tabTitle(snap, x);

  const pickRef = useRef({ pick, pickBusy, onPicked, sessions: data?.sessions ?? [] });
  pickRef.current = { pick, pickBusy, onPicked, sessions: data?.sessions ?? [] };
  const ctl: PaneControl = useMemo(
    () => ({
      focus: focusPane,
      command,
      close: (tab) => void close(tab),
      menu: paneMenu,
      resize: (groupId: string, path: NodePath, ratio: number) => void sshLayout.update((d) => resizeGroup(d, groupId, path, ratio)).catch(layoutError),
      titleOf: (x) => titleRef.current(x),
      envOf: (x) => envRef.current(x),
      dragPane: (e, x) => dragStart.current(e, { kind: 'pane', tab: x.tab, label: titleRef.current(x) }),
      picker: () => {
        const { pick: p, pickBusy: b, onPicked: done, sessions } = pickRef.current;
        if (!p) return null;
        const at = live.current.views[p.at];
        return (
          <PanePicker
            sessions={sessions}
            same={at ? { label: titleRef.current(at), sub: `${at.user}@${at.host}${at.port !== 22 ? `:${at.port}` : ''}` } : null}
            busy={b}
            replacing={p.mode === 'replace'}
            onPick={(item) => void done(item)}
            onCancel={() => {
              setPick(null);
              const g = live.current.frontGroup;
              if (g) sshTabs.front(g.focus);
            }}
          />
        );
      },
    }),
    [focusPane, command, close, paneMenu, layoutError],
  );

  // Ctrl+Tab / Ctrl+Shift+Tab, Alt+1…9, Ctrl+Shift+W, and the split keys outside a terminal.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const front = frontGroup ? frontGroup.focus : null;
      const order = [...(windowMode ? [] : [null]), ...shown.map((g) => g.focus)];
      const i = order.indexOf(front);
      const target = e.target as HTMLElement | null;
      const typing = !!target && (target.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(target.tagName)) && !target.closest('.xterm');
      const pane = paneCommand(e, isMac());
      if (e.ctrlKey && e.key === 'Tab') {
        e.preventDefault();
        sshTabs.front(order[(i + (e.shiftKey ? order.length - 1 : 1)) % order.length]);
      } else if (e.altKey && !e.ctrlKey && !e.metaKey && /^[1-9]$/.test(e.key)) {
        const to = order[Number(e.key)];
        if (to !== undefined) {
          e.preventDefault();
          sshTabs.front(to);
        }
      } else if (pane?.kind === 'close' && front) {
        e.preventDefault();
        void close(front);
      } else if (pane && front && !typing && !pick) {
        e.preventDefault();
        command(pane, front);
      } else if (appModifier(e, isMac()) && e.shiftKey && e.key.toLowerCase() === 't') {
        e.preventDefault();
        if (windowMode) setNewPick(true);
        else sshTabs.front(null);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  });

  // The front tab's highlight glides between tabs; a tab opened while the page shows grows in.
  const stripRef = useRef<HTMLDivElement>(null);
  // Measured again when anything moves a tab: the order (envkitd's list can differ from ours), a name, a pane count.
  const stripKey = JSON.stringify(shown.map((g) => [g.id, views[g.focus] && tabTitle(snap, views[g.focus]), panes(g.tree).length]));
  const glide = useSlidingIndicator(stripRef, '[aria-selected="true"]', [frontGroup?.id, stripKey]);
  // tab -> when this view first saw it (0: already there on mount, never animated).
  const seen = useRef<Map<string, number> | null>(null);
  if (seen.current === null) seen.current = new Map(tabs.map((x) => [x.tab, 0]));
  const now = performance.now();
  for (const x of tabs) if (!seen.current.has(x.tab)) seen.current.set(x.tab, now);
  const isFresh = (tab: string) => now - (seen.current?.get(tab) || -1e9) < 400;

  if (!api) {
    return <p className="text-sm text-text-secondary">{t('ssh.unavailable')}</p>;
  }
  const frontView = frontGroup ? (views[frontGroup.focus] ?? null) : null;
  const canSplitFront = !!frontView && canSplit(layout, order, frontView.tab);
  return (
    <div className="ssh-root">
      <div ref={stripRef} className={cn('ssh-tabstrip', glide && 'is-glide', (paneDrag.drag?.target?.kind === 'strip' || dropOver) && 'is-drop')} role="tablist" aria-label={t('ssh.tabsLabel')} data-strip-drop="">
        {glide && <span aria-hidden className="ssh-tab-glide" style={glide} />}
        {windowMode && isMac() && <span className="ssh-win-lights app-drag" aria-hidden />}
        {!windowMode && (
          <button type="button" role="tab" aria-selected={frontGroup === null} className={cn('ssh-stab', frontGroup === null && 'on')} onClick={() => sshTabs.front(null)}>
            <Icon name="navDashboard" size={14} />
            {t('ssh.sessionsTab')}
          </button>
        )}
        {shown.map((g, i) => {
          const x = views[g.focus];
          if (!x) return null;
          return (
            <StripTab
              key={g.id}
              view={x}
              group={g}
              title={tabTitle(snap, x)}
              index={i}
              active={frontGroup?.id === g.id}
              fresh={panes(g.tree).some(isFresh) && panes(g.tree).length === 1}
              count={panes(g.tree).length}
              actions={tabActions}
              onClose={closeGroup}
              line={tabColor(sessionOf(x), envs)}
              env={envOf(sessionOf(x), envs)}
              dragged={dragging !== null && panes(g.tree).includes(dragging) && paneDrag.drag?.source.kind === 'tab'}
              onDragStart={(e) => paneDrag.start(e, { kind: 'tab', tab: x.tab, label: tabTitle(snap, x), whole: panes(g.tree).length > 1 })}
            />
          );
        })}
        <button type="button" className="ssh-stab add" aria-label={windowMode ? t('ssh.window.newTab') : t('ssh.newTab')} title={windowMode ? t('ssh.window.newTab') : undefined} onClick={() => (windowMode ? setNewPick(true) : sshTabs.front(null))}>
          <Icon name="plus" size={14} />
        </button>
        <span className={cn('grow', windowMode && 'app-drag')} />
        {frontView && (
          <OverflowMenu
            label={t('ssh.split.button')}
            onOpen={splitFeature.markSeen}
            items={[
              { id: 'right', label: t('ssh.split.right'), icon: 'splitRight', disabled: !canSplitFront, shortcut: paneShortcutLabel('splitRight', mac), hint: canSplitFront ? undefined : t('ssh.split.max', { n: MAX_PANES }), onSelect: () => startSplit(frontView.tab, 'right') },
              { id: 'down', label: t('ssh.split.down'), icon: 'splitDown', disabled: !canSplitFront, shortcut: paneShortcutLabel('splitDown', mac), onSelect: () => startSplit(frontView.tab, 'down') },
              { id: 'keys', label: t('ssh.keys.title'), icon: 'keyboard', onSelect: () => setKeysOpen(true) },
            ]}
            renderTrigger={(p) => (
              <button type="button" {...p} className="ssh-stab ssh-split-btn" aria-label={t('ssh.split.button')} title={t('ssh.split.button')}>
                <Icon name="splitRight" size={14} />
                <span>{t('ssh.split.button')}</span>
                {!splitFeature.seen && <NewDot title={t('nav.newFeature')} />}
              </button>
            )}
          />
        )}
      </div>
      {windowMode && (newPick || !frontGroup) ? (
        <div className="ssh-win-pick">
          <PanePicker
            sessions={data?.sessions ?? []}
            same={null}
            busy={pickBusy}
            replacing={false}
            onPick={(item) => void onNewPicked(item)}
            onCancel={() => setNewPick(false)}
          />
          {!frontGroup && <p className="m-0 text-xs text-text-muted">{t('ssh.window.empty')}</p>}
        </div>
      ) : frontGroup ? (
        <TabView key="front" group={frontGroup} views={views} pick={pick} ctl={ctl} dragNew={!dragFeature.seen} />
      ) : (
        <SessionsHome data={data} ready={ready} onReload={reload} onConnect={connect} busy={busy} />
      )}
      <Modal open={closeWin !== null} onClose={() => setCloseWin(null)} title={t('ssh.window.closeTitle')} guardChanges={false}>
        <p className="m-0 text-sm text-text-secondary">{t('ssh.window.closeBody', { count: closeWin?.connected.length ?? 0 })}</p>
        <div className="mt-4 flex flex-wrap justify-end gap-2">
          <Button onClick={() => setCloseWin(null)}>{t('ssh.cancel')}</Button>
          <Button variant="danger" onClick={() => void endWindowSessions()}>
            {t('ssh.window.end', { count: closeWin?.connected.length ?? 0 })}
          </Button>
          <Button variant="primary" autoFocus onClick={() => void keepInMain()}>
            {t('ssh.window.keep')}
          </Button>
        </div>
      </Modal>
      {paneDrag.drag && <DragLayer drag={paneDrag.drag} />}
      {!windowMode && <ExtensionDialogs />}
      <KeysDialog open={keysOpen} onClose={() => setKeysOpen(false)} />
      <Modal open={closeAsk !== null} onClose={() => setCloseAsk(null)} title={t('ssh.split.closeGroupTitle', { count: closeAsk?.length ?? 0 })} guardChanges={false}>
        <p className="m-0 text-sm text-text-secondary">{t('ssh.split.closeGroupBody', { count: closeAsk?.length ?? 0 })}</p>
        <div className="mt-4 flex flex-wrap justify-end gap-2">
          <Button onClick={() => setCloseAsk(null)}>{t('ssh.cancel')}</Button>
          <Button
            variant="danger"
            autoFocus
            onClick={() => {
              closeAsk?.forEach((id) => void close(id));
              setCloseAsk(null);
            }}
          >
            {t('ssh.split.closeGroupConfirm')}
          </Button>
        </div>
      </Modal>
      <Modal open={renaming !== null} onClose={() => setRenaming(null)} title={t('ssh.tabMenu.renameTitle')}>
        <form
          className="flex flex-col gap-3"
          onSubmit={(e) => {
            e.preventDefault();
            if (renaming) renameTab(renaming.tab, renaming.text).catch((err) => toast.error(errText(err), { reported: false }));
            setRenaming(null);
          }}
        >
          <Input autoFocus value={renaming?.text ?? ''} onChange={(e) => setRenaming((r) => r && { ...r, text: e.target.value })} aria-label={t('ssh.tabMenu.rename')} spellCheck={false} maxLength={60} />
          <p className="m-0 text-xs text-text-muted">{t('ssh.tabMenu.renameHint')}</p>
          <div className="flex flex-wrap justify-end gap-2">
            <Button type="button" onClick={() => setRenaming(null)}>
              {t('ssh.cancel')}
            </Button>
            <Button type="submit" variant="primary">
              {t('ssh.tabMenu.rename')}
            </Button>
          </div>
        </form>
      </Modal>
    </div>
  );
}
