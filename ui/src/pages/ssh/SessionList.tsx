/**
 * Servers → SSH home (design S1): the session list, grouped, with the ready servers on top (EnvKit's
 * key, root, no prompt; server-sources.ts). Presentational: the data and the actions come
 * from SessionsHome.
 */
import { Fragment, memo, type KeyboardEvent as ReactKeyboardEvent, type PointerEvent as ReactPointerEvent } from 'react';
import { useTranslation } from 'react-i18next';
import type { SshEnvTag, SshSession } from '@shared/ssh';
import { Icon } from '@/components/Icon';
import { Button } from '@/components/ui/primitives';
import { OverflowMenu } from '@/components/ui/OverflowMenu';
import { AUTH_ICON, agoParts, jumpChain, targetLabel, type SessionGroup } from '@/lib/ssh';
import type { ReadySession } from '@/lib/server-sources';
import type { ServerAction } from '@/extensions/slots';
import { envOf, tabColor } from '@/lib/ssh-env';
import { cn } from '@/lib/utils';
import { EnvChip } from './EnvTags';
import type { SessionDrag } from './useSessionDrag';

/** Drag-and-drop and the keyboard moves (SessionsHome owns the state). */
export interface SessionReorder {
  /** Whole groups are shown (no search, favourites or environment): rows can be dragged. */
  enabled: boolean;
  drag: SessionDrag | null;
  onPointerDown: (e: ReactPointerEvent<HTMLElement>, s: SshSession) => void;
  /** Alt+Up / Alt+Down on a row. */
  onKeyMove: (s: SshSession, dir: 'up' | 'down') => void;
}

export interface SessionListProps {
  groups: SessionGroup[];
  /** Every saved session (to name a session's jump host). */
  sessions?: SshSession[];
  /** Every environment tag (empty on an older envkitd). */
  envs?: SshEnvTag[];
  /** Ready servers, grouped by their source. */
  ready?: ReadySession[];
  now: number;
  busy: string | null;
  onConnect: (s: SshSession) => void;
  onConnectReady?: (s: ReadySession) => void;
  onEdit: (s: SshSession) => void;
  onDuplicate: (s: SshSession) => void;
  onDelete: (s: SshSession) => void;
  onFavorite: (s: SshSession) => void;
  onCopyCommand: (cmd: string) => void;
  /** Items of an extension in every server's menu. */
  actions?: ServerAction[];
  onAction?: (a: ServerAction, server: { host: string; port: number }) => void;
  /** Nothing saved and nothing filtered out: the empty state's one button. */
  onNew?: () => void;
  onImport?: () => void;
  /** Import a file another EnvKit exported (Export sessions): the toolbar menu is hidden while the list is empty. */
  onImportFile?: () => void;
  /** A search or a group is narrowing the list (an empty result is "no match", not "nothing yet"). */
  filtered?: boolean;
  /** Whether AI tools may use a ready server. */
  aiReady?: (s: ReadySession) => boolean;
  onToggleReadyAi?: (s: ReadySession, allowed: boolean) => void;
  /** A server's AI activity (a session id, or `<source>:<id>`). */
  onAiActivity?: (server: { id: string; name: string }) => void;
  /** Dragging rows (an envkitd with ssh.moveSessions). */
  reorder?: SessionReorder;
  /** The row menu's Move to group…; `moveNew` shows its new-feature dot. */
  onMoveTo?: (s: SshSession) => void;
  moveNew?: boolean;
  /** The row menu's Port forwarding… (an envkitd with ssh.tunnels); `tunnelsNew` shows its new-feature dot. */
  onTunnels?: (s: SshSession) => void;
  tunnelsNew?: boolean;
  /** Running tunnels per session id (a quiet mark by the name). */
  runningTunnels?: Map<string, number>;
}

/** A quiet mark by the name of a server with tunnels running. */
function TunnelMark({ count }: { count: number }) {
  const { t } = useTranslation();
  const label = t('ssh.tunnels.running', { count });
  return (
    <span className="inline-flex shrink-0 items-center gap-0.5 text-xs text-success" title={label} aria-label={label} role="img">
      <Icon name="network" size={13} />
      {count}
    </span>
  );
}

