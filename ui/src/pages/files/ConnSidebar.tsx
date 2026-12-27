/**
 * Files → the connections rail: the saved SSH sessions of Servers (grouped the same way, with
 * their environment chips and "via" jump hosts), the storage connections (FTP / FTPS) in their own
 * group, the recently opened ones and the bookmarked folders. "+" adds an SSH server (the Servers
 * session editor) or a storage connection. At the bottom, the "Show this computer" switch brings
 * the local pane back next to the server.
 */
import { useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { FilesConnView, StorageConn, StorageKind } from '@shared/files';
import type { SshEnvTag, SshSession } from '@shared/ssh';
import { Icon } from '@/components/Icon';
import { OverflowMenu, type OverflowMenuItem } from '@/components/ui/OverflowMenu';
import { Button, IconButton, Toggle } from '@/components/ui/primitives';
import { LOCAL, type Bookmark } from '@/lib/files';
import { groupSessions } from '@/lib/ssh';
import { envOf } from '@/lib/ssh-env';
import { cn } from '@/lib/utils';
import { EnvChip } from '../ssh/EnvTags';
import { ServiceLogo } from '@/components/ServiceLogo';
import { isLoopback, presetLogo } from './s3-presets';

export interface ConnSidebarProps {
  sessions: SshSession[];
  /** Saved FTP / FTPS connections. */
  storage: StorageConn[];
  envs: SshEnvTag[];
  conns: FilesConnView[];
  recent: string[];
  bookmarks: Bookmark[];
  /** The session id or storage conn id whose files are shown (null: none, or this computer only). */
  activeId: string | null;
  /** Sessions open as tabs. */
  openIds: ReadonlySet<string>;
  loaded: boolean;
  showLocal: boolean;
  onToggleLocal: (on: boolean) => void;
  onOpen: (sessionId: string, path?: string) => void;
  onOpenLocal: (path: string) => void;
  onRemoveBookmark: (b: Bookmark) => void;
  /** "+": an SSH server, or a storage connection of that kind. */
  onNew: (kind: 'ssh' | StorageKind) => void;
  onEditStorage: (c: StorageConn) => void;
  onDuplicateStorage: (c: StorageConn) => void;
  onDeleteStorage: (c: StorageConn) => void;
}

/** The storage kinds "+" offers. */
export const NEW_KINDS: ('ssh' | StorageKind)[] = ['ssh', 'ftp', 's3'];

/** user@host:port of a storage connection (the port only when it isn't the default); S3: host:port/bucket. */
export function storageSub(c: Pick<StorageConn, 'user' | 'host' | 'port' | 'kind' | 'tls'> & Partial<Pick<StorageConn, 'insecureHttp' | 'root'>>): string {
  const def = c.kind === 's3' ? (c.insecureHttp ? 80 : 443) : c.tls === 'implicit' ? 990 : 21;
  const where = `${c.host}${c.port && c.port !== def ? `:${c.port}` : ''}`;
  if (c.kind === 's3') return `${where}${c.root && c.root !== '/' ? `/${c.root.replace(/^\/+/, '')}` : ''}`;
  return `${c.user ? `${c.user}@` : ''}${where}`;
}

/** Nothing is encrypted: plain FTP, or S3 over plain HTTP to another computer. */
export function isPlain(c: Pick<StorageConn, 'kind' | 'tls' | 'host'> & Partial<Pick<StorageConn, 'insecureHttp'>>): boolean {
  return c.kind === 'ftp' ? c.tls === 'none' : !!c.insecureHttp && !isLoopback(c.host);
}

function StoreRow({ c, view, active, open, onOpen, items }: { c: StorageConn; view?: FilesConnView; active: boolean; open: boolean; onOpen: () => void; items: OverflowMenuItem[] }) {
  const { t } = useTranslation();
  const state = connStateKey(view);
  const logo = c.kind === 's3' ? presetLogo(c.preset) : null;
  return (
    <li className="fv-markrow" data-context-row>
      <button type="button" className={cn('fv-conn', active && 'on', open && 'open')} aria-current={active ? 'true' : undefined} onClick={onOpen} title={storageSub(c)}>
        <span className="fv-conn-ic" aria-hidden>
          {logo ? <ServiceLogo id={logo} size={16} /> : <Icon name={c.kind === 's3' ? 'box' : 'network'} size={15} />}
          {state && <span className={cn('fv-conn-dot', state)} />}
        </span>
        <span className="min-w-0 flex-1">
          <span className="ssh-trunc fv-conn-name block">{c.name}</span>
          <span className="flex min-w-0 items-center gap-1.5">
            <span className="ssh-trunc fv-conn-sub" dir="ltr">
              {storageSub(c)}
            </span>
            {isPlain(c) && <span className="fv-conn-plain">{t('files.store.plainChip')}</span>}
          </span>
        </span>
        {state && <span className="sr-only">{t(`files.side.state.${state}`)}</span>}
      </button>
      <OverflowMenu size="xs" className="fv-markx" label={t('files.store.actions', { name: c.name })} items={items} />
    </li>
  );
}

/** A connection's state as a word for its dot (the dot alone never carries it). */
export function connStateKey(view: FilesConnView | undefined): 'connected' | 'connecting' | 'failed' | null {
  const phase = view?.state.phase;
  if (phase === 'connected') return 'connected';
  if (phase === 'failed') return 'failed';
  if (phase === 'connecting' || phase === 'authenticating' || phase === 'hostKey') return 'connecting';
  return null;
}

function ConnRow({ s, env, jump, view, active, open, onOpen }: { s: SshSession; env: SshEnvTag | null; jump: string | null; view?: FilesConnView; active: boolean; open: boolean; onOpen: () => void }) {
  const { t } = useTranslation();
  const state = connStateKey(view);
  return (
    <li>
      <button type="button" className={cn('fv-conn', active && 'on', open && 'open')} aria-current={active ? 'true' : undefined} onClick={onOpen} title={`${s.user ? `${s.user}@` : ''}${s.host}${s.port && s.port !== 22 ? `:${s.port}` : ''}`}>
        <span className="fv-conn-ic" aria-hidden>
          <Icon name="server" size={15} />
          {state && <span className={cn('fv-conn-dot', state)} />}
        </span>
        <span className="min-w-0 flex-1">
          <span className="flex min-w-0 items-center gap-1.5">
            <span className="ssh-trunc fv-conn-name">{s.name}</span>
            {s.favorite && <Icon name="starFilled" size={11} className="shrink-0 text-warning" aria-label={t('ssh.favorite')} />}
          </span>
          <span className="flex min-w-0 items-center gap-1.5">
            <span className="ssh-trunc fv-conn-sub" dir="ltr">
              {s.user ? `${s.user}@` : ''}
              {s.host}
            </span>
            {jump && <span className="fv-conn-via">{t('ssh.jump.via', { name: jump })}</span>}
          </span>
        </span>
        {env && <EnvChip env={env} className="shrink-0" />}
        {state && <span className="sr-only">{t(`files.side.state.${state}`)}</span>}
      </button>
    </li>
  );
}

export function ConnSidebar(p: ConnSidebarProps) {
  const { t } = useTranslation();
  const [q, setQ] = useState('');
  const byId = useMemo(() => new Map(p.sessions.map((s) => [s.id, s])), [p.sessions]);
  const groups = useMemo(() => groupSessions(p.sessions, { kind: 'all' }, q, (s) => envOf(s, p.envs)?.name), [p.sessions, q, p.envs]);
  const recents = p.recent.map((id) => byId.get(id)).filter((s): s is SshSession => !!s).slice(0, 4);
  const storeByConn = useMemo(() => new Map(p.storage.map((c) => [c.conn, c])), [p.storage]);
  const marks = p.bookmarks.filter((b) => b.where === LOCAL || byId.has(b.where) || storeByConn.has(b.where));
  const ql = q.trim().toLowerCase();
  const stores = p.storage.filter((c) => !ql || `${c.name} ${c.host} ${c.user}`.toLowerCase().includes(ql));
  const addItems: OverflowMenuItem[] = NEW_KINDS.map((k) => ({ id: k, label: t(`files.store.add.${k}`), icon: k === 'ssh' ? 'server' : k === 's3' ? 'box' : 'network', onSelect: () => p.onNew(k) }));
  const storeItems = (c: StorageConn): OverflowMenuItem[] => [
    { id: 'edit', label: t('files.store.edit'), icon: 'edit', onSelect: () => p.onEditStorage(c) },
    { id: 'dup', label: t('files.store.duplicate'), icon: 'duplicate', onSelect: () => p.onDuplicateStorage(c) },
    { id: 'del', label: t('files.store.delete'), icon: 'trash', danger: true, onSelect: () => p.onDeleteStorage(c) },
  ];
  const viewOf = (id: string) => p.conns.find((c) => c.sessionId === id);
  const row = (s: SshSession, prefix: string) => (
    <ConnRow
      key={`${prefix}${s.id}`}
      s={s}
      env={envOf(s, p.envs)}
      jump={s.jumpId ? (byId.get(s.jumpId)?.name ?? '?') : null}
      view={viewOf(s.id)}
      active={p.activeId === s.id}
      open={p.openIds.has(s.id)}
      onOpen={() => p.onOpen(s.id)}
    />
  );
  const shown = groups.reduce((n, g) => n + g.sessions.length, 0) + stores.length;
  const none = p.sessions.length === 0 && p.storage.length === 0;
  return (
    <aside className="fv-side" aria-label={t('files.side.label')}>
      <div className="fv-side-head">
        <h2 className="fv-side-title">{t('files.side.title')}</h2>
        <OverflowMenu
          label={t('files.store.addMenu')}
          items={addItems}
          renderTrigger={(tp) => (
            <IconButton size="sm" label={t('files.store.addMenu')} className="fv-side-add" {...tp}>
              <Icon name="plus" size={16} />
            </IconButton>
          )}
        />
      </div>
      {!none && (
        <div className="fv-side-search">
          <Icon name="search" size={13} aria-hidden />
          <input type="search" dir="auto" value={q} placeholder={t('files.home.search')} aria-label={t('files.home.search')} spellCheck={false} onChange={(e) => setQ(e.target.value)} />
        </div>
      )}
      <div className="fv-side-scroll">
        {!p.loaded ? null : none ? (
          <div className="fv-side-empty">
            <p className="m-0">{t('files.side.none')}</p>
            <OverflowMenu
              label={t('files.store.addMenu')}
              items={addItems}
              renderTrigger={(tp) => (
                <Button size="sm" variant="primary" {...tp}>
                  <Icon name="plus" size={14} />
                  {t('files.store.addMenu')}
                </Button>
              )}
            />
          </div>
        ) : (
          <>
            {recents.length > 0 && !q && (
              <section className="fv-side-sec">
                <h3 className="fv-side-h">{t('files.home.recent')}</h3>
                <ul className="fv-side-list">{recents.map((s) => row(s, 'r:'))}</ul>
              </section>
            )}
            {groups.map((g) => (
              <section key={g.group ?? '\0'} className="fv-side-sec">
                <h3 className="fv-side-h">{g.group ?? (groups.length > 1 || recents.length > 0 ? t('ssh.ungrouped') : t('files.home.servers'))}</h3>
                <ul className="fv-side-list">{g.sessions.map((s) => row(s, ''))}</ul>
              </section>
            ))}
            {stores.length > 0 && (
              <section className="fv-side-sec">
                <h3 className="fv-side-h">{t('files.store.group')}</h3>
                <ul className="fv-side-list">
                  {stores.map((c) => (
                    <StoreRow key={c.conn} c={c} view={viewOf(c.conn)} active={p.activeId === c.conn} open={p.openIds.has(c.conn)} onOpen={() => p.onOpen(c.conn)} items={storeItems(c)} />
                  ))}
                </ul>
              </section>
            )}
            {q && shown === 0 && <p className="fv-side-note">{t('files.home.noMatch')}</p>}
          </>
        )}
        {marks.length > 0 && !q && (
          <section className="fv-side-sec">
            <h3 className="fv-side-h">{t('files.bookmarks')}</h3>
            <ul className="fv-side-list">
              {marks.map((b) => {
                const s = b.where === LOCAL ? null : byId.get(b.where);
                const st = storeByConn.get(b.where);
                const owner = s?.name ?? st?.name;
                return (
                  <li key={`${b.where}\n${b.path}`} className="fv-markrow">
                    <button type="button" className="fv-conn" onClick={() => (owner ? p.onOpen(b.where, b.path) : p.onOpenLocal(b.path))} title={b.path}>
                      <span className="fv-conn-ic" aria-hidden>
                        <Icon name={owner ? 'folder' : 'monitor'} size={15} />
                      </span>
                      <span className="min-w-0 flex-1">
                        <span className="ssh-trunc fv-conn-name fv-ltr block" dir="ltr">
                          {b.path.replace(/[\\/]+$/, '').split(/[\\/]/).pop() || b.path}
                        </span>
                        <span className="ssh-trunc fv-conn-sub plain block">{owner ?? t('files.thisComputer')}</span>
                      </span>
                    </button>
                    <IconButton size="xs" label={t('files.removeBookmark')} onClick={() => p.onRemoveBookmark(b)} className="fv-markx">
                      <Icon name="dismiss" size={12} />
                    </IconButton>
                  </li>
                );
              })}
            </ul>
          </section>
        )}
      </div>
      <div className="fv-side-foot">
        <Toggle size="sm" label={t('files.side.showLocal')} checked={p.showLocal} onChange={p.onToggleLocal} />
      </div>
    </aside>
  );
}
