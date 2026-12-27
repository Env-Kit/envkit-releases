/**
 * Servers → SSH: one strip tab (design S2): its panes (one terminal, or split: SplitLayout.tsx),
 * and for the focused pane the SFTP panel, the transfers drawer, the status bar and the command
 * snippet picker (Ctrl+Shift+P); each pane has its own server status row. The host-key question, a password or passphrase the server needs, and a
 * lost connection are asked or said over the terminal, never as a toast that goes away.
 */
import { lazy, Suspense, useCallback, useEffect, useRef, useState, useSyncExternalStore, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import type { SshEnvTag, SshLayoutGroup, SshStreamEvent, SshTabView, SshTransfer } from '@shared/ssh';
import { Icon } from '@/components/Icon';
import { useTween } from '@/lib/motion';
import { PasswordInput } from '@/components/ui/PasswordInput';
import { OverflowMenu, type OverflowMenuItem } from '@/components/ui/OverflowMenu';
import { Button, Checkbox, IconButton, Input, NewDot, Spinner } from '@/components/ui/primitives';
import { envkit } from '@/lib/envkit';
import { etaSeconds, formatSize, phaseTone, sshTabs, targetLabel, useSshTabs } from '@/lib/ssh';
import { finishedUploads } from '@/lib/sftp';
import { useToast } from '@/lib/toast';
import { useDocumentHidden } from '@/lib/use-document-hidden';
import { sourceOf } from '@/lib/server-sources';
import { useSeenFeature } from '@/lib/seen-feature';
import { onSnippetRequest, takeSnippetRequest } from '@/lib/ssh-snippets';
import { panes, split, type NodePath } from '@/lib/ssh-layout';
import { appModifier, isBroadcastKey, paneShortcutLabel, type PaneCommand } from '@/lib/terminal-keys';
import { layoutKey, sshBroadcast } from '@/lib/ssh-broadcast';
import { cn } from '@/lib/utils';
import { SftpPanel } from './SftpPanel';
import { EnvChip } from './EnvTags';
import { SnippetPicker } from './SnippetPicker';
import { ServerStats } from './ServerStats';
import { SplitLayout } from './SplitLayout';
import { BroadcastDialog } from './BroadcastDialog';
import type { TerminalHandle } from './TerminalPane';

const TerminalPane = lazy(() => import('./TerminalPane').then((m) => ({ default: m.TerminalPane })));
const FileEditor = lazy(() => import('./FileEditor'));

const errText = (e: unknown) => (e instanceof Error ? e.message : e && typeof e === 'object' && 'message' in e ? String((e as { message?: unknown }).message ?? '') : String(e));

interface OpenFile {
  path: string;
  edit: boolean;
  key: number;
}
/** The file each tab has open in the editor (it comes back when the tab is in front again). */
const openFiles = new Map<string, OpenFile>();

/** envkitd's automatic retries after a dropped connection (vfs/transfer.rs RETRIES). */
const XFER_RETRIES = 3;

const PANEL_KEY = 'envkit.ssh.sftpWidth';
const readWidth = () => {
  try {
    const n = Number(localStorage.getItem(PANEL_KEY));
    return Number.isFinite(n) && n >= 220 ? n : 320;
  } catch {
    return 320;
  }
};

/** The jump host a state is about (null: the server itself, or no jump host). */
function jumpHop(st: SshTabView['state']): { name: string; n: number; count: number } | null {
  if (typeof st.hop !== 'number' || !st.hopCount || st.hop >= st.hopCount - 1) return null;
  return { name: st.hopName ?? '', n: st.hop + 1, count: st.hopCount };
}

function HostKeyCard({ view }: { view: SshTabView }) {
  const { t } = useTranslation();
  const hk = view.state.hostKey;
  const [typed, setTyped] = useState('');
  const [busy, setBusy] = useState(false);
  if (!hk) return null;
  const answer = async (trust: boolean, replace = false) => {
    setBusy(true);
    try {
      await envkit.ssh?.answerHostKey(view.tab, trust, replace);
    } finally {
      setBusy(false);
    }
  };
  // On a jump chain the hop asked about has its own address.
  const jump = jumpHop(view.state);
  const confirmWord = view.state.host ?? view.host;
  const where = view.state.host ? `${view.state.host.includes(':') ? `[${view.state.host}]` : view.state.host}:${view.state.port ?? 22}` : targetLabel(view);
  return (
    <div className="ssh-overlay" role="dialog" aria-modal="true" aria-labelledby={`hk-${view.tab}`}>
      <div className={cn('ssh-card', hk.changed && 'danger')}>
        <div className="ssh-card-head">
          <span className="ssh-card-ic" aria-hidden>
            <Icon name={hk.changed ? 'levelWarning' : 'shield'} size={18} />
          </span>
          <h3 id={`hk-${view.tab}`}>{hk.changed ? t('ssh.hostKey.changedTitle') : t('ssh.hostKey.newTitle')}</h3>
        </div>
        {jump && <p className="text-sm text-text-muted">{t('ssh.jump.hostKeyLabel', jump)}</p>}
        <p>{hk.changed ? t('ssh.hostKey.changedBody', { host: where }) : t('ssh.hostKey.newBody', { host: where })}</p>
        <div className="ssh-fp">
          {hk.kind} {hk.fingerprint}
        </div>
        {hk.changed && (
          <>
            {hk.old?.map((o) => (
              <div key={o} className="ssh-fp opacity-70">
                {t('ssh.hostKey.was')} {o}
              </div>
            ))}
            {hk.removeHint && <p className="ssh-mono text-xs">{t('ssh.hostKey.removeHint', { cmd: hk.removeHint })}</p>}
            <label className="flex flex-col gap-1.5 text-sm">
              <span>{t('ssh.hostKey.typeHost', { host: confirmWord })}</span>
              <Input dir="ltr" value={typed} onChange={(e) => setTyped(e.target.value)} spellCheck={false} />
            </label>
          </>
        )}
        <div className="flex flex-wrap justify-end gap-2">
          <Button onClick={() => void answer(false)} disabled={busy}>
            {t('ssh.cancel')}
          </Button>
          {hk.changed ? (
            <Button variant="danger" busy={busy} disabled={typed.trim() !== confirmWord} onClick={() => void answer(true, true)}>
              {t('ssh.hostKey.replace')}
            </Button>
          ) : (
            <Button variant="primary" busy={busy} onClick={() => void answer(true)}>
              {t('ssh.hostKey.trust')}
            </Button>
          )}
        </div>
      </div>
    </div>
  );
}

/** A failed or closed tab: why, and Reconnect (asking for the password or passphrase when that was the reason). */
function DownCard({ view }: { view: SshTabView }) {
  const { t } = useTranslation();
  const [secret, setSecret] = useState('');
  const [save, setSave] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const code = view.state.code;
  const needs = code === 'needPassword' || code === 'badPassword' ? 'password' : code === 'needPassphrase' ? 'passphrase' : null;
  // A jump host's password: sent for its hop, saved under its own session.
  const jump = jumpHop(view.state);
  const hop = typeof view.state.hop === 'number' ? view.state.hop : undefined;
  const reconnect = async () => {
    setBusy(true);
    setError(null);
    try {
      await envkit.ssh?.reconnect(view.tab, needs ? { [needs]: secret, save: save && !!view.sessionId, ...(hop !== undefined ? { hop } : {}) } : undefined);
      sshTabs.patch(view.tab, { state: { phase: 'connecting' } });
    } catch (e) {
      setError(errText(e));
    } finally {
      setBusy(false);
    }
  };
  const failed = view.state.phase === 'failed';
  if (!needs) {
    return (
      <div className={cn('ssh-banner', failed && 'bad')} role="status">
        <span className={cn('ssh-cd', failed ? 'bad' : 'off')} aria-hidden />
        <span className="ssh-banner-text" title={view.state.reason || undefined}>
          {failed ? t('ssh.failedTitle') : t('ssh.closedTitle')} {view.state.reason ? `· ${view.state.reason}` : ''}
          {!failed && <span className="text-text-muted"> · {t('ssh.newShellNote')}</span>}
        </span>
        {error && <span className="text-danger">{error}</span>}
        <Button size="sm" variant="primary" busy={busy} onClick={() => void reconnect()}>
          {t('ssh.reconnect')}
        </Button>
      </div>
    );
  }
  return (
    <div className="ssh-overlay" role="dialog" aria-modal="true" aria-labelledby={`pw-${view.tab}`}>
      <form
        className="ssh-card"
        onSubmit={(e) => {
          e.preventDefault();
          void reconnect();
        }}
      >
        <div className="ssh-card-head">
          <span className="ssh-card-ic" aria-hidden>
            <Icon name="lock" size={18} />
          </span>
          <h3 id={`pw-${view.tab}`}>
            {jump ? (needs === 'password' ? t('ssh.jump.passwordFor', { name: jump.name }) : t('ssh.jump.passphraseFor', { name: jump.name })) : needs === 'password' ? t('ssh.passwordTitle', { host: targetLabel(view) }) : t('ssh.passphraseTitle')}
          </h3>
        </div>
        {code === 'badPassword' && <p className="text-danger">{view.state.reason}</p>}
        <PasswordInput autoFocus value={secret} onChange={(e) => setSecret(e.target.value)} autoComplete="off" aria-label={needs === 'password' ? t('ssh.field.password') : t('ssh.field.passphrase')} />
        {view.sessionId && (
          <label className="flex items-center gap-2 text-sm">
            <Checkbox checked={save} onChange={(e) => setSave(e.target.checked)} />
            {t('ssh.saveSecret')}
          </label>
        )}
        {error && <p className="text-danger">{error}</p>}
        <div className="flex flex-wrap justify-end gap-2">
          <Button type="submit" variant="primary" busy={busy} disabled={!secret}>
            {t('ssh.connect')}
          </Button>
        </div>
      </form>
    </div>
  );
}

/** A transfer's percentage counts up with its bar instead of jumping. */
function TweenPct({ value }: { value: number }) {
  return <>{useTween(value)}%</>;
}

/**
 * A transfer's mark: its direction while it runs; when it finishes a check that draws itself in
 * (success green), or a cross when it failed. CSS only, still under reduced motion.
 */
function XferMark({ state, direction }: { state: SshTransfer['state']; direction: SshTransfer['direction'] }) {
  if (state === 'done' || state === 'failed') {
    return (
      <svg className={cn('ssh-xfer-mark', state === 'done' ? 'ok' : 'bad')} width={16} height={16} viewBox="0 0 16 16" aria-hidden>
        <circle cx="8" cy="8" r="7" />
        {state === 'done' ? <path d="M4.8 8.3 7 10.4l4.2-4.6" pathLength={1} /> : <path d="M5.6 5.6l4.8 4.8M10.4 5.6l-4.8 4.8" pathLength={1} />}
      </svg>
    );
  }
  return <Icon name={direction === 'up' ? 'upload' : 'download'} size={16} className="text-text-muted" />;
}

function Transfers({ list, onChanged }: { list: SshTransfer[]; onChanged: () => void }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(true);
  const running = list.filter((x) => x.state === 'running').length;
  const waiting = list.filter((x) => x.state === 'queued').length;
  // Pause / Resume / Retry (new in the transfer queue v2).
  const controls = useSeenFeature('feat-ssh-transfer-controls');
  const act = (fn: ((id: string) => Promise<{ ok: boolean }>) | undefined, id: string) => {
    controls.markSeen();
    if (fn) void fn(id).then(onChanged);
  };
  const sftp = envkit.ssh?.sftp;
  return (
    <section className="ssh-drawer" aria-label={t('ssh.transfers')}>
      <div className="ssh-drawer-head">
        <span className="font-semibold">{t('ssh.transfers')}</span>
        <span className="text-xs text-text-muted">{list.length}</span>
        <span className="text-xs text-text-muted">{t('ssh.transfersSummary', { running, waiting })}</span>
        {!controls.seen && list.some((x) => x.state !== 'done' && x.state !== 'skipped') && <NewDot title={t('nav.newFeature')} />}
        <span className="grow" />
        <Button size="sm" onClick={() => void envkit.ssh?.sftp.clearTransfers().then(onChanged)}>
          {t('ssh.clearFinished')}
        </Button>
        <button type="button" className="ssh-star" aria-expanded={open} aria-label={t('ssh.transfers')} onClick={() => setOpen((v) => !v)}>
          <Icon name="chevronDown" size={16} className={cn('transition-transform', !open && 'rotate-180')} />
        </button>
      </div>
      {open && (
        <div className="ssh-drawer-body">
          {list.map((x) => {
            const pct = x.size > 0 ? Math.min(100, Math.round((x.done / x.size) * 100)) : x.state === 'done' ? 100 : 0;
            const eta = etaSeconds(x.size, x.done, x.speed);
            const from = x.direction === 'up' ? x.local : x.remote;
            const to = x.direction === 'up' ? x.remote : x.local;
            return (
              <div key={x.id} className={cn('ssh-xfer', x.state === 'done' && 'done', x.state === 'failed' && 'failed')}>
                <XferMark state={x.state} direction={x.direction} />
                <div className="min-w-0">
                  <div className="ssh-trunc ssh-mono ssh-ltr text-sm">{x.name}</div>
                  <div className="ssh-sub ssh-trunc">
                    {from} → {to}
                  </div>
                </div>
                <div>
                  <div className={cn('ssh-bar', x.state === 'done' && 'ok', x.state === 'failed' && 'bad')} role="progressbar" aria-valuemin={0} aria-valuemax={100} aria-valuenow={x.state === 'done' ? 100 : pct} aria-label={x.name}>
                    <i style={{ transform: `scaleX(${x.state === 'done' || x.state === 'failed' ? 1 : pct / 100})` }} />
                  </div>
                  <div className="mt-1 flex justify-between text-2xs text-text-muted tabular-nums">
                    <span>
                      {x.state === 'failed' ? (
                        <span className="text-danger" title={x.error ?? undefined}>
                          {x.errorCode === 'NETWORK' ? t('ssh.xfer.errNetwork') : x.error}
                        </span>
                      ) : x.state === 'running' && x.error ? (
                        x.errorCode === 'NETWORK' ? t('ssh.xfer.retrying', { n: x.attempts ?? 1, max: XFER_RETRIES }) : x.error
                      ) : x.state === 'queued' ? (
                        t('ssh.xfer.waiting')
                      ) : x.state === 'canceled' ? (
                        t('ssh.xfer.canceled')
                      ) : x.state === 'skipped' ? (
                        t('ssh.xfer.skipped')
                      ) : x.state === 'paused' ? (
                        `${t('ssh.xfer.paused')} · ${t('ssh.xfer.of', { done: formatSize(x.done), size: formatSize(x.size) })}`
                      ) : (
                        t('ssh.xfer.of', { done: formatSize(x.done), size: formatSize(x.size) })
                      )}
                    </span>
                    <span>
                      <TweenPct value={pct} />
                    </span>
                  </div>
                </div>
                <span className={cn('text-xs tabular-nums', x.state === 'done' ? 'ssh-xfer-ok' : x.state === 'failed' ? 'text-danger' : 'text-text-secondary')}>
                  {x.state === 'running' && x.speed > 0 ? t('ssh.xfer.speed', { speed: formatSize(x.speed), eta: eta ?? '—' }) : x.state === 'done' ? t('ssh.xfer.done') : x.state === 'failed' ? t('ssh.xfer.failed') : ''}
                </span>
                <span className="flex justify-end gap-1">
                  {(x.state === 'running' || x.state === 'queued') && sftp?.pause && (
                    <Button size="sm" onClick={() => act(sftp.pause, x.id)}>
                      {t('ssh.xfer.pause')}
                    </Button>
                  )}
                  {x.state === 'paused' && sftp?.resume && (
                    <Button size="sm" onClick={() => act(sftp.resume, x.id)}>
                      {t('ssh.xfer.resume')}
                    </Button>
                  )}
                  {(x.state === 'failed' || x.state === 'canceled') && sftp?.retry && (
                    <Button size="sm" onClick={() => act(sftp.retry, x.id)}>
                      {t('ssh.xfer.retry')}
                    </Button>
                  )}
                  {(x.state === 'running' || x.state === 'queued' || x.state === 'paused') && (
                    <Button size="sm" onClick={() => void envkit.ssh?.sftp.cancel(x.id).then(onChanged)}>
                      {t('ssh.cancel')}
                    </Button>
                  )}
                </span>
              </div>
            );
          })}
        </div>
      )}
    </section>
  );
}

function StatusBar({ view, latency, onSnippets, snippetsNew, env, broadcast }: { view: SshTabView; latency: number | null; onSnippets?: () => void; snippetsNew: boolean; env?: SshEnvTag | null; broadcast?: { count: number; stop: () => void } | null }) {
  const { t } = useTranslation();
  const mac = /Macintosh|Mac OS X/.test(navigator.userAgent);
  const tone = phaseTone(view.state.phase);
  const fp = view.hostKey?.fingerprint ?? view.state.hostKey?.fingerprint;
  const source = sourceOf(view)?.source;
  return (
    <footer className="ssh-status" aria-live="polite">
      <span className={cn('sbi', tone === 'ok' && 'ok', tone === 'bad' && 'bad')}>
        <span className={cn('ssh-cd', tone)} aria-hidden />
        {t(`ssh.phase.${view.state.phase}`)}
      </span>
      {env && <EnvChip env={env} className="sbi" />}
      <span className="sbi ssh-mono ssh-ltr">{targetLabel(view)}</span>
      {view.via && view.via.length > 0 && (
        <span className="sbi" title={t('ssh.jump.viaTitle', { chain: view.via.join(' → ') })}>
          {t('ssh.jump.via', { name: view.via.join(' → ') })}
        </span>
      )}
      {fp && (
        <span className="sbi" title={fp}>
          <Icon name="lock" size={13} />
          <span className="ssh-mono ssh-ltr">
            {(view.hostKey?.kind ?? '').replace(/^ssh-/, '')} {fp.length > 22 ? `${fp.slice(0, 16)}…${fp.slice(-3)}` : fp}
          </span>
        </span>
      )}
      <span className="sbi">
        {source && <source.Mark size={12} />}
        {source ? `${source.name} · ${t(`ssh.auth.${view.auth}`)}` : t(`ssh.auth.${view.auth}`)}
      </span>
      <span className="grow" />
      {broadcast && (
        <button type="button" className="sbi ssh-sb-btn ssh-bcast-sb" onClick={broadcast.stop} title={`${t('ssh.broadcast.stop')} (${paneShortcutLabel('broadcast', mac)})`}>
          <Icon name="keyboard" size={13} />
          {t('ssh.broadcast.status', { count: broadcast.count })}
        </button>
      )}
      {onSnippets && (
        <button type="button" className="sbi ssh-sb-btn" onClick={onSnippets} title={`${t('ssh.snippets.title')} (${mac ? '⌘⇧P' : 'Ctrl+Shift+P'})`}>
          <Icon name="code" size={13} />
          {t('ssh.snippets.title')}
          {snippetsNew && <NewDot title={t('nav.newFeature')} />}
        </button>
      )}
      {latency !== null && (
        <span className="sbi tabular-nums">
          <Icon name="pulse" size={13} />
          {t('ssh.ms', { ms: latency })}
        </span>
      )}
      <span className="sbi">UTF-8</span>
      {view.cols > 0 && <span className="sbi tabular-nums ssh-ltr">{`${view.cols}×${view.rows}`}</span>}
    </footer>
  );
}

/** A placeholder pane (the picker of a new, empty pane); never sent to envkitd. */
export const PICK = '~pick';

/** What a group view asks of the section (lib/ssh-layout-store changes, connecting, closing). */
export interface PaneControl {
  /** A pane was clicked or got the keyboard. */
  focus: (tab: string) => void;
  /** A split-pane shortcut typed in a pane. */
  command: (cmd: PaneCommand, from: string) => void;
  close: (tab: string) => void;
  /** The pane's ⋯ menu. */
  menu: (view: SshTabView) => OverflowMenuItem[];
  /** A divider let go: the group's split at `path` keeps `ratio`. */
  resize: (groupId: string, path: NodePath, ratio: number) => void;
  /** The picker of a new pane (or Open session here), drawn inside that pane. */
  picker: () => ReactNode;
  titleOf: (view: SshTabView) => string;
  envOf: (view: SshTabView) => SshEnvTag | null;
  /** A press on a pane's header: maybe a drag onto another pane or the strip (usePaneDrag.ts). */
  dragPane: (e: React.PointerEvent<HTMLElement>, view: SshTabView) => void;
}

/** Where a new pane's picker is: in the split it makes, or over the pane it replaces. */
export type PanePick = { groupId: string; mode: 'split'; at: string; dir: 'row' | 'col'; before: boolean } | { groupId: string; mode: 'replace'; at: string };

interface PaneProps {
  view: SshTabView;
  focused: boolean;
  /** More than one pane: a header, the focus ring. */
  multi: boolean;
  zoomed: { n: number; count: number } | null;
  replacing: boolean;
  /** The drag feature's NewDot (shown on the focused pane's header until the first drag). */
  dragNew: boolean;
  ctl: PaneControl;
  onEvent: (tab: string, ev: SshStreamEvent) => void;
  onReady: (tab: string, h: TerminalHandle | null) => void;
  onSnippets: () => void;
  /** Broadcast input: this pane receives (and how many connected panes do), or null. */
  broadcast: { count: number } | null;
  /** The pane menu's broadcast item. */
  broadcastItem: OverflowMenuItem | null;
  onBroadcast: () => void;
  stopBroadcast: () => void;
}

/** One pane of a group: its header (split groups only), its terminal and what the connection asks, and its server status row. */
function Pane({ view, focused, multi, zoomed, replacing, dragNew, ctl, onEvent, onReady, onSnippets, broadcast, broadcastItem, onBroadcast, stopBroadcast }: PaneProps) {
  const { t } = useTranslation();
  const tab = view.tab;
  const phase = view.state.phase;
  const connected = phase === 'connected';
  const title = ctl.titleOf(view);
  const env = ctl.envOf(view);
  const mac = isMac();
  const zoomLabel = zoomed ? t('ssh.split.unzoom') : t('ssh.split.zoom');
  const menu = ctl.menu(view);
  // Broadcast goes before the last item (Close pane).
  const items = broadcastItem ? [...menu.slice(0, -1), broadcastItem, ...menu.slice(-1)] : menu;
  return (
    <section
      className={cn('ssh-pane', multi && 'is-multi', focused && 'is-focused', broadcast && 'is-broadcast')}
      aria-label={multi ? t('ssh.split.paneLabel', { name: title }) : undefined}
      onPointerDownCapture={() => !focused && ctl.focus(tab)}
    >
      {multi && (
        <header className="ssh-pane-head" onPointerDown={(e) => ctl.dragPane(e, view)} title={t('ssh.drop.hint')}>
          <span className={cn('ssh-cd', phaseTone(phase))} aria-hidden />
          <span className="ssh-pane-title ssh-ltr" title={targetLabel(view)}>
            {title}
          </span>
          {dragNew && focused && <NewDot title={t('nav.newFeature')} />}
          {env && <EnvChip env={env} className="ssh-pane-env" />}
          {broadcast && (
            <button
              type="button"
              className={cn('ssh-bcast-chip', !connected && 'is-paused')}
              onPointerDown={(e) => e.stopPropagation()}
              onClick={stopBroadcast}
              title={`${connected ? t('ssh.broadcast.chipTitle', { count: broadcast.count }) : t('ssh.broadcast.chipPaused')} ${t('ssh.broadcast.clickToStop')}`}
            >
              <Icon name="keyboard" size={11} aria-hidden />
              {t('ssh.broadcast.chip')}
            </button>
          )}
          {zoomed && <span className="ssh-pane-badge">{t('ssh.split.paneOf', zoomed)}</span>}
          <span className="grow" />
          <IconButton size="xs" className="ssh-pane-zoom" label={`${zoomLabel} (${paneShortcutLabel('zoom', mac)})`} onClick={() => ctl.command({ kind: 'zoom' }, tab)}>
            <Icon name={zoomed ? 'paneUnzoom' : 'paneZoom'} size={12} />
          </IconButton>
          <OverflowMenu size="xs" label={t('ssh.split.paneMenu', { name: title })} items={items} onOpen={() => ctl.focus(tab)} />
          <IconButton size="xs" label={`${t('ssh.split.closePane')} (${paneShortcutLabel('close', mac)})`} onClick={() => ctl.close(tab)}>
            <Icon name="dismiss" size={12} />
          </IconButton>
        </header>
      )}
      <div className="ssh-pane-body">
        <Suspense
          fallback={
            <div className="grid h-full place-items-center">
              <Spinner label={t('ssh.loadingTerminal')} />
            </div>
          }
        >
          <TerminalPane
            tab={tab}
            focused={focused && !replacing}
            onFocus={() => ctl.focus(tab)}
            onPane={(cmd) => ctl.command(cmd, tab)}
            onEvent={(ev) => onEvent(tab, ev)}
            onReady={(h) => onReady(tab, h)}
            onSnippets={onSnippets}
            onBroadcast={onBroadcast}
            broadcasting={broadcast ? broadcast.count : 0}
          />
        </Suspense>
        {(phase === 'connecting' || phase === 'authenticating') && (
          <div className="ssh-banner" role="status">
            <Spinner />
            <span>{view.state.hopCount && typeof view.state.hop === 'number' ? t('ssh.jump.hopStep', { name: view.state.hopName ?? '', n: view.state.hop + 1, count: view.state.hopCount }) : phase === 'connecting' ? t('ssh.connecting', { host: targetLabel(view) }) : t('ssh.authenticating')}</span>
          </div>
        )}
        {phase === 'hostKey' && <HostKeyCard key={view.state.hostKey?.fingerprint} view={view} />}
        {(phase === 'failed' || phase === 'closed') && <DownCard key={`${phase}-${view.state.code ?? ''}-${view.state.reason ?? ''}`} view={view} />}
        {replacing && <div className="ssh-overlay ssh-pick-over">{ctl.picker()}</div>}
      </div>
      <ServerStats tab={tab} connected={connected} />
    </section>
  );
}

const isMac = () => /Macintosh|Mac OS X/.test(navigator.userAgent);

/**
 * One strip tab: a group of panes (one, or split), and around them the focused pane's files panel,
 * editor, transfers and status bar. Each pane keeps its terminal (keyed by tab) when the focus,
 * the split or the zoom changes; the focused pane's panel follows 150 ms after the focus settles.
 */
export function TabView({ group, views, pick, ctl, dragNew = false }: { group: SshLayoutGroup; views: Record<string, SshTabView>; pick: PanePick | null; ctl: PaneControl; dragNew?: boolean }) {
  const { t } = useTranslation();
  const hidden = useDocumentHidden();
  const [width, setWidth] = useState(readWidth);
  const rtl = useRtl();
  const view = views[group.focus] ?? Object.values(views)[0];
  const tab = view.tab;
  const panel = !useSshTabs().noPanel[tab];
  // The files panel waits for the focus to settle (arrow keys through panes don't reload it each time).
  const [panelTab, setPanelTab] = useState(tab);
  useEffect(() => {
    if (panelTab === tab) return;
    const id = window.setTimeout(() => setPanelTab(tab), 150);
    return () => window.clearTimeout(id);
  }, [tab, panelTab]);
  const panelView = views[panelTab] ?? view;
  const toast = useToast();
  // The file open in the editor (over the panes), and a bump to refresh the files panel after a save.
  const [editing, setEditingState] = useState<OpenFile | null>(() => openFiles.get(tab) ?? null);
  const setEditing = (f: OpenFile | null | ((cur: OpenFile | null) => OpenFile | null)) =>
    setEditingState((cur) => {
      const next = typeof f === 'function' ? f(cur) : f;
      if (next) openFiles.set(tab, next);
      else openFiles.delete(tab);
      return next;
    });
  const [filesTick, setFilesTick] = useState(0);
  const [transfers, setTransfers] = useState<SshTransfer[]>([]);
  // Uploads that finished since the panel last looked: the files panel reloads where they landed.
  const xferStates = useRef(new Map<string, string>());
  const landedBuf = useRef<string[]>([]);
  const landedTimer = useRef<number | undefined>(undefined);
  const [landed, setLanded] = useState<{ seq: number; paths: string[] } | null>(null);
  const noteTransfers = useCallback((list: readonly SshTransfer[], seed = false) => {
    const done = seed ? [] : finishedUploads(xferStates.current, list);
    for (const x of list) xferStates.current.set(x.id, x.state);
    if (!done.length) return;
    landedBuf.current.push(...done);
    // A burst (a folder of files) lands as one reload.
    window.clearTimeout(landedTimer.current);
    landedTimer.current = window.setTimeout(() => {
      const paths = landedBuf.current.splice(0);
      setLanded((cur) => ({ seq: (cur?.seq ?? 0) + 1, paths }));
    }, 250);
  }, []);
  useEffect(() => () => window.clearTimeout(landedTimer.current), []);
  const [latency, setLatency] = useState<number | null>(null);
  const terms = useRef(new Map<string, TerminalHandle>());
  const focusedTerm = () => terms.current.get(tab) ?? null;
  const api = envkit.ssh;
  const connected = view.state.phase === 'connected';

  // Another pane in front: its own editor file, transfers and round trip.
  const seeded = useRef(false);
  const lastTab = useRef(tab);
  useEffect(() => {
    if (lastTab.current === tab) return;
    lastTab.current = tab;
    setEditingState(openFiles.get(tab) ?? null);
    xferStates.current = new Map();
    seeded.current = false;
    setTransfers([]);
    setLanded(null);
    setLatency(null);
  }, [tab]);

  // Command snippets (an envkitd that has the ops): Ctrl+Shift+P, the status bar, the tab menu.
  const snippetsOn = !!api?.snippets && !!api.caps?.().snippets;
  const snippetsFeature = useSeenFeature('feat-ssh-snippets');
  const [picker, setPicker] = useState(false);
  const markSnippetsSeen = snippetsFeature.markSeen;
  const openPicker = useCallback(() => {
    if (!snippetsOn) return;
    markSnippetsSeen();
    setPicker(true);
  }, [snippetsOn, markSnippetsSeen]);
  useEffect(() => {
    setPicker(false);
    if (takeSnippetRequest(tab)) openPicker();
    return onSnippetRequest((x) => x === tab && takeSnippetRequest(tab) && openPicker());
  }, [tab, openPicker]);
  const closePicker = () => {
    setPicker(false);
    focusedTerm()?.focus();
  };

  // Broadcast input (lib/ssh-broadcast.ts): this tab's receiving panes, the pane picker, the NewDot.
  useSyncExternalStore(sshBroadcast.subscribe, sshBroadcast.version);
  const groupId = group.id;
  const bcastTargets = sshBroadcast.targets(groupId);
  const bcastFeature = useSeenFeature('feat-ssh-broadcast');
  const [bcastAsk, setBcastAsk] = useState(false);
  const realPanes = panes(group.tree);
  const canBroadcast = realPanes.length > 1;
  const markBcastSeen = bcastFeature.markSeen;
  const stopBroadcast = useCallback(() => {
    if (sshBroadcast.stop(groupId)) toast.info(t('ssh.broadcast.stopped'));
  }, [groupId, toast, t]);
  const toggleBroadcast = useCallback(() => {
    if (sshBroadcast.targets(groupId)) stopBroadcast();
    else if (canBroadcast) {
      markBcastSeen();
      setBcastAsk(true);
    }
  }, [groupId, canBroadcast, stopBroadcast, markBcastSeen]);
  const toggleRef = useRef(toggleBroadcast);
  toggleRef.current = toggleBroadcast;
  // Off by itself: when the panes change (split, close, swap in, zoom, a new pane's picker), and
  // when this tab leaves the front or the window (another tab, torn off, closed).
  const splitPickOpen = !!(pick && pick.groupId === group.id);
  const bcastKey = `${layoutKey(realPanes, group.zoom ?? null)}${splitPickOpen ? '+pick' : ''}`;
  const bcastKeyRef = useRef(bcastKey);
  useEffect(() => {
    if (bcastKeyRef.current === bcastKey) return;
    bcastKeyRef.current = bcastKey;
    if (sshBroadcast.stop(groupId)) toast.info(t('ssh.broadcast.stoppedLayout'));
    setBcastAsk(false);
  }, [bcastKey, groupId, toast, t]);
  useEffect(
    () => () => {
      if (sshBroadcast.stop(groupId)) toast.info(t('ssh.broadcast.stopped'));
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [groupId],
  );
  const bcastConnected = bcastTargets ? bcastTargets.filter((x) => views[x]?.state.phase === 'connected').length : 0;
  const bcastItem = (x: SshTabView): OverflowMenuItem | null =>
    canBroadcast
      ? {
          id: 'broadcast',
          label: bcastTargets ? t('ssh.broadcast.stop') : t('ssh.broadcast.menu'),
          icon: 'keyboard',
          title: paneShortcutLabel('broadcast', isMac()),
          newDot: !bcastFeature.seen && !bcastTargets ? t('nav.newFeature') : undefined,
          onSelect: () => {
            ctl.focus(x.tab);
            toggleBroadcast();
          },
        }
      : null;
  const sendSnippet = (text: string, run: boolean) => {
    const term = focusedTerm();
    term?.paste(text);
    if (run) term?.send('\r');
    closePicker();
  };

  const loadTransfers = useCallback(() => {
    void api?.sftp
      .transfers()
      .then((l) => {
        const mine = l.filter((x) => x.tab === tab);
        // The first load only learns the states (what finished before is not news).
        noteTransfers(mine, xferStates.current.size === 0 && !seeded.current);
        seeded.current = true;
        setTransfers(mine);
      })
      .catch(() => {});
  }, [api, tab, noteTransfers]);
  useEffect(loadTransfers, [loadTransfers]);

  const focusRef = useRef(tab);
  focusRef.current = tab;
  const onEvent = useCallback(
    (from: string, ev: SshStreamEvent) => {
      if (ev.type === 'tab') sshTabs.upsert(ev.tab);
      else if (ev.type === 'state') sshTabs.patch(from, { state: ev.state, ...(ev.state.hostKey && ev.state.phase === 'connected' ? { hostKey: ev.state.hostKey } : {}) });
      else if (ev.type === 'cwd') sshTabs.patch(from, { cwd: ev.path });
      else if (ev.type === 'transfer' && from === focusRef.current) {
        noteTransfers([ev.transfer]);
        setTransfers((l) => (l.some((x) => x.id === ev.transfer.id) ? l.map((x) => (x.id === ev.transfer.id ? ev.transfer : x)) : [...l, ev.transfer]));
      }
    },
    [noteTransfers],
  );
  const onReady = useCallback((from: string, h: TerminalHandle | null) => {
    if (h) terms.current.set(from, h);
    else terms.current.delete(from);
  }, []);

  // The status bar's round-trip time: every 15 s while the window shows the focused pane.
  useEffect(() => {
    if (!connected || hidden || !api) return;
    let alive = true;
    const ping = () =>
      void api
        .ping(tab)
        .then((r) => alive && setLatency(r.ms))
        .catch(() => {});
    ping();
    const id = window.setInterval(ping, 15_000);
    return () => {
      alive = false;
      window.clearInterval(id);
    };
  }, [connected, hidden, api, tab]);

  // Ctrl+B (Cmd+B on a Mac): the file panel.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (appModifier(e, isMac()) && !e.shiftKey && e.key.toLowerCase() === 'b') {
        e.preventDefault();
        sshTabs.togglePanel(tab);
      } else if (appModifier(e, isMac()) && e.shiftKey && !e.altKey && e.key.toLowerCase() === 'p') {
        // Ctrl+Shift+P outside the terminal (the files panel): the snippet picker too.
        e.preventDefault();
        openPicker();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [tab, openPicker]);

  // Ctrl+Shift+B / Cmd+Shift+B outside the terminal (the terminal sends it through onBroadcast).
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!isBroadcastKey(e, isMac())) return;
      e.preventDefault();
      toggleRef.current();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);

  const downloadPath = async (path: string) => {
    try {
      const r = await api?.sftp.download(tab, path, path.slice(path.lastIndexOf('/') + 1));
      if (r) loadTransfers();
    } catch (e) {
      toast.error(errText(e), { reported: false });
    }
  };

  const startDrag = (e: React.PointerEvent) => {
    const startX = e.clientX;
    const start = width;
    const el = e.currentTarget as HTMLElement;
    el.classList.add('drag');
    const move = (m: PointerEvent) => setWidth(Math.max(220, Math.min(720, start + (rtl ? startX - m.clientX : m.clientX - startX))));
    const up = () => {
      el.classList.remove('drag');
      window.removeEventListener('pointermove', move);
      window.removeEventListener('pointerup', up);
      setWidth((w) => {
        try {
          localStorage.setItem(PANEL_KEY, String(w));
        } catch {
          /* per-viewer convenience only */
        }
        return w;
      });
    };
    window.addEventListener('pointermove', move);
    window.addEventListener('pointerup', up);
  };

  // The tree drawn: with the new pane's picker in place while one is open here.
  const splitPick = pick && pick.groupId === group.id && pick.mode === 'split' ? pick : null;
  const replacePick = pick && pick.groupId === group.id && pick.mode === 'replace' ? pick.at : null;
  const tree = (splitPick && split(group.tree, splitPick.at, splitPick.dir, PICK, splitPick.before)) || group.tree;
  const count = panes(tree).length;
  const multi = count > 1;
  const zoom = group.zoom && !splitPick ? group.zoom : null;
  const zoomInfo = zoom ? { n: panes(tree).indexOf(zoom) + 1, count } : null;
  const onResize = useCallback((path: NodePath, ratio: number) => ctl.resize(groupId, path, ratio), [ctl, groupId]);
  const renderPane = (id: string) => {
    if (id === PICK) {
      return (
        <section className="ssh-pane is-multi is-focused is-pick" aria-label={t('ssh.pane.pickTitle')}>
          <div className="ssh-pane-body">{ctl.picker()}</div>
        </section>
      );
    }
    const v = views[id];
    if (!v) return null;
    return (
      <Pane
        view={v}
        focused={id === tab && !splitPick}
        multi={multi}
        zoomed={zoom === id ? zoomInfo : null}
        replacing={replacePick === id}
        dragNew={dragNew}
        ctl={ctl}
        onEvent={onEvent}
        onReady={onReady}
        onSnippets={openPicker}
        broadcast={bcastTargets?.includes(id) ? { count: bcastConnected } : null}
        broadcastItem={bcastItem(v)}
        onBroadcast={toggleBroadcast}
        stopBroadcast={stopBroadcast}
      />
    );
  };

  return (
    <div className="ssh-tab">
      <div className="ssh-split" style={{ gridTemplateColumns: panel ? `${width}px 0 minmax(0, 1fr)` : 'minmax(0, 1fr)' }}>
        {panel && (
          <>
            <SftpPanel
              key={panelTab}
              tab={panelTab}
              cwd={panelView.cwd}
              connected={panelView.state.phase === 'connected'}
              defaultFollow={panelView.follow}
              refreshTick={filesTick}
              landed={panelTab === tab ? landed : null}
              openPath={editing?.path ?? null}
              onTransfer={loadTransfers}
              onOpenTerminalHere={(p) => void api?.cd(panelTab, p).then(() => terms.current.get(panelTab)?.focus())}
              onOpenFile={(path, edit) => setEditing((cur) => (cur && cur.path === path ? { ...cur, edit: cur.edit || edit } : { path, edit, key: Date.now() }))}
              onOpenInFiles={envkit.files && panelView.sessionId && !window.location.pathname.endsWith('ssh.html') ? (p) => (window.location.hash = `#/files?ssh=${encodeURIComponent(panelView.sessionId ?? '')}&path=${encodeURIComponent(p)}`) : undefined}
            />
            <div className="ssh-splitter" role="separator" aria-orientation="vertical" aria-label={t('ssh.resizePanel')} onPointerDown={startDrag} />
          </>
        )}
        <div className="ssh-termwrap">
          <SplitLayout tree={tree} zoom={zoom} rtl={rtl} renderPane={renderPane} onResize={onResize} />
          {editing && connected && (
            <Suspense
              fallback={
                <div className="ssh-editor grid place-items-center">
                  <Spinner label={t('ssh.editor.opening')} />
                </div>
              }
            >
              <FileEditor
                key={`${tab}-${editing.key}`}
                tab={tab}
                path={editing.path}
                edit={editing.edit}
                onClose={() => {
                  setEditing(null);
                  focusedTerm()?.focus();
                }}
                onDownload={() => void downloadPath(editing.path)}
                onSaved={() => setFilesTick((n) => n + 1)}
              />
            </Suspense>
          )}
          {picker && <SnippetPicker view={view} env={ctl.envOf(view)} connected={connected} onSend={sendSnippet} onClose={closePicker} />}
        </div>
      </div>
      {transfers.length > 0 ? <Transfers list={transfers} onChanged={loadTransfers} /> : <div />}
      <StatusBar view={view} latency={connected ? latency : null} onSnippets={snippetsOn ? openPicker : undefined} snippetsNew={!snippetsFeature.seen} env={ctl.envOf(view)} broadcast={bcastTargets ? { count: bcastConnected, stop: stopBroadcast } : null} />
      {bcastAsk && (
        <BroadcastDialog
          rows={realPanes.filter((x) => views[x]).map((x) => ({ view: views[x], title: ctl.titleOf(views[x]), env: ctl.envOf(views[x]) }))}
          current={bcastTargets}
          onClose={() => {
            setBcastAsk(false);
            focusedTerm()?.focus();
          }}
          onStart={(targets) => {
            setBcastAsk(false);
            sshBroadcast.start(groupId, targets);
            focusedTerm()?.focus();
          }}
        />
      )}
    </div>
  );
}

/** Whether the window reads right to left (Arabic, Persian). */
function useRtl(): boolean {
  const [rtl, setRtl] = useState(() => document.documentElement.dir === 'rtl');
  useEffect(() => {
    const mo = new MutationObserver(() => setRtl(document.documentElement.dir === 'rtl'));
    mo.observe(document.documentElement, { attributes: true, attributeFilter: ['dir'] });
    return () => mo.disconnect();
  }, []);
  return rtl;
}