/** A quiet mark by the name of a server AI tools may use. */
function AiMark() {
  const { t } = useTranslation();
  return (
    <span className="inline-flex shrink-0 text-text-secondary" title={t('ssh.ai.badge')} aria-label={t('ssh.ai.badge')} role="img">
      <Icon name="sparkles" size={13} />
    </span>
  );
}

export function sshCommand(s: { user: string; host: string; port: number }): string {
  return `ssh ${s.port === 22 ? '' : `-p ${s.port} `}${s.user}@${s.host}`;
}

/** "via bastion": the session connects through a jump host (warning tone when it is gone). */
function JumpMark({ s, all }: { s: SshSession; all?: SshSession[] }) {
  const { t } = useTranslation();
  const chain = all ? jumpChain(all, s.id) : null;
  const direct = all?.find((x) => x.id === s.jumpId);
  if (s.jumpMissing || !direct) {
    return (
      <span className="shrink-0 truncate text-xs text-warning" title={t('ssh.jump.missing')}>
        {t('ssh.jump.via', { name: '?' })}
      </span>
    );
  }
  return (
    <span className="shrink-0 truncate text-xs text-text-muted" title={t('ssh.jump.viaTitle', { chain: (chain ?? [direct]).map((c) => c.name).join(' → ') })}>
      {t('ssh.jump.via', { name: direct.name })}
    </span>
  );
}

function Ago({ at, now }: { at: number | undefined; now: number }) {
  const { t } = useTranslation();
  const p = agoParts(at, now);
  return <span className="ssh-c-last text-text-secondary">{p ? t(p[0], { count: p[1] }) : t('ssh.never')}</span>;
}

