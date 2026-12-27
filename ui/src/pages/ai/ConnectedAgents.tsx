import { memo, useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { McpAgentSession, McpAgents } from '@shared/ipc';
import { Empty, NewDot, StatusDot, type StatusState } from '@/components/ui/primitives';
import { Icon } from '@/components/Icon';
import { envkit } from '@/lib/envkit';
import { relativeTime } from '@/lib/cron-describe';
import { useSeenFeature } from '@/lib/seen-feature';
import { cn } from '@/lib/utils';

const POLL_MS = 4000;

/** The agents list, polled only while the window is visible (idle CPU rule). */
function useAgents(): McpAgents | null {
  const [data, setData] = useState<McpAgents | null>(null);
  useEffect(() => {
    const load = envkit.mcp.agents;
    if (!load) return;
    let cancelled = false;
    let timer: ReturnType<typeof setInterval> | undefined;
    const refresh = () => {
      void load()
        .then((next) => !cancelled && setData(next))
        .catch(() => {});
    };
    const start = () => {
      if (timer) return;
      refresh();
      timer = setInterval(refresh, POLL_MS);
    };
    const stop = () => {
      if (timer) clearInterval(timer);
      timer = undefined;
    };
    const onVisibility = () => (document.hidden ? stop() : start());
    if (!document.hidden) start();
    document.addEventListener('visibilitychange', onVisibility);
    return () => {
      cancelled = true;
      stop();
      document.removeEventListener('visibilitychange', onVisibility);
    };
  }, []);
  return data;
}

const DOT: Record<McpAgentSession['status'], StatusState> = { connected: 'running', idle: 'paused', disconnected: 'stopped' };

function formatDuration(ms: number | null): string {
  if (ms == null) return '';
  return ms < 1000 ? `${ms} ms` : `${(ms / 1000).toFixed(ms < 10_000 ? 1 : 0)} s`;
}

const AgentRow = memo(function AgentRow({ s, now, onOpen }: { s: McpAgentSession; now: number; onOpen: () => void }) {
  const { t, i18n } = useTranslation();
  const [open, setOpen] = useState(false);
  const label = s.client === 'Unknown client' ? t('ai.agentUnknown') : s.client;
  const statusText = s.status === 'connected' ? t('ai.agentConnected') : s.status === 'idle' ? t('ai.agentIdle') : t('ai.agentDisconnected');
  const when = relativeTime(new Date(s.lastActivity), i18n.language, now);
  return (
    <li className="rounded-xl border border-border bg-surface/40 shadow-sm">
      <button
        type="button"
        aria-expanded={open}
        onClick={() => {
          setOpen((o) => !o);
          onOpen();
        }}
        className="flex w-full min-w-0 items-center gap-3 rounded-xl p-3 text-start transition-colors hover:bg-surface/70"
      >
        <StatusDot state={DOT[s.status]} pulse={s.running > 0} title={statusText} />
        <div className="flex min-w-0 flex-1 flex-col">
          <span className="truncate text-sm font-medium text-foreground">
            {label}
            {s.version && (
              <span className="ms-1.5 font-normal text-text-muted">
                <bdi dir="ltr">{s.version}</bdi>
              </span>
            )}
          </span>
          <span className="truncate text-xs text-text-secondary">
            {statusText} · {s.transport === 'stdio' ? t('ai.agentStdio') : t('ai.agentHttp')} · {t('ai.agentLastActivity', { when })}
          </span>
        </div>
        <span className="shrink-0 text-xs text-text-muted">{t('ai.agentCalls', { count: s.totalCalls })}</span>
        <Icon name="chevronRight" size={14} className={cn('shrink-0 text-text-muted transition-transform rtl:rotate-180', open && 'rotate-90 rtl:rotate-90')} aria-hidden />
      </button>
      {open && (
        <div className="border-t border-border/60 px-3 py-2.5">
          <p className="mb-1.5 text-xs font-medium text-text-secondary">{t('ai.agentRecent')}</p>
          {s.calls.length === 0 ? (
            <p className="text-xs text-text-muted">{t('ai.agentNoCalls')}</p>
          ) : (
            <ul className="flex max-h-64 flex-col gap-1 overflow-y-auto">
              {s.calls.map((c, i) => {
                const running = c.ok === null && c.durationMs === null;
                return (
                  <li key={`${c.at}-${i}`} className="flex min-w-0 items-center gap-2 text-xs">
                    <StatusDot size="xs" state={running ? 'starting' : c.ok ? 'running' : c.ok === false ? 'error' : 'muted'} pulse={running} />
                    <span dir="ltr" className="shrink-0 font-mono text-foreground">{c.tool}</span>
                    {running ? (
                      <span className="text-text-secondary">{t('ai.agentRunning')}</span>
                    ) : (
                      c.ok === false && (
                        <span className="min-w-0 truncate text-danger" title={c.error ?? undefined}>
                          {c.error ?? t('ai.agentFailed')}
                        </span>
                      )
                    )}
                    <span className="ms-auto shrink-0 tabular-nums text-text-muted">
                      {formatDuration(c.durationMs)}
                      {c.durationMs != null && ' · '}
                      {relativeTime(new Date(c.at), i18n.language, now)}
                    </span>
                  </li>
                );
              })}
            </ul>
          )}
        </div>
      )}
    </li>
  );
});

/** AI → Connected agents: which AI clients use EnvKit over MCP and what they ran. Only tool
 * names, times and outcomes come from the daemon (envkit-core mcp_agents.rs), never arguments. */
export function ConnectedAgents() {
  const { t } = useTranslation();
  const data = useAgents();
  const feature = useSeenFeature('feat-ai-connected-agents');
  if (!envkit.mcp.agents || !data) return null;
  return (
    <section className="flex flex-col gap-3">
      <div className="flex flex-col gap-1">
        <h2 className="flex items-center gap-2 text-sm font-semibold text-foreground">
          {t('ai.agentsTitle')}
          {!feature.seen && <NewDot title={t('nav.newFeature')} />}
        </h2>
        <p className="text-xs text-text-muted">{t('ai.agentsIntro')}</p>
      </div>
      {data.sessions.length === 0 ? (
        <Empty align="start">{t('ai.agentsEmpty')}</Empty>
      ) : (
        <ul className="flex flex-col gap-2">
          {data.sessions.map((s) => (
            <AgentRow key={s.id} s={s} now={data.now} onOpen={feature.markSeen} />
          ))}
        </ul>
      )}
    </section>
  );
}
