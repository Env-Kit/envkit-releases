import { memo, useEffect, useRef, useState } from 'react';
import { Skeleton } from '@/components/ui/Skeleton';
import { useTranslation } from 'react-i18next';
import type { McpStatus } from '@shared/ipc';
import type { SshAiSettings } from '@shared/ssh';
import { Button, NewDot, Panel, StatusPill, Toggle } from '@/components/ui/primitives';
import { Icon } from '@/components/Icon';
import { AgentLogo, agentHue } from '@/components/AgentLogo';
import { NodeTile } from '@/components/dashboard/NodeTile';
import { renderClaudeDesktopSnippet, renderCodexSnippet, renderHttpSnippet } from '@shared/mcp-snippets';
import { envkit } from '@/lib/envkit';
import { prettifyError } from '@/lib/pretty-error';
import { scheduleWhenIdle } from '@/lib/schedule-idle';
import { useToast } from '@/lib/toast';
import { cn } from '@/lib/utils';
import { SetupSkeleton } from '@/pages/ai/SetupSkeleton';
import { Disclosure } from '@/pages/ai/Disclosure';
import { ConnectedAgents } from '@/pages/ai/ConnectedAgents';
import { refreshAgents } from '@/pages/ai/bots/agents';
import { copyText } from '@/lib/clipboard';
import { LoadFailed } from '@/components/ui/LoadFailed';
import { useSeenFeature } from '@/lib/seen-feature';

function Snippet({ label, hint, text, onCopy }: { label: string; hint?: string; text: string; onCopy: (s: string) => void }) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-1.5">
      <div className="flex items-center justify-between gap-2">
        <span className="text-sm font-medium text-foreground">{label}</span>
        <Button size="sm" variant="ghost" onClick={() => onCopy(text)}>
          <Icon name="copy" size={13} />
          {t('settings.mcp.copyConfig')}
        </Button>
      </div>
      {hint && <p className="text-xs text-text-muted">{hint}</p>}
      <pre dir="ltr" className="overflow-x-auto rounded-lg bg-background p-3 font-mono text-xs text-text-secondary ring-1 ring-inset ring-border">
        {text}
      </pre>
    </div>
  );
}