const Row = memo(function Row({ s, now, busy, p, drop, dragged }: { s: SshSession; now: number; busy: boolean; p: SessionListProps; drop: 'before' | 'after' | null; dragged: boolean }) {
  const { t } = useTranslation();
  const env = envOf(s, p.envs ?? []);
  const r = p.reorder;
  const onKeyDown = (e: ReactKeyboardEvent<HTMLDivElement>) => {
    if (!r?.enabled || !e.altKey || e.ctrlKey || e.metaKey || e.shiftKey || (e.key !== 'ArrowUp' && e.key !== 'ArrowDown')) return;
    e.preventDefault();
    r.onKeyMove(s, e.key === 'ArrowUp' ? 'up' : 'down');
  };
  return (
    <div
      className={cn('ssh-srow', r?.enabled && 'ssh-draggable', drop && `ssh-drop-${drop}`, dragged && 'ssh-dragged')}
      data-session={s.id}
      onPointerDown={r ? (e) => r.onPointerDown(e, s) : undefined}
      onKeyDown={r ? onKeyDown : undefined}
    >
      {r && (
        <span className="ssh-grip" aria-hidden title={r.enabled ? t('ssh.move.handle') : t('ssh.move.handleOff')}>
          <Icon name="grip" size={14} />
        </span>
      )}
      <button type="button" className={s.favorite ? 'ssh-star on' : 'ssh-star'} aria-pressed={s.favorite} aria-label={t('ssh.favorite')} onClick={() => p.onFavorite(s)}>
        <Icon name={s.favorite ? 'starFilled' : 'star'} size={16} />
      </button>
      <div className="ssh-name">
        <span className="ssh-colordot" style={tabColor(s, p.envs ?? []) ? { background: tabColor(s, p.envs ?? []) } : undefined} aria-hidden />
        <span className="ssh-trunc ssh-ltr">{s.name}</span>
        {env && <EnvChip env={env} />}
        {s.aiAllowed && <AiMark />}
        {s.jumpId && <JumpMark s={s} all={p.sessions} />}
        {!!p.runningTunnels?.get(s.id) && <TunnelMark count={p.runningTunnels.get(s.id) ?? 0} />}
      </div>
      <span className="ssh-host ssh-c-host">{targetLabel(s)}</span>
      <Ago at={s.lastConnected} now={now} />
      <span className="ssh-auth ssh-c-auth">
        <Icon name={AUTH_ICON[s.auth]} size={14} />
        <span className="ssh-trunc">{t(`ssh.auth.${s.auth}`)}</span>
      </span>
      <span className="ssh-act">
        <Button size="sm" variant={busy ? 'primary' : 'ghost'} busy={busy} onClick={() => p.onConnect(s)} aria-keyshortcuts={r?.enabled ? 'Alt+ArrowUp Alt+ArrowDown' : undefined}>
          {t('ssh.connect')}
        </Button>
        <OverflowMenu
          label={t('ssh.moreFor', { name: s.name })}
          items={[
            { id: 'edit', label: t('ssh.edit'), icon: 'edit', onSelect: () => p.onEdit(s) },
            ...(p.onMoveTo ? [{ id: 'move', label: t('ssh.move.toGroup'), icon: 'folder' as const, newDot: p.moveNew ? t('nav.newFeature') : undefined, onSelect: () => p.onMoveTo?.(s) }] : []),
            ...(p.onTunnels ? [{ id: 'tunnels', label: t('ssh.tunnels.menu'), icon: 'network' as const, newDot: p.tunnelsNew ? t('nav.newFeature') : undefined, onSelect: () => p.onTunnels?.(s) }] : []),
            { id: 'dup', label: t('ssh.duplicate'), icon: 'copy', onSelect: () => p.onDuplicate(s) },
            { id: 'cmd', label: t('ssh.copyCommand'), icon: 'terminal', onSelect: () => p.onCopyCommand(sshCommand(s)) },
            ...(p.actions ?? []).map((a) => ({ id: a.id, label: t(a.labelKey), icon: a.icon, onSelect: () => p.onAction?.(a, { host: s.host, port: s.port }) })),
            ...(p.onAiActivity ? [{ id: 'ai', label: t('ssh.ai.activity'), icon: 'sparkles' as const, onSelect: () => p.onAiActivity?.({ id: s.id, name: s.name }) }] : []),
            { id: 'del', label: t('ssh.delete'), icon: 'trash', danger: true, onSelect: () => p.onDelete(s) },
          ]}
        />
      </span>
    </div>
  );
});

