/**
 * Servers → a session's ⋯ → Port forwarding: its saved tunnels (ssh -L / -R / -D) with Start and
 * Stop, what each one does now (listening, connections, why it failed), and the form to add or
 * edit one. The tunnels run on a connection of their own (envkit-core ssh/tunnels.rs), so its
 * sign-in questions (host key, password) are asked here, not in a terminal tab.
 */
import { useCallback, useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { SshSession, SshTabState, SshTunnel, SshTunnelInput, SshTunnelKind, SshTunnelRun } from '@shared/ssh';
import { Modal } from '@/components/ui/Modal';
import { OverflowMenu } from '@/components/ui/OverflowMenu';
import { PasswordInput } from '@/components/ui/PasswordInput';
import { Badge, Button, Callout, Checkbox, Empty, Field, Input, SegmentedControl, StatusPill, type StatusState } from '@/components/ui/primitives';
import { envkit } from '@/lib/envkit';
import { useToast } from '@/lib/toast';

const errText = (e: unknown) => (e instanceof Error ? e.message : e && typeof e === 'object' && 'message' in e ? String((e as { message?: unknown }).message ?? '') : String(e));

const LOOPBACK = '127.0.0.1';
const EVERYWHERE = '0.0.0.0';

/** `localhost`, 127.x and ::1 (the same test as tunnels.rs `is_loopback`). */
export function isLoopback(host: string | undefined): boolean {
  const h = (host ?? '').trim().replace(/^\[|\]$/g, '').toLowerCase();
  return h === '' || h === 'localhost' || h === '::1' || /^127\.\d{1,3}\.\d{1,3}\.\d{1,3}$/.test(h);
}

const hostPort = (h: string, p: number | undefined) => `${h.includes(':') ? `[${h}]` : h}:${p ?? ''}`;

/** What a tunnel does, in one line. */
export function routeText(t: (k: string, o?: Record<string, unknown>) => string, x: SshTunnel): string {
  const bind = hostPort(x.bindHost, x.bindPort);
  const target = hostPort(x.targetHost ?? LOOPBACK, x.targetPort);
  if (x.kind === 'dynamic') return t('ssh.tunnels.route.dynamic', { bind });
  if (x.kind === 'remote') return t('ssh.tunnels.route.remote', { bind, target });
  return t('ssh.tunnels.route.local', { bind, target });
}

/**
 * A tunnel's {@link routeText} in the window's own direction, each address isolated left-to-right. The whole
 * sentence used to sit in a left-to-right box and be cut there: in Arabic its words came out in
 * the wrong order and the cut hid the wrong end. It wraps instead of being cut.
 */
export function Route({ x, text }: { x: SshTunnel; text: string }) {
  const addresses = [hostPort(x.bindHost, x.bindPort), hostPort(x.targetHost ?? LOOPBACK, x.targetPort)];
  const escaped = addresses.map((a) => a.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'));
  return (
    <div className="text-sm text-text-secondary [overflow-wrap:anywhere]">
      {text
        .split(new RegExp(`(${escaped.join('|')})`))
        .map((part, i) => (i % 2 ? <bdi key={i} dir="ltr">{part}</bdi> : part))}
    </div>
  );
}

function runState(run: SshTunnelRun | undefined): StatusState {
  if (!run) return 'stopped';
  if (run.phase === 'listening') return 'running';
  if (run.phase === 'failed') return 'error';
  return 'starting';
}

function runLabel(t: (k: string, o?: Record<string, unknown>) => string, run: SshTunnelRun | undefined): string {
  if (!run) return t('ssh.tunnels.status.stopped');
  if (run.phase === 'listening') return run.clients > 0 ? t('ssh.tunnels.status.clients', { count: run.clients }) : t('ssh.tunnels.status.listening');
  if (run.phase === 'failed') return t('ssh.tunnels.status.failed');
  if (run.phase === 'waiting') return t('ssh.tunnels.status.signingIn');
  return t('ssh.tunnels.status.starting');
}

const blank = (kind: SshTunnelKind): SshTunnelInput & { bindHost: string; targetHost: string } => ({ kind, name: '', bindHost: LOOPBACK, bindPort: 0, targetHost: LOOPBACK, targetPort: 0 });

function TunnelForm({ sessionId, editing, onDone }: { sessionId: string; editing: SshTunnel | null; onDone: (saved: boolean) => void }) {
  const { t } = useTranslation();
  const [v, setV] = useState(() => (editing ? { ...editing, name: editing.name ?? '', targetHost: editing.targetHost ?? LOOPBACK } : blank('local')));
  const [bindPort, setBindPort] = useState(editing ? String(editing.bindPort) : '');
  const [targetPort, setTargetPort] = useState(editing?.targetPort ? String(editing.targetPort) : '');
  const [understood, setUnderstood] = useState(editing ? !isLoopback(editing.bindHost) : false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const open = !isLoopback(v.bindHost);
  const remote = v.kind === 'remote';
  const save = async () => {
    setBusy(true);
    setError(null);
    try {
      // envkitd refuses a non-loopback address without allowNonLoopback: sent only once the
      // warning above was ticked.
      await envkit.ssh?.saveTunnel?.(sessionId, { ...v, id: editing?.id, bindPort: Number(bindPort), targetPort: Number(targetPort) || undefined }, { allowNonLoopback: open && understood });
      onDone(true);
    } catch (e) {
      setError(errText(e));
    } finally {
      setBusy(false);
    }
  };
  const scopeOptions = [
    { value: 'loopback' as const, label: remote ? t('ssh.tunnels.bind.serverOnly') : t('ssh.tunnels.bind.thisComputer') },
    { value: 'everywhere' as const, label: t('ssh.tunnels.bind.everyNetwork') },
  ];
  return (
    <form
      className="flex flex-col gap-3 rounded-lg border border-border bg-surface/40 p-3"
      onSubmit={(e) => {
        e.preventDefault();
        void save();
      }}
    >
      <Field label={t('ssh.tunnels.field.kind')} group>
        <SegmentedControl
          aria-label={t('ssh.tunnels.field.kind')}
          value={v.kind}
          onChange={(kind) => setV((x) => ({ ...x, kind }))}
          options={(['local', 'remote', 'dynamic'] as SshTunnelKind[]).map((k) => ({ value: k, label: t(`ssh.tunnels.kind.${k}`) }))}
        />
      </Field>
      <p className="m-0 text-sm text-text-secondary">{t(`ssh.tunnels.explain.${v.kind}`)}</p>
      <Field label={t('ssh.tunnels.field.name')}>
        <Input value={v.name ?? ''} maxLength={60} placeholder={t('ssh.tunnels.namePlaceholder')} onChange={(e) => setV((x) => ({ ...x, name: e.target.value }))} />
      </Field>
      <Field label={remote ? t('ssh.tunnels.field.listenServer') : t('ssh.tunnels.field.listenHere')} group>
        <SegmentedControl
          aria-label={remote ? t('ssh.tunnels.field.listenServer') : t('ssh.tunnels.field.listenHere')}
          value={open ? 'everywhere' : 'loopback'}
          onChange={(scope) => {
            setUnderstood(false);
            setV((x) => ({ ...x, bindHost: scope === 'everywhere' ? (isLoopback(editing?.bindHost) || !editing ? EVERYWHERE : editing.bindHost) : LOOPBACK }));
          }}
          options={scopeOptions}
        />
      </Field>
      {open && (
        <Callout tone="warning">
          <p className="m-0">{remote ? t('ssh.tunnels.bind.openWarningRemote') : t('ssh.tunnels.bind.openWarning')}</p>
          <label className="mt-2 flex items-center gap-2 text-sm">
            <Checkbox checked={understood} onChange={(e) => setUnderstood(e.target.checked)} />
            {t('ssh.tunnels.bind.understand')}
          </label>
        </Callout>
      )}
      <Field label={remote ? t('ssh.tunnels.field.serverPort') : t('ssh.tunnels.field.localPort')}>
        <Input inputMode="numeric" value={bindPort} placeholder={v.kind === 'dynamic' ? '1080' : '8080'} onChange={(e) => setBindPort(e.target.value.replace(/\D/g, '').slice(0, 5))} />
      </Field>
      {v.kind !== 'dynamic' && (
        <div className="grid grid-cols-[1fr_8rem] gap-2">
          <Field label={remote ? t('ssh.tunnels.field.targetHere') : t('ssh.tunnels.field.targetServer')}>
            <Input value={v.targetHost} className="ssh-ltr" onChange={(e) => setV((x) => ({ ...x, targetHost: e.target.value }))} />
          </Field>
          <Field label={t('ssh.tunnels.field.targetPort')}>
            <Input inputMode="numeric" value={targetPort} placeholder="5432" onChange={(e) => setTargetPort(e.target.value.replace(/\D/g, '').slice(0, 5))} />
          </Field>
        </div>
      )}
      {error && (
        <p className="m-0 text-sm text-danger" role="alert">
          {error}
        </p>
      )}
      <div className="flex flex-wrap justify-end gap-2">
        <Button type="button" onClick={() => onDone(false)} disabled={busy}>
          {t('common.cancel')}
        </Button>
        <Button type="submit" variant="primary" busy={busy} disabled={!bindPort || (v.kind !== 'dynamic' && !targetPort) || (open && !understood)}>
          {editing ? t('ssh.tunnels.save') : t('ssh.tunnels.add')}
        </Button>
      </div>
    </form>
  );
}

/** The tunnel connection's sign-in: its host-key question or the password it needs, or why it failed. */
function SignIn({ session, state, retry }: { session: SshSession; state: SshTabState; retry: (secrets?: { password?: string; passphrase?: string; save?: boolean; hop?: number }) => Promise<void> }) {
  const { t } = useTranslation();
  const [secret, setSecret] = useState('');
  const [save, setSave] = useState(false);
  const [busy, setBusy] = useState(false);
  const toast = useToast();
  const hk = state.hostKey;
  if (state.phase === 'hostKey' && hk) {
    const answer = async (trust: boolean) => {
      setBusy(true);
      try {
        await envkit.ssh?.tunnelHostKey?.(session.id, trust);
      } catch (e) {
        toast.error(errText(e), { reported: false });
      } finally {
        setBusy(false);
      }
    };
    if (hk.changed) {
      // A changed key is reviewed in a terminal tab (with the typed confirmation), not here.
      return (
        <Callout tone="danger" title={t('ssh.hostKey.changedTitle')} actions={<Button size="sm" onClick={() => void answer(false)} busy={busy}>{t('common.cancel')}</Button>}>
          <p className="m-0">{t('ssh.tunnels.keyChanged')}</p>
        </Callout>
      );
    }
    return (
      <Callout
        tone="info"
        title={t('ssh.hostKey.newTitle')}
        actions={
          <>
            <Button size="sm" onClick={() => void answer(false)} disabled={busy}>
              {t('common.cancel')}
            </Button>
            <Button size="sm" variant="primary" onClick={() => void answer(true)} busy={busy}>
              {t('ssh.hostKey.trust')}
            </Button>
          </>
        }
      >
        <p className="m-0">{t('ssh.tunnels.keyNew', { host: state.host ?? session.host })}</p>
        <p className="ssh-mono m-0 mt-1 break-all text-xs">{hk.fingerprint}</p>
      </Callout>
    );
  }
  if (state.phase !== 'failed') return null;
  const needs = state.code === 'needPassword' || state.code === 'badPassword' ? 'password' : state.code === 'needPassphrase' ? 'passphrase' : null;
  const again = async () => {
    setBusy(true);
    try {
      await retry(needs ? { [needs]: secret, save, ...(typeof state.hop === 'number' ? { hop: state.hop } : {}) } : undefined);
      setSecret('');
    } finally {
      setBusy(false);
    }
  };
  if (!needs) {
    return (
      <Callout tone="danger" title={t('ssh.failedTitle')} actions={<Button size="sm" onClick={() => void again()} busy={busy}>{t('ssh.tunnels.tryAgain')}</Button>}>
        {state.reason && <p className="m-0">{state.reason}</p>}
      </Callout>
    );
  }
  const jump = typeof state.hop === 'number' && state.hopCount && state.hop < state.hopCount - 1 ? state.hopName : null;
  return (
    <form
      className="flex flex-col gap-2 rounded-lg border border-border p-3"
      onSubmit={(e) => {
        e.preventDefault();
        void again();
      }}
    >
      <p className="m-0 text-sm font-medium text-foreground">
        {jump ? (needs === 'password' ? t('ssh.jump.passwordFor', { name: jump }) : t('ssh.jump.passphraseFor', { name: jump })) : needs === 'password' ? t('ssh.passwordTitle', { host: `${session.user}@${session.host}` }) : t('ssh.passphraseTitle')}
      </p>
      {state.code === 'badPassword' && <p className="m-0 text-sm text-danger">{state.reason}</p>}
      <PasswordInput autoFocus value={secret} onChange={(e) => setSecret(e.target.value)} autoComplete="off" aria-label={needs === 'password' ? t('ssh.field.password') : t('ssh.field.passphrase')} />
      <label className="flex items-center gap-2 text-sm">
        <Checkbox checked={save} onChange={(e) => setSave(e.target.checked)} />
        {t('ssh.saveSecret')}
      </label>
      <div className="flex justify-end">
        <Button type="submit" size="sm" variant="primary" busy={busy} disabled={!secret}>
          {t('ssh.connect')}
        </Button>
      </div>
    </form>
  );
}

export function TunnelsDialog({ session, onClose, onChanged }: { session: SshSession; onClose: () => void; onChanged: () => void }) {
  const { t } = useTranslation();
  const api = envkit.ssh;
  const [runs, setRuns] = useState<SshTunnelRun[]>([]);
  const [conn, setConn] = useState<SshTabState | null>(null);
  const [form, setForm] = useState<{ editing: SshTunnel | null } | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const toast = useToast();
  const tunnels = session.tunnels ?? [];

  const refresh = useCallback(async () => {
    try {
      const st = await api?.tunnels?.();
      if (!st) return;
      setRuns(st.runs.filter((r) => r.sessionId === session.id));
      setConn(st.conns.find((c) => c.sessionId === session.id)?.state ?? null);
    } catch {
      /* the next tick tries again */
    }
  }, [api, session.id]);

  // While the dialog is open and the window visible: every 1.5 s (nothing runs while hidden).
  useEffect(() => {
    void refresh();
    let timer: ReturnType<typeof setInterval> | null = null;
    const start = () => {
      if (timer === null) timer = setInterval(() => void refresh(), 1500);
    };
    const stop = () => {
      if (timer !== null) clearInterval(timer);
      timer = null;
    };
    const onVis = () => {
      if (document.hidden) stop();
      else {
        void refresh();
        start();
      }
    };
    if (!document.hidden) start();
    document.addEventListener('visibilitychange', onVis);
    return () => {
      stop();
      document.removeEventListener('visibilitychange', onVis);
    };
  }, [refresh]);

  const act = async (id: string, f: () => Promise<unknown> | undefined) => {
    setBusy(id);
    try {
      await f();
    } catch (e) {
      toast.error(errText(e), { reported: false });
    } finally {
      setBusy(null);
      void refresh();
    }
  };
  const waiting = runs.filter((r) => r.phase === 'waiting');
  const retry = async (secrets?: { password?: string; passphrase?: string; save?: boolean; hop?: number }) => {
    for (const r of waiting.length ? waiting : runs.slice(0, 1)) await act(r.tunnelId, () => api?.startTunnel?.(session.id, r.tunnelId, secrets));
  };
  const showSignIn = conn && waiting.length > 0 && (conn.phase === 'hostKey' || conn.phase === 'failed');

  return (
    <Modal open onClose={onClose} title={t('ssh.tunnels.title', { name: session.name })} className="max-w-2xl" guardChanges={false}>
      <div className="flex flex-col gap-3">
        <p className="m-0 text-sm text-text-secondary">{t('ssh.tunnels.intro')}</p>
        {showSignIn && conn && <SignIn session={session} state={conn} retry={retry} />}
        {tunnels.length === 0 && !form ? (
          <Empty
            action={
              <Button variant="primary" onClick={() => setForm({ editing: null })}>
                {t('ssh.tunnels.add')}
              </Button>
            }
          >
            <p className="m-0 font-medium text-foreground">{t('ssh.tunnels.emptyTitle')}</p>
            <p className="m-0 text-text-secondary">{t('ssh.tunnels.emptyBody')}</p>
          </Empty>
        ) : (
          <ul className="m-0 flex list-none flex-col gap-2 p-0" aria-label={t('ssh.tunnels.listLabel')}>
            {tunnels.map((x) => {
              const run = runs.find((r) => r.tunnelId === x.id);
              const on = !!run;
              return (
                <li key={x.id} className="flex flex-col gap-1 rounded-lg border border-border px-3 py-2">
                  <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
                    <Badge tone="muted">{t(`ssh.tunnels.kind.${x.kind}`)}</Badge>
                    <div className="min-w-40 flex-1">
                      {/* dir="auto": a Latin name reads (and is cut) left-to-right in Arabic too, an Arabic one right-to-left. */}
                      {x.name && <div dir="auto" className="truncate text-sm font-medium text-foreground rtl:text-right" title={x.name}>{x.name}</div>}
                      <Route x={x} text={routeText(t, x)} />
                    </div>
                    {!isLoopback(x.bindHost) && <Badge tone="warning">{t('ssh.tunnels.openBadge')}</Badge>}
                    <StatusPill state={runState(run)} pulse={run?.phase === 'waiting' || run?.phase === 'starting'}>
                      {runLabel(t, run)}
                    </StatusPill>
                    {on ? (
                      <Button size="sm" busy={busy === x.id} onClick={() => void act(x.id, () => api?.stopTunnel?.(session.id, x.id))}>
                        {t('ssh.tunnels.stop')}
                      </Button>
                    ) : (
                      <Button size="sm" variant="primary" busy={busy === x.id} onClick={() => void act(x.id, () => api?.startTunnel?.(session.id, x.id))}>
                        {t('ssh.tunnels.start')}
                      </Button>
                    )}
                    <OverflowMenu
                      label={t('ssh.tunnels.moreFor', { name: x.name || routeText(t, x) })}
                      items={[
                        { id: 'edit', label: t('ssh.edit'), icon: 'edit', disabled: on, hint: on ? t('ssh.tunnels.editStopped') : undefined, onSelect: () => setForm({ editing: x }) },
                        {
                          id: 'del',
                          label: t('ssh.delete'),
                          icon: 'trash',
                          danger: true,
                          onSelect: () =>
                            void act(x.id, async () => {
                              await api?.deleteTunnel?.(session.id, x.id);
                              onChanged();
                            }),
                        },
                      ]}
                    />
                  </div>
                  {run?.phase === 'failed' && run.error && (
                    <p className="m-0 text-sm text-danger" role="alert">
                      {run.error}
                    </p>
                  )}
                  {run?.phase === 'listening' && run.lastError && <p className="m-0 text-xs text-text-muted">{t('ssh.tunnels.lastError', { error: run.lastError })}</p>}
                </li>
              );
            })}
          </ul>
        )}
        {form ? (
          <TunnelForm
            key={form.editing?.id ?? 'new'}
            sessionId={session.id}
            editing={form.editing}
            onDone={(saved) => {
              setForm(null);
              if (saved) onChanged();
            }}
          />
        ) : (
          tunnels.length > 0 && (
            <div>
              <Button size="sm" onClick={() => setForm({ editing: null })}>
                {t('ssh.tunnels.add')}
              </Button>
            </div>
          )
        )}
        <p className="m-0 text-xs text-text-muted">{t('ssh.tunnels.quitNote')}</p>
      </div>
    </Modal>
  );
}
