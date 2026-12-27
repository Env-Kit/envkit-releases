/**
 * Servers → SSH home (design S1): quick connect, groups, the session list (with the ready servers
 * of an extension on top), the editor drawer, import from ~/.ssh/config, and an extension's own
 * lists beside the sessions.
 */
import { Fragment, useEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { useSearchParams } from 'react-router-dom';
import { useTranslation } from 'react-i18next';
import type { SshAiSettings, SshAuthKind, SshExportOptions, SshImportConflict, SshImportResult, SshQuickTarget, SshSession, SshSessionsList } from '@shared/ssh';
import { Icon } from '@/components/Icon';
import { ConfirmModal } from '@/components/ConfirmModal';
import { Dropdown } from '@/components/ui/Dropdown';
import { OverflowMenu } from '@/components/ui/OverflowMenu';
import { Modal } from '@/components/ui/Modal';
import { Button, Checkbox, Input, SearchInput } from '@/components/ui/primitives';
import { copyText } from '@/lib/clipboard';
import { envkit } from '@/lib/envkit';
import { canReorder, groupSessions, keyboardMovePlan, parseQuickConnect, recentSessions, shownIds, type MovePlan, type SessionFilter } from '@/lib/ssh';
import { readyRequest, type ReadySession } from '@/lib/server-sources';
import { extensions } from '@extensions';
import { Part } from '@/extensions/Part';
import type { ServerAction, ServersView } from '@/extensions/slots';
import { useSeenFeature } from '@/lib/seen-feature';
import { allEnvs, chipStyle, envOf } from '@/lib/ssh-env';
import { setServerStatsPref, useServerStatsPref } from '@/lib/ssh-stats';
import { useToast } from '@/lib/toast';
import { cn } from '@/lib/utils';
import { AiActivity } from './AiActivity';
import { EnvManager } from './EnvTags';
import { ExportSessionsDialog, ImportSessionsDialog, type ImportAsk } from './ExportSessionsDialog';
import { SessionEditor } from './SessionEditor';
import { TunnelsDialog } from './TunnelsDialog';
import { SnippetManager } from './SnippetEditor';
import { SessionList } from './SessionList';
import { MoveToGroupDialog } from './MoveToGroupDialog';
import { useSessionDrag } from './useSessionDrag';

const errText = (e: unknown) => (e instanceof Error ? e.message : e && typeof e === 'object' && 'message' in e ? String((e as { message?: unknown }).message ?? '') : String(e));

type ConnectTarget = SshQuickTarget & { port: number; user: string; auth: SshAuthKind };

export interface ConnectRequest {
  sessionId?: string;
  quick?: ConnectTarget;
  password?: string;
  save?: boolean;
  /** For the tab strip until the daemon's view arrives. */
  label: ConnectTarget & { name: string };
}

/** An extension's list a link asks for (`?view=<id>`). */
export const linkedView = (params: URLSearchParams): ServersView | undefined => extensions.serversViews.find((v) => v.id === params.get('view'));

export function SessionsHome({ data, ready, onReload, onConnect, busy }: { data: SshSessionsList | null; ready: ReadySession[]; onReload: () => void; onConnect: (r: ConnectRequest) => Promise<void>; busy: string | null }) {
  const { t } = useTranslation();
  const toast = useToast();
  const api = envkit.ssh;
  const [params, setParams] = useSearchParams();
  const [filter, setFilter] = useState<SessionFilter>(() => {
    const linked = linkedView(params);
    return linked ? { kind: 'view', id: linked.id } : { kind: 'all' };
  });
  // ?view=<id> (an extension's notice): that list, then the address is clean again.
  useEffect(() => {
    const linked = linkedView(params);
    if (!linked) return;
    setFilter({ kind: 'view', id: linked.id });
    setParams({}, { replace: true });
  }, [params, setParams]);
  const [q, setQ] = useState('');
  const [quick, setQuick] = useState('');
  const [quickAuth, setQuickAuth] = useState<SshAuthKind>('envkit');
  const [editing, setEditing] = useState<{ session: SshSession | null; key: number } | null>(null);
  const [deleting, setDeleting] = useState<SshSession | null>(null);
  const [askPassword, setAskPassword] = useState<{ req: ConnectRequest; canSave: boolean } | null>(null);
  const [password, setPassword] = useState('');
  const [save, setSave] = useState(false);
  // An extension's item of a server's menu, and the server it was picked for.
  const [acting, setActing] = useState<{ action: ServerAction; server: { host: string; port: number } } | null>(null);
  const actions = useMemo(() => extensions.serverActions.filter((a) => a.available()), []);
  // AI tools over MCP: what is allowed, and whose activity is open.
  const [ai, setAi] = useState<SshAiSettings | null>(null);
  const [activityFor, setActivityFor] = useState<{ id: string; name: string } | null>(null);
  // Command snippets (Servers → terminal → Snippets), managed from here too.
  const [snippets, setSnippets] = useState(false);
  const snippetsOn = !!api?.snippets && !!api.caps?.().snippets;
  // Environment tags (an envkitd that has the ops): the built-ins plus the user's own.
  const envsOn = !!api?.saveEnv && !!api.caps?.().envs;
  // The server status row under each terminal: one switch for every session (ssh.prefs).
  const statsCap = !!api?.setPrefs && !!api.caps?.().stats;
  const statsPref = useServerStatsPref();
  const envs = useMemo(() => (envsOn ? allEnvs(data?.envs, t) : []), [envsOn, data?.envs, t]);
  const [managingEnvs, setManagingEnvs] = useState(false);
  const [exporting, setExporting] = useState(false);
  const [importAsk, setImportAsk] = useState<ImportAsk | null>(null);
  useEffect(() => {
    void api
      ?.aiSettings()
      .then(setAi)
      .catch(() => {});
  }, [api]);
  const aiReady = (e: ReadySession) => ai !== null && e.source.aiAllowed(ai).includes(e.id);
  const toggleReadyAi = (e: ReadySession, allowed: boolean) =>
    void e.source
      .setAi(e, allowed)
      .then((next) => {
        setAi(next);
        if (allowed && !next.enabled) toast.info(t('ssh.ai.masterOffHint'));
      })
      .catch((err) => toast.error(errText(err), { reported: false }));
  const view = filter.kind === 'view' ? extensions.serversViews.find((v) => v.id === filter.id) : undefined;
  const now = Date.now();
  const sessions = data?.sessions ?? [];
  const groups = useMemo(() => groupSessions(sessions, filter, q, (s) => envOf(s, envs)?.name), [sessions, filter, q, envs]);
  // The Environments block lists the tags some session has.
  const usedEnvs = envs.filter((e) => sessions.some((s) => s.env === e.id));
  const shownReady = ready.filter((e) => (filter.kind === 'all' || (filter.kind === 'source' && filter.id === e.source.id)) && (!q || `${e.name} ${e.host}`.toLowerCase().includes(q.toLowerCase())));
  const recent = recentSessions(sessions, 4);

  // Drag-and-drop, Alt+Up/Down and Move to group… (an envkitd with ssh.moveSessions).
  const moveOn = !!api?.moveSessions && !!api.caps?.().move;
  const reorderOn = moveOn && canReorder(filter, q);
  const moveFeature = useSeenFeature('feat-ssh-session-dnd');
  const [movingTo, setMovingTo] = useState<SshSession | null>(null);
  // Port forwarding (an envkitd with ssh.tunnels): the dialog's session id, and the running
  // tunnels per session for the rows' mark (asked every 5 s while a session has tunnels and the
  // window is visible).
  const tunnelsOn = !!api?.tunnels && !!api.caps?.().tunnels;
  const tunnelsFeature = useSeenFeature('feat-ssh-tunnels');
  const [tunnelsFor, setTunnelsFor] = useState<string | null>(null);
  const [runningTunnels, setRunningTunnels] = useState<Map<string, number>>(() => new Map());
  const anyTunnels = tunnelsOn && sessions.some((s) => (s.tunnels?.length ?? 0) > 0);
  useEffect(() => {
    if (!anyTunnels) {
      setRunningTunnels(new Map());
      return;
    }
    const read = () => {
      if (document.hidden) return;
      void api
        ?.tunnels?.()
        .then((st) => {
          const m = new Map<string, number>();
          for (const r of st.runs) if (r.phase === 'listening') m.set(r.sessionId, (m.get(r.sessionId) ?? 0) + 1);
          setRunningTunnels(m);
        })
        .catch(() => {});
    };
    read();
    const timer = setInterval(read, 5000);
    document.addEventListener('visibilitychange', read);
    return () => {
      clearInterval(timer);
      document.removeEventListener('visibilitychange', read);
    };
  }, [anyTunnels, api, tunnelsFor]);
  const [announce, setAnnounce] = useState('');
  // After a keyboard move the row is drawn again: its Connect button gets the focus back.
  const refocus = useRef<string | null>(null);
  useEffect(() => {
    const id = refocus.current;
    if (!id) return;
    refocus.current = null;
    const row = document.querySelector<HTMLElement>(`[data-session="${CSS.escape(id)}"]`);
    if (row && !row.contains(document.activeElement)) row.querySelector<HTMLElement>('.ssh-act button')?.focus({ preventScroll: false });
  }, [data]);
  const moveSessions = async (ids: string[], plan: MovePlan, opts?: { keyboard?: boolean }) => {
    try {
      await api!.moveSessions!(ids, plan.group, { beforeId: plan.beforeId, shown: shownIds(sessions, plan.group) });
      if (opts?.keyboard) refocus.current = ids[0];
      onReload();
      return true;
    } catch (e) {
      toast.error(errText(e), { reported: false });
      return false;
    }
  };
  const { drag, onPointerDown } = useSessionDrag({ enabled: reorderOn, groups, onMove: (ids, plan) => void moveSessions(ids, plan) });
  const keyMove = (s: SshSession, dir: 'up' | 'down') => {
    const plan = keyboardMovePlan(groups, s.id, dir);
    if (!plan) return;
    const g = groups.find((x) => x.group === plan.group)?.sessions ?? [];
    const i = g.findIndex((x) => x.id === s.id);
    void moveSessions([s.id], plan, { keyboard: true }).then((ok) => {
      if (ok) setAnnounce(t('ssh.move.position', { name: s.name, position: dir === 'up' ? i : i + 2, count: g.length, group: plan.group ?? t('ssh.ungrouped') }));
    });
  };
  const dropTarget = drag?.target;
  const asideDrop = (group: string | null) => (reorderOn ? { 'data-drop-group': group ?? '' } : {});
  const asideOn = (group: string | null) => dropTarget?.kind === 'group' && dropTarget.group === group;
  // Nothing saved and no ready server: the list's empty state carries the next step alone.
  const nothingYet = data !== null && sessions.length === 0 && ready.length === 0;

  // Ctrl+Shift+Q: quick connect.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.key.toLowerCase() === 'q') {
        e.preventDefault();
        document.getElementById('ssh-quick')?.focus();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);

  const connectSession = (s: SshSession) => {
    const req: ConnectRequest = { sessionId: s.id, label: { name: s.name, host: s.host, port: s.port, user: s.user, auth: s.auth } };
    if (s.auth === 'password' && !s.hasPassword) {
      setPassword('');
      setSave(false);
      return setAskPassword({ req, canSave: true });
    }
    void onConnect(req);
  };

  const quickTarget = parseQuickConnect(quick);
  const connectQuick = () => {
    if (!quickTarget) return;
    const req: ConnectRequest = {
      quick: { ...quickTarget, auth: quickAuth },
      label: { name: `${quickTarget.user}@${quickTarget.host}`, ...quickTarget, auth: quickAuth },
    };
    if (quickAuth === 'password') {
      setPassword('');
      return setAskPassword({ req, canSave: false });
    }
    void onConnect(req);
  };

  const favorite = async (s: SshSession) => {
    try {
      await api?.saveSession({ ...s, favorite: !s.favorite });
      onReload();
    } catch (e) {
      toast.error(errText(e), { reported: false });
    }
  };

  // The import toast also says how many jump hosts were linked or not found.
  const withJumpCounts = (base: string, r: { jumpsLinked?: number; jumpsDropped?: number; unsupportedProxy?: number }) =>
    [
      base,
      r.jumpsLinked ? t('ssh.jump.linked', { n: r.jumpsLinked }) : '',
      r.jumpsDropped ? t('ssh.jump.dropped', { n: r.jumpsDropped }) : '',
      r.unsupportedProxy ? t('ssh.jump.proxyUnsupported', { n: r.unsupportedProxy }) : '',
    ]
      .filter(Boolean)
      .join(' ');

  const importConfig = async () => {
    try {
      const r = await api!.importConfig();
      toast.success(withJumpCounts(t('ssh.imported', { added: r.added, skipped: r.skipped }), r));
      onReload();
    } catch (e) {
      toast.error(errText(e), { reported: false });
    }
  };

  const importFileFeature = useSeenFeature('feat-ssh-import-sessions');
  const encryptedFeature = useSeenFeature('feat-ssh-export-encrypted');
  const importedText = (r: SshImportResult) => {
    // An export with snippets (and only then) also says how many of them came in.
    const base = r.snippetsAdded != null ? t('ssh.importedWithSnippets', { added: r.added, skipped: r.skipped, snippetsAdded: r.snippetsAdded, snippetsSkipped: r.snippetsSkipped ?? 0 }) : t('ssh.imported', { added: r.added, skipped: r.skipped });
    return [
      withJumpCounts(base, r),
      r.replaced ? t('ssh.importDialog.replaced', { n: r.replaced }) : '',
      r.secretsSaved ? t('ssh.importDialog.secretsSaved', { n: r.secretsSaved }) : '',
      r.secretsNotSaved ? t('ssh.importDialog.secretsNotSaved', { n: r.secretsNotSaved }) : '',
    ]
      .filter(Boolean)
      .join(' ');
  };
  // Picks the file (no path yet), then asks for the passphrase of an encrypted one and, when some
  // of its sessions are already here, what to do with them; each answer calls the op again.
  const runImport = async (opts: { path?: string; passphrase?: string; onConflict?: SshImportConflict }) => {
    try {
      const r = await api!.importSessions(opts);
      if (r.canceled) return;
      if (r.needsChoice && r.path) {
        setImportAsk({ path: r.path, step: 'conflict', passphrase: opts.passphrase, conflicts: r.conflicts ?? 0 });
        return;
      }
      setImportAsk(null);
      if (r.secretsNotSaved) toast.warning(importedText(r));
      else toast.success(importedText(r));
      onReload();
    } catch (e) {
      const code = e && typeof e === 'object' && 'code' in e ? (e as { code?: unknown }).code : undefined;
      const path = e && typeof e === 'object' && 'path' in e ? String((e as { path?: unknown }).path ?? '') : opts.path;
      if (code === 'NEEDS_PASSPHRASE' && path) setImportAsk({ path, step: 'passphrase' });
      else if (code === 'BAD_PASSPHRASE' && path) setImportAsk({ path, step: 'passphrase', error: errText(e) });
      else {
        setImportAsk(null);
        toast.error(errText(e), { reported: false });
      }
    }
  };
  const importFile = () => {
    importFileFeature.markSeen();
    void runImport({});
  };
  const exportFile = async (opts: SshExportOptions) => {
    try {
      const r = await api!.exportSessions(opts);
      if (!r.ok || !r.path) return false;
      const saved = t(r.encrypted ? 'ssh.exportDialog.savedEncrypted' : 'ssh.exported', { path: r.path });
      if (r.withoutSecret) toast.warning(`${saved} ${t('ssh.exportDialog.withoutSecret', { n: r.withoutSecret })}`);
      else toast.success(saved);
      return true;
    } catch (e) {
      toast.error(errText(e), { reported: false });
      return false;
    }
  };

  const count = (f: SessionFilter) => (f.kind === 'favorites' ? sessions.filter((s) => s.favorite).length : f.kind === 'group' ? sessions.filter((s) => s.group === f.group).length : f.kind === 'env' ? sessions.filter((s) => s.env === f.env).length : f.kind === 'source' ? ready.filter((e) => e.source.id === f.id).length : f.kind === 'view' ? (extensions.serversViews.find((v) => v.id === f.id)?.count(data) ?? 0) : sessions.length + ready.length);
  const item = (f: SessionFilter, label: React.ReactNode, icon: React.ReactNode, key: string) => {
    const on = filter.kind === f.kind && (f.kind !== 'group' || (filter.kind === 'group' && filter.group === f.group)) && (f.kind !== 'env' || (filter.kind === 'env' && filter.env === f.env)) && ((f.kind !== 'source' && f.kind !== 'view') || ((filter.kind === 'source' || filter.kind === 'view') && filter.id === f.id));
    // A group is also where a dragged session can be dropped.
    const drop = f.kind === 'group' ? asideDrop(f.group) : {};
    return (
      <button key={key} type="button" className={cn('ssh-gitem', on && 'on', f.kind === 'group' && asideOn(f.group) && 'ssh-drop-on')} aria-pressed={on} onClick={() => setFilter(f)} {...drop}>
        {icon}
        <span className="ssh-gname">{label}</span>
        <span className="ssh-n">{count(f)}</span>
      </button>
    );
  };

  return (
    <div className="ssh-home">
      <aside className="ssh-groups" aria-label={t('ssh.groupsLabel')}>
        {item({ kind: 'all' }, t('ssh.allSessions'), <Icon name="layers" size={16} />, 'all')}
        {item({ kind: 'favorites' }, t('ssh.favorites'), <Icon name="star" size={16} />, 'fav')}
        {(ready.length > 0 || (data?.groups ?? []).length > 0) && <div className="ssh-glabel">{t('ssh.groups')}</div>}
        {extensions.serverSources.filter((s) => ready.some((e) => e.source === s)).map((s) => item({ kind: 'source', id: s.id }, t(s.titleKey), <s.Mark size={15} />, `src-${s.id}`))}
        {(data?.groups ?? []).map((g) => item({ kind: 'group', group: g }, g, <Icon name="folder" size={16} />, `g-${g}`))}
        {/* While dragging: drop here to take a session out of its group. */}
        {drag && (
          <div className={cn('ssh-gitem ssh-gdrop', asideOn(null) && 'ssh-drop-on')} {...asideDrop(null)}>
            <Icon name="folder" size={16} />
            <span className="ssh-gname">{t('ssh.ungrouped')}</span>
          </div>
        )}
        {usedEnvs.length > 0 && (
          <>
            <div className="ssh-glabel">{t('ssh.envs')}</div>
            {usedEnvs.map((e) => item({ kind: 'env', env: e.id }, e.name, <span className="ssh-colordot" style={{ background: chipStyle(e).color }} aria-hidden />, `e-${e.id}`))}
          </>
        )}
        {recent.length > 0 && (
          <>
            <div className="ssh-glabel">{t('ssh.recent')}</div>
            {recent.map((s) => (
              <button key={s.id} type="button" className="ssh-gitem" onClick={() => connectSession(s)} title={t('ssh.connectTo', { name: s.name })}>
                <span className="ssh-colordot" style={s.color ? { background: s.color } : undefined} aria-hidden />
                <span className="ssh-gname">{s.name}</span>
              </button>
            ))}
          </>
        )}
        {extensions.serversViews
          .filter((v) => v.count(data) > 0)
          .map((v) => (
            <Fragment key={v.id}>
              <div className="ssh-glabel">{t(v.groupKey)}</div>
              {item({ kind: 'view', id: v.id }, t(v.labelKey), <Icon name={v.icon} size={16} />, v.id)}
            </Fragment>
          ))}
      </aside>
      {view ? (
        <div className="ssh-main" key={view.id}>
          <Part of={view.Page} props={{ sessions, onConnect, query: q, onQuery: setQ }} />
        </div>
      ) : (
      <div className="ssh-main" key="sessions">
        <p className="ssh-intro">
          <Icon name="levelInfo" size={16} aria-hidden />
          <span>{t('ssh.intro')}</span>
        </p>
        <form
          className="ssh-qc"
          onSubmit={(e) => {
            e.preventDefault();
            connectQuick();
          }}
        >
          <label htmlFor="ssh-quick" className="ssh-qc-title">
            {t('ssh.quickConnect')}
          </label>
          <div className="ssh-qc-field">
            <Icon name="terminal" size={16} className="ssh-qc-ic" />
            <Input id="ssh-quick" dir="ltr" value={quick} onChange={(e) => setQuick(e.target.value)} placeholder="root@host:22" spellCheck={false} autoComplete="off" aria-describedby="ssh-quick-hint" />
            <span id="ssh-quick-hint" className="sr-only">
              {t('ssh.quickHint')}
            </span>
          </div>
          <div className="w-44">
            <Dropdown<SshAuthKind>
              value={quickAuth}
              onChange={setQuickAuth}
              ariaLabel={t('ssh.field.auth')}
              options={(['envkit', 'password', 'agent'] as SshAuthKind[]).map((a) => ({ value: a, label: t(`ssh.auth.${a}`) }))}
            />
          </div>
          {/* Mint once there is an address to connect to: until then the page's one action is elsewhere. */}
          <Button type="submit" variant={quickTarget ? 'primary' : 'ghost'} disabled={!quickTarget} busy={busy === 'quick'}>
            {t('ssh.connect')}
          </Button>
        </form>
        {!nothingYet && (
          <div className="flex flex-wrap items-center gap-3">
            <div className="w-80 max-w-full">
              <SearchInput value={q} onChange={(e) => setQ(e.target.value)} placeholder={t('ssh.search')} aria-label={t('ssh.search')} controlSize="default" />
            </div>
            <span className="grow" />
            <Button size="sm" onClick={() => setEditing({ session: null, key: Date.now() })}>
              <Icon name="plus" size={14} />
              {t('ssh.newSession')}
            </Button>
            <OverflowMenu
              label={t('ssh.moreActions')}
              items={[
                { id: 'import', label: t('ssh.importConfig'), icon: 'download', onSelect: () => void importConfig() },
                { id: 'importFile', label: t('ssh.importFile'), icon: 'download', newDot: importFileFeature.seen ? undefined : t('nav.newFeature'), onSelect: () => void importFile() },
                {
                  id: 'export',
                  label: t('ssh.export'),
                  icon: 'upload',
                  newDot: encryptedFeature.seen ? undefined : t('nav.newFeature'),
                  onSelect: () => {
                    encryptedFeature.markSeen();
                    setExporting(true);
                  },
                },
                ...(envsOn ? [{ id: 'envs', label: t('ssh.envs'), icon: 'layers' as const, onSelect: () => setManagingEnvs(true) }] : []),
                ...(snippetsOn ? [{ id: 'snippets', label: t('ssh.snippets.manageAll'), icon: 'code' as const, onSelect: () => setSnippets(true) }] : []),
                ...(statsCap && statsPref !== null
                  ? [
                      {
                        id: 'serverStats',
                        label: t('ssh.sys.menu'),
                        icon: (statsPref ? 'check' : 'pulse') as 'check' | 'pulse',
                        hint: statsPref ? t('ssh.sys.menuOn') : t('ssh.sys.menuOff'),
                        onSelect: () => void setServerStatsPref(!statsPref).catch((e: unknown) => toast.error(e instanceof Error ? e.message : String(e), { reported: false })),
                      },
                    ]
                  : []),
              ]}
            />
          </div>
        )}
        <SessionList
          groups={groups}
          sessions={sessions}
          envs={envs}
          ready={shownReady}
          now={now}
          busy={busy}
          onConnect={connectSession}
          onConnectReady={(e) => void onConnect(readyRequest(e))}
          onEdit={(s) => setEditing({ session: s, key: Date.now() })}
          onDuplicate={(s) => setEditing({ session: { ...s, id: '', name: t('ssh.copyOf', { name: s.name }), hasPassword: false, hasPassphrase: false, aiAllowed: false }, key: Date.now() })}
          onDelete={setDeleting}
          onFavorite={(s) => void favorite(s)}
          onCopyCommand={(cmd) => void copyText(cmd).then((ok) => ok && toast.success(t('ssh.copied')))}
          actions={actions}
          onAction={(action, server) => setActing({ action, server })}
          onNew={() => setEditing({ session: null, key: Date.now() })}
          onImport={() => void importConfig()}
          onImportFile={api ? importFile : undefined}
          filtered={q.trim() !== '' || filter.kind !== 'all'}
          aiReady={aiReady}
          onToggleReadyAi={api ? toggleReadyAi : undefined}
          onAiActivity={api ? setActivityFor : undefined}
          reorder={moveOn ? { enabled: reorderOn, drag, onPointerDown, onKeyMove: keyMove } : undefined}
          onMoveTo={
            moveOn
              ? (s) => {
                  moveFeature.markSeen();
                  setMovingTo(s);
                }
              : undefined
          }
          moveNew={!moveFeature.seen}
          onTunnels={
            tunnelsOn
              ? (s) => {
                  tunnelsFeature.markSeen();
                  setTunnelsFor(s.id);
                }
              : undefined
          }
          tunnelsNew={!tunnelsFeature.seen}
          runningTunnels={runningTunnels}
        />
        <span className="sr-only" role="status" aria-live="polite">
          {announce}
        </span>
      </div>
      )}
      {editing && (
        <SessionEditor
          key={editing.key}
          open
          session={editing.session?.id ? editing.session : editing.session && { ...editing.session, id: '' }}
          groups={data?.groups ?? []}
          sessions={data?.sessions ?? []}
          envs={envs}
          onEnvsChanged={onReload}
          onClose={() => setEditing(null)}
          onSaved={() => onReload()}
        />
      )}
      {tunnelsFor && sessions.find((s) => s.id === tunnelsFor) && (
        <TunnelsDialog session={sessions.find((s) => s.id === tunnelsFor) as SshSession} onClose={() => setTunnelsFor(null)} onChanged={onReload} />
      )}
      <ConfirmModal
        open={deleting !== null}
        onClose={() => setDeleting(null)}
        title={t('ssh.deleteSessionTitle')}
        message={deleting?.usedAsJumpBy?.length ? `${t('ssh.deleteSessionBody', { name: deleting.name })} ${t('ssh.jump.usedBy', { names: deleting.usedAsJumpBy.join(', '), count: deleting.usedAsJumpBy.length })}` : t('ssh.deleteSessionBody', { name: deleting?.name ?? '' })}
        confirmLabel={t('ssh.delete')}
        onConfirm={async () => {
          if (!deleting) return;
          try {
            await api?.deleteSession(deleting.id);
            onReload();
          } catch (e) {
            toast.error(errText(e), { reported: false });
          }
          setDeleting(null);
        }}
      />
      <Modal open={askPassword !== null} onClose={() => setAskPassword(null)} title={t('ssh.passwordTitle', { host: askPassword ? `${askPassword.req.label.user}@${askPassword.req.label.host}` : '' })}>
        <form
          className="flex flex-col gap-3"
          onSubmit={(e) => {
            e.preventDefault();
            if (!askPassword || !password) return;
            const req = { ...askPassword.req, password, save: askPassword.canSave && save };
            setAskPassword(null);
            void onConnect(req);
          }}
        >
          <Input type="password" autoFocus value={password} onChange={(e) => setPassword(e.target.value)} aria-label={t('ssh.field.password')} autoComplete="off" />
          {askPassword?.canSave && (
            <label className="flex items-center gap-2 text-sm">
              <Checkbox checked={save} onChange={(e) => setSave(e.target.checked)} />
              {t('ssh.saveSecret')}
            </label>
          )}
          <div className="flex flex-wrap justify-end gap-2">
            <Button type="button" onClick={() => setAskPassword(null)}>
              {t('ssh.cancel')}
            </Button>
            <Button type="submit" variant="primary" disabled={!password}>
              {t('ssh.connect')}
            </Button>
          </div>
        </form>
      </Modal>
      {movingTo && (
        <MoveToGroupDialog
          session={movingTo}
          groups={data?.groups ?? []}
          onClose={() => setMovingTo(null)}
          onMove={async (group) => {
            const ok = await moveSessions([movingTo.id], { group, beforeId: null });
            if (ok) toast.success(t('ssh.move.moved', { name: movingTo.name, group: group ?? t('ssh.ungrouped') }));
            return ok;
          }}
        />
      )}
      {drag &&
        createPortal(
          // Beside the pointer on the reading side's end (left of it in an RTL window).
          <div className="ssh-dragghost" style={document.documentElement.dir === 'rtl' ? { left: drag.x - 14, top: drag.y + 10, transform: 'translateX(-100%)' } : { left: drag.x + 14, top: drag.y + 10 }} aria-hidden>
            <Icon name="grip" size={14} />
            <span className="ssh-trunc">{drag.name}</span>
          </div>,
          document.body,
        )}
      {exporting && <ExportSessionsDialog onClose={() => setExporting(false)} onExport={exportFile} />}
      {importAsk && <ImportSessionsDialog key={`${importAsk.path}:${importAsk.step}`} ask={importAsk} onClose={() => setImportAsk(null)} onSubmit={(o) => runImport({ path: importAsk.path, ...o })} />}
      {managingEnvs && <EnvManager envs={envs} onClose={() => setManagingEnvs(false)} onChanged={onReload} />}
      {snippets && <SnippetManager sessions={sessions} groups={data?.groups ?? []} onClose={() => setSnippets(false)} />}
      {activityFor && <AiActivity server={activityFor} onClose={() => setActivityFor(null)} />}
      {acting && <Part of={acting.action.Dialog} props={{ server: acting.server, onClose: () => setActing(null) }} />}
    </div>
  );
}