const SetupPanelContent = memo(function SetupPanelContent({
  status,
  onStatus,
  clientsLoading,
}: {
  status: McpStatus;
  onStatus: (s: McpStatus) => void;
  clientsLoading: boolean;
}) {
  const { t } = useTranslation();
  const toast = useToast();
  const statusRef = useRef(status);
  statusRef.current = status;
  const [op, setOp] = useState<'toggle' | 'setup' | 'claude' | 'skill' | null>(null);
  // Clients configured in this session (setup report) — shown as "Connected".
  const [connected, setConnected] = useState<Set<string>>(new Set());
  const busy = op !== null;

  const run = async (which: NonNullable<typeof op>, fn: () => Promise<void>) => {
    setOp(which);
    try {
      await fn();
    } catch (e) {
      toast.error(prettifyError(e));
    } finally {
      setOp(null);
    }
  };

  const copy = async (text: string) => {
    if (await copyText(text)) toast.success(t('settings.mcp.copied'));
    else toast.error(t('settings.mcp.copyFailed'), { reported: false });
  };

  const connectApps = () =>
    run('setup', async () => {
      const { report, status: next } = await envkit.mcp.setupClients();
      onStatus(next);
      setConnected(new Set(report.configured));
      const done = report.configured.length
        ? `${t('settings.mcp.setupDone', { clients: report.configured.join(', ') })} ${t('settings.mcp.restartClients')}`
        : t('settings.mcp.setupNone');
      toast.success(report.skillInstalled ? `${done} ${t('settings.mcp.skillAdded')}` : done);
      report.failed.forEach((f) => toast.error(`${f.client}: ${f.error}`));
    });

  const snippet = status.url && status.token ? renderHttpSnippet(status.url, status.token) : '';
  const desktopSnippet = status.stdio ? renderClaudeDesktopSnippet(status.stdio) : '';
  const codexSnippet = status.url && status.token ? renderCodexSnippet(status.url, status.token) : '';
  const claudeCmd =
    status.url && status.token
      ? `claude mcp add --scope user --transport http envkit ${status.url} --header "Authorization: Bearer ${status.token}"`
      : '';
  const claudeDetected = status.clients?.some((c) => c.id === 'claudeCode' && c.detected) ?? false;
  const live = status.enabled && status.running;
  const clients = [...(status.clients ?? [])].sort((a, b) => Number(b.detected) - Number(a.detected));
  const isConnected = (c: { id: string; label: string; registered?: boolean }) =>
    c.registered === true || connected.has(c.label) || connected.has(c.id);

  return (
    <>
      {/* Hero: one switch, one button */}
      <Panel flush className="relative isolate">
        {live && (
          <span
            aria-hidden
            className="pointer-events-none absolute -top-24 end-0 -z-10 size-72 bg-[radial-gradient(closest-side,color-mix(in_srgb,var(--primary)_12%,transparent),transparent)]"
          />
        )}
        <div className="flex flex-col gap-4 p-6">
          <div className="flex items-start justify-between gap-4">
            <div className="flex min-w-0 flex-col gap-1.5">
              <h2 className="text-xl font-semibold tracking-tight text-foreground">{t('ai.heroTitle')}</h2>
              <p className="max-w-xl text-sm text-text-secondary">{t('ai.heroBody')}</p>
            </div>
            <StatusPill state={live ? 'running' : status.enabled ? 'starting' : 'stopped'} className="py-1">
              {live ? t('ai.on') : status.enabled ? t('ai.starting') : t('ai.off')}
            </StatusPill>
          </div>
          <div className="flex flex-wrap items-center gap-x-5 gap-y-3">
            <Toggle
              label={t('ai.allow')}
              checked={status.enabled}
              disabled={busy}
              onChange={(on) => void run('toggle', async () => onStatus(await envkit.mcp.setEnabled(on)))}
            />
            {status.enabled && (
              <Button variant="primary" size="sm" busy={op === 'setup'} disabled={busy && op !== 'setup'} onClick={() => void connectApps()}>
                {op !== 'setup' && <Icon name="sparkles" size={14} />}
                {t('ai.connect')}
              </Button>
            )}
          </div>
          <p className="text-xs text-text-muted">{status.enabled ? t('ai.connectHint') : t('settings.mcp.securityNote')}</p>
          <p className="text-xs text-text-muted">{t('ai.offHint')}</p>
        </div>
      </Panel>

      {status.enabled && envkit.ssh && <SshAiAccess />}

      {/* Your AI apps */}
      {status.enabled && (
        <section className="flex flex-col gap-3">
          <h2 className="text-sm font-semibold text-foreground">{t('ai.appsTitle')}</h2>
          {clientsLoading && clients.length === 0 ? (
            <div className="grid gap-2 sm:grid-cols-2 lg:grid-cols-3">
              {Array.from({ length: 6 }).map((_, i) => (
                <Skeleton key={i} className="h-16 rounded-xl" />
              ))}
            </div>
          ) : (
            <ul className="grid gap-2 sm:grid-cols-2 lg:grid-cols-3">
              {clients.map((c) => {
                const ok = isConnected(c);
                return (
                  <li
                    key={c.id}
                    className={cn(
                      'flex min-w-0 items-center gap-3 rounded-xl border border-border bg-surface/40 p-3 shadow-sm',
                      !c.detected && 'opacity-55',
                    )}
                  >
                    <NodeTile hue={agentHue(c.id)} size={38}>
                      <AgentLogo id={c.id} size={20} title={c.label} />
                    </NodeTile>
                    <div className="flex min-w-0 flex-col">
                      <span className="truncate text-sm font-medium text-foreground">{c.label}</span>
                      <span className={cn('flex items-center gap-1 text-xs', ok ? 'text-success' : c.detected ? 'text-text-secondary' : 'text-text-muted')}>
                        {ok && <Icon name="check" size={11} aria-hidden />}
                        {ok ? t('ai.connected') : c.detected ? t('settings.mcp.detected') : t('ai.notFound')}
                      </span>
                    </div>
                  </li>
                );
              })}
            </ul>
          )}
        </section>
      )}

      {status.enabled && <ConnectedAgents />}

      {status.enabled && snippet && (
        <Disclosure title={t('ai.manualTitle')}>
          <p className="text-sm text-text-secondary">{t('ai.manualIntro')}</p>
          <Snippet label="Claude Code (CLI)" text={claudeCmd} onCopy={copy} />
          {desktopSnippet && <Snippet label={t('settings.mcp.configLabel')} hint={t('ai.desktopHint')} text={desktopSnippet} onCopy={copy} />}
          <Snippet label={t('settings.mcp.httpConfigLabel')} hint={t('ai.jetbrainsHint')} text={snippet} onCopy={copy} />
          {codexSnippet && <Snippet label="Codex (~/.codex/config.toml)" text={codexSnippet} onCopy={copy} />}
          <div className="flex flex-wrap gap-2 border-t border-border/60 pt-4">
            {!claudeDetected && (
              <Button size="sm" busy={op === 'claude'} disabled={busy} onClick={() =>
                void run('claude', async () => {
                  const res = await envkit.mcp.installClaudeCode();
                  if (!res.ok) throw new Error(res.output);
                  toast.success(t('settings.mcp.claudeInstalled'));
                  void refreshAgents(); // the agent list above says so too
                  const next = await envkit.mcp.clients();
                  onStatus({ ...statusRef.current, clients: next });
                })
              }>
                <Icon name="download" size={14} />
                {t('settings.mcp.installClaudeCode')}
              </Button>
            )}
            <Button size="sm" busy={op === 'skill'} disabled={busy} onClick={() =>
              void run('skill', async () => {
                await envkit.mcp.installSkill();
                toast.success(t('settings.mcp.skillAdded'));
              })
            }>
              <Icon name="plus" size={14} />
              {t('settings.mcp.installSkill')}
            </Button>
          </div>
          <p className="text-xs text-text-muted">{t('ai.securityBody')}</p>
        </Disclosure>
      )}
    </>
  );
});