export function SessionList(p: SessionListProps) {
  const { t } = useTranslation();
  const ready = p.ready ?? [];
  const sources = [...new Set(ready.map((e) => e.source))];
  const empty = p.groups.length === 0 && ready.length === 0;
  if (empty && !p.filtered) {
    return (
      <section className="ssh-list ssh-empty" aria-label={t('ssh.sessionsTitle')}>
        <span className="ssh-empty-ic" aria-hidden>
          <Icon name="terminal" size={22} />
        </span>
        <h3>{t('ssh.emptyTitle')}</h3>
        <p>{t('ssh.emptyBody')}</p>
        <div className="mt-3 flex flex-wrap items-center justify-center gap-2">
          {p.onNew && (
            <Button variant="primary" onClick={p.onNew}>
              <Icon name="plus" size={16} />
              {t('ssh.newSession')}
            </Button>
          )}
          {p.onImport && <Button onClick={p.onImport}>{t('ssh.importConfig')}</Button>}
          {p.onImportFile && <Button onClick={p.onImportFile}>{t('ssh.importFile')}</Button>}
        </div>
      </section>
    );
  }
  return (
    <section className="ssh-list" aria-label={t('ssh.sessionsTitle')}>
      <div className="ssh-srow head" aria-hidden>
        <span />
        <span>{t('ssh.col.name')}</span>
        <span className="ssh-c-host">{t('ssh.col.host')}</span>
        <span className="ssh-c-last">{t('ssh.col.last')}</span>
        <span className="ssh-c-auth">{t('ssh.col.auth')}</span>
        <span />
      </div>
      {sources.map((source) => {
        const servers = ready.filter((e) => e.source === source);
        return (
          <Fragment key={source.id}>
            <div className="ssh-ghdr">
              <source.Mark />
              {t(source.titleKey)}
              <span className="ssh-count">{servers.length}</span>
              <span className="ssh-tag">{t(source.tagKey)}</span>
              <span className="ssh-note">{t(source.noteKey)}</span>
            </div>
            {servers.map((e) => (
              <div key={e.id} className="ssh-srow" {...{ [`data-${source.id}`]: e.id }}>
                <span />
                <div className="ssh-name">
                  <source.Mark />
                  <span className="ssh-trunc ssh-ltr">{e.name}</span>
                  {e.status && <source.Status status={e.status} />}
                  {p.aiReady?.(e) && <AiMark />}
                </div>
                <span className="ssh-host ssh-c-host">{targetLabel({ user: 'root', host: e.host, port: 22 })}</span>
                {/* Last connected: EnvKit keeps none for a ready server (its state is the dot by the name). */}
                <span className="ssh-c-last text-text-secondary">—</span>
                <span className="ssh-auth ssh-c-auth">
                  <Icon name="lock" size={14} />
                  <span className="ssh-trunc">{t('ssh.auth.envkit')}</span>
                </span>
                <span className="ssh-act">
                  <Button size="sm" variant={p.busy === e.id ? 'primary' : 'ghost'} busy={p.busy === e.id} onClick={() => p.onConnectReady?.(e)}>
                    {t('ssh.connect')}
                  </Button>
                  <OverflowMenu
                    label={t('ssh.moreFor', { name: e.name })}
                    items={[
                      { id: 'cmd', label: t('ssh.copyCommand'), icon: 'terminal', onSelect: () => p.onCopyCommand(sshCommand({ user: 'root', host: e.host, port: 22 })) },
                      ...(p.actions ?? []).map((a) => ({ id: a.id, label: t(a.labelKey), icon: a.icon, onSelect: () => p.onAction?.(a, { host: e.host, port: 22 }) })),
                      ...(p.onToggleReadyAi
                        ? [
                            p.aiReady?.(e)
                              ? { id: 'ai-off', label: t(source.aiOffKey), icon: 'sparkles' as const, onSelect: () => p.onToggleReadyAi?.(e, false) }
                              : { id: 'ai-on', label: t('ssh.ai.allowServer'), icon: 'sparkles' as const, onSelect: () => p.onToggleReadyAi?.(e, true) },
                          ]
                        : []),
                      ...(p.onAiActivity ? [{ id: 'ai', label: t('ssh.ai.activity'), icon: 'sparkles' as const, onSelect: () => p.onAiActivity?.({ id: `${source.id}:${e.id}`, name: e.name }) }] : []),
                    ]}
                  />
                </span>
              </div>
            ))}
          </Fragment>
        );
      })}
      {p.groups.map((g) => {
        const target = p.reorder?.drag?.target;
        const onGroup = target?.kind === 'group' && target.group === g.group;
        return (
          <div key={g.group ?? '\0'} role="group" aria-label={g.group ?? t('ssh.ungrouped')}>
            {(g.group !== null || p.groups.length > 1 || ready.length > 0) && (
              <div className={cn('ssh-ghdr', onGroup && 'ssh-drop-on')} data-drop-group={p.reorder?.enabled ? (g.group ?? '') : undefined}>
                {g.group ?? t('ssh.ungrouped')}
                <span className="ssh-count">{g.sessions.length}</span>
              </div>
            )}
            {g.sessions.map((s) => (
              <Row
                key={s.id}
                s={s}
                now={p.now}
                busy={p.busy === s.id}
                p={p}
                drop={target?.kind === 'row' && target.id === s.id ? (target.after ? 'after' : 'before') : null}
                dragged={!!p.reorder?.drag?.ids.includes(s.id)}
              />
            ))}
          </div>
        );
      })}
      {empty && <p className="ssh-sftp-msg m-0 px-4 py-6">{t('ssh.noMatch')}</p>}
    </section>
  );
}