/** "Let AI tools use SSH servers": the switch above each server's own (MCP's ssh_* tools,
 * envkit-core ssh/ai.rs). Set only here, never by an AI tool. */
function SshAiAccess() {
  const { t } = useTranslation();
  const toast = useToast();
  const [s, setS] = useState<SshAiSettings | null>(null);
  const [busy, setBusy] = useState(false);
  const feature = useSeenFeature('feat-ai-ssh-access');
  useEffect(() => {
    void envkit.ssh
      ?.aiSettings()
      .then(setS)
      .catch(() => {});
  }, []);
  if (!s) return null;
  return (
    <Panel className="flex flex-col gap-1.5 p-4">
      <div className="flex items-center gap-2">
        <Toggle
          label={t('ssh.ai.master')}
          checked={s.enabled}
          disabled={busy}
          onChange={(on) => {
            feature.markSeen();
            setBusy(true);
            void envkit.ssh
              ?.setAiAccess(on)
              .then(setS)
              .catch((e) => toast.error(prettifyError(e), { reported: false }))
              .finally(() => setBusy(false));
          }}
        />
        {!feature.seen && <NewDot title={t('nav.newFeature')} />}
      </div>
      {/* Under the label, not under the switch: the switch is 36px plus the Toggle's 12px gap. */}
      <p className="m-0 ps-12 text-xs leading-relaxed text-text-muted">{t('ssh.ai.masterNote')}</p>
    </Panel>
  );
}

/** MCP setup — deferred load so the AI page shell paints instantly. */
export function SetupPanel() {
  const [status, setStatus] = useState<McpStatus | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [loadTry, setLoadTry] = useState(0);
  const [clientsLoading, setClientsLoading] = useState(false);
  const statusRef = useRef(status);
  statusRef.current = status;
  const clientsLoadedRef = useRef(false);

  useEffect(() => {
    let cancelled = false;
    let cancelIdle: (() => void) | undefined;
    const raf = requestAnimationFrame(() => {
      cancelIdle = scheduleWhenIdle(() => {
        if (cancelled) return;
        void envkit.mcp
          .status()
          .then((next) => {
            if (cancelled) return;
            setStatus(next);
            setLoadError(null);
          })
          .catch((err) => !cancelled && setLoadError(prettifyError(err)));
      }, 400);
    });
    return () => {
      cancelled = true;
      cancelAnimationFrame(raf);
      cancelIdle?.();
    };
  }, [loadTry]);

  useEffect(() => {
    if (!status?.enabled) {
      clientsLoadedRef.current = false;
      return;
    }
    if (clientsLoadedRef.current) return;
    let cancelled = false;
    const cancelSchedule = scheduleWhenIdle(() => {
      if (cancelled) return;
      void (async () => {
        clientsLoadedRef.current = true;
        setClientsLoading(true);
        try {
          const clients = await envkit.mcp.clients();
          const core = statusRef.current;
          if (!cancelled && core) setStatus({ ...core, clients });
        } catch {
          // the detected clients list is optional
        } finally {
          if (!cancelled) setClientsLoading(false);
        }
      })();
    });
    return () => {
      cancelled = true;
      cancelSchedule();
    };
  }, [status?.enabled]);

  if (!status && loadError) return <LoadFailed error={loadError} onRetry={() => setLoadTry((n) => n + 1)} />;
  if (!status) return <SetupSkeleton />;
  return <SetupPanelContent status={status} onStatus={setStatus} clientsLoading={clientsLoading} />;
}
