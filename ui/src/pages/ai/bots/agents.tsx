import { useCallback, useEffect, useState, useSyncExternalStore } from 'react';
import { Skeleton } from '@/components/ui/Skeleton';
import { useTranslation } from 'react-i18next';
import { activeAgent, type AgentId, type AgentInfo, type AiOpsSettings } from '@shared/ai-ops';
import { Dropdown } from '@/components/ui/Dropdown';
import { AgentLogo } from '@/components/AgentLogo';
import { Icon } from '@/components/Icon';
import { Button, Input, Panel } from '@/components/ui/primitives';
import { LoadFailed } from '@/components/ui/LoadFailed';
import { createAgentsStore } from '@/lib/ai-agents-store';
import { envkit } from '@/lib/envkit';
import { useToast } from '@/lib/toast';
import { useFocusRefresh } from '@/lib/use-focus-refresh';
import { cn } from '@/lib/utils';
import { errorMessage } from './parts';

const agentsStore = createAgentsStore(() => envkit.aiops);

/** Reads the agents again now (one was just installed), whatever the list's age. */
export const refreshAgents = () => agentsStore.load({ force: true });

/**
 * Installed agents + the bots' settings (which agent, which model). Shown at once from the
 * last known list (kept between visits and launches), read again in the background when
 * it is older than a minute; rows update in place.
 */
export function useAgents() {
  const { agents, settings, error } = useSyncExternalStore(agentsStore.subscribe, agentsStore.get);

  useEffect(() => {
    void agentsStore.load();
  }, []);

  /** `fresh`: "Check again" (also re-lists models); otherwise a read that ignores the age. */
  const reload = useCallback((opts: { fresh?: boolean } = {}) => agentsStore.load({ force: true, fresh: opts.fresh }), []);

  const update = async (patch: Partial<AiOpsSettings>) => {
    agentsStore.setSettings(await envkit.aiops.setSettings(patch));
  };

  const active = agents && settings ? (agents.find((a) => a.id === settings.agent && a.installed) ?? null) : null;
  // A failed read only counts while there is no list to show.
  const failed = !agents || !settings ? error : null;
  return { agents, settings, active, update, reload, error: failed, loading: (agents === null || settings === null) && !failed };
}

function Logo({ id }: { id: AgentId }) {
  return <AgentLogo id={id} size={18} />;
}

/** Each agent's official install page (shown while it isn't found). */
const INSTALL_URLS: Record<AgentId, string> = {
  claudeCode: 'https://code.claude.com/docs/en/setup',
  codex: 'https://developers.openai.com/codex/cli',
  opencode: 'https://opencode.ai/docs/',
};

/** One slim line on the Bots tab: which agent fixes things, or how to get one. */
export function AgentBar({ onManage }: { onManage: () => void }) {
  const { t } = useTranslation();
  const { loading, active } = useAgents();
  if (loading) return <Skeleton className="h-12 rounded-xl" />;

  return (
    <div className={cn('flex items-center gap-3 rounded-xl border px-4 py-2.5', active ? 'border-border bg-surface/40' : 'border-warning/40 bg-warning/5')}>
      {active ? <Logo id={active.id} /> : <Icon name="sparkles" size={16} className="text-warning" />}
      <p className="min-w-0 flex-1 text-sm text-text-secondary">
        {active ? t('ai.bots.agent.using', { agent: active.name }) : t('ai.bots.agent.none')}
      </p>
      <Button size="sm" variant={active ? 'ghost' : 'primary'} onClick={onManage}>
        {active ? t('ai.bots.agent.change') : t('ai.bots.agent.connect')}
      </Button>
    </div>
  );
}

/**
 * Connect tab: pick the agent the bots AND every AI feature (commit messages,
 * Explain with AI) run through, and optionally its model. The engine resolves
 * the same way (shared/ai-ops activeAgent): the pick when installed, else the
 * first installed agent.
 */
export function AgentPicker() {
  const { t } = useTranslation();
  const toast = useToast();
  const { agents, settings, update, loading, error, reload } = useAgents();
  const [checking, setChecking] = useState(false);
  // An agent installed in a terminal or the browser shows up when the user comes back to the
  // window: no "reopen this tab". Only here (the Connect tab), not in every place that reads
  // the agents, so a window focus elsewhere probes nothing.
  // Throttled like Databases' client detection: the probe starts programs, and a window
  // from one of them would hand the focus back and re-run it.
  // The lookups only look for files now, so this re-reads every time (models stay cached).
  useFocusRefresh(reload);
  if ((!agents || !settings) && error) return <LoadFailed error={error} onRetry={() => void reload()} />;
  if (loading || !agents || !settings) return <Skeleton className="h-40 rounded-xl" />;
  const answering = activeAgent(agents, settings.agent);

  const choose = async (id: AgentId) => {
    try {
      await update({ agent: id });
    } catch (err) {
      toast.error(errorMessage(err));
    }
  };
  const saveModel = async (raw: string) => {
    const value = raw.trim();
    if ((settings.models[settings.agent] ?? '') === value) return;
    try {
      await update({ models: { [settings.agent]: value } });
      toast.success(t('ai.bots.agent.modelSaved'));
    } catch (err) {
      toast.error(errorMessage(err));
    }
  };

  return (
    <section className="flex flex-col gap-3">
      <div>
        <h2 className="flex items-center gap-2 text-sm font-semibold text-foreground">
          {t('aiAgent.pickerTitle')}
          <Button
            size="sm"
            variant="ghost"
            className="ms-auto"
            busy={checking}
            onClick={() => {
              setChecking(true);
              void reload({ fresh: true }).finally(() => setChecking(false));
            }}
          >
            <Icon name="refresh" size={13} />
            {t('ux3.checkAgain')}
          </Button>
        </h2>
        <p className="mt-1 text-sm text-text-secondary">{t('aiAgent.pickerBody')}</p>
        <p className="mt-2 flex items-center gap-2 text-sm text-foreground">
          {answering ? <Logo id={answering.id} /> : <Icon name="sparkles" size={16} className="text-warning" />}
          {answering ? t('aiAgent.using', { agent: answering.name }) : t('aiAgent.none')}
        </p>
        <p className="mt-1 text-xs text-text-muted">{t('aiAgent.noTools')}</p>
      </div>
      {/* No overflow-hidden here: the model dropdown opens below its row. */}
      <Panel as="ul" className="divide-y divide-border">
        {agents.map((a) => {
          const selected = settings.agent === a.id;
          return (
            <li key={a.id} className="flex flex-col gap-3 px-4 py-3">
              <div className="flex items-center gap-3">
                <span className="flex size-9 items-center justify-center rounded-lg bg-surface-raised ring-1 ring-inset ring-border">
                  <Logo id={a.id} />
                </span>
                <div className="min-w-0 flex-1">
                  <p className="text-sm font-medium text-foreground">{a.name}</p>
                  <p className={cn('truncate text-xs', a.installed ? 'text-success' : 'text-text-muted')}>
                    {a.checking
                      ? t('ai.bots.agent.checking')
                      : a.installed
                        ? a.via === 'openchamber'
                          ? t('ai.bots.agent.viaOpenChamber')
                          : t('ai.detected')
                        : t('ai.notFound')}
                    {a.path && (
                      <span className="ms-2 font-mono text-text-muted">
                        <bdi dir="ltr">{a.path}</bdi>
                      </span>
                    )}
                    {a.modelsLoading && <span className="ms-2 text-text-muted">{t('ai.bots.agent.checking')}</span>}
                  </p>
                  {a.id === 'opencode' && <p className="mt-0.5 text-xs text-text-muted">{t('ai.bots.agent.openChamberNote')}</p>}
                </div>
                {selected && a.installed ? (
                  <span className="inline-flex items-center gap-1 text-sm font-medium text-primary">
                    <Icon name="check" size={14} />
                    {t('ai.bots.agent.inUse')}
                  </span>
                ) : a.checking ? null : a.installed ? (
                  <Button size="sm" onClick={() => void choose(a.id)}>
                    {t('ai.bots.agent.use')}
                  </Button>
                ) : (
                  <span className="flex flex-col items-end gap-0.5 text-end">
                    <Button size="sm" variant="ghost" onClick={() => void envkit.shell.openExternal(INSTALL_URLS[a.id])}>
                      {t('ai.bots.agent.install', { agent: a.name })}
                    </Button>
                    <span className="text-xs text-text-muted">{t('ux3.agentInstallHint')}</span>
                  </span>
                )}
              </div>
              {selected && a.installed && (
                <ModelPicker
                  agent={a}
                  value={settings.models[a.id] ?? ''}
                  onSave={(value) => void saveModel(value)}
                />
              )}
            </li>
          );
        })}
      </Panel>
    </section>
  );
}

const CUSTOM = '__custom';

/**
 * The model the selected agent runs with: its default, one of the models it
 * offers (Codex reads its own list; Claude Code's family aliases), or any
 * other model name typed in "Custom…".
 */
function ModelPicker({ agent, value, onSave }: { agent: AgentInfo; value: string; onSave: (value: string) => void }) {
  const { t } = useTranslation();
  const known = agent.models.some((m) => m.id === value);
  const [custom, setCustom] = useState(Boolean(value) && !known);
  const [text, setText] = useState(known ? '' : value);

  // Keyed on the model ids, not the array: a background re-read with the same list must not
  // reset a custom name being typed.
  const modelIds = agent.models.map((m) => m.id).join('\n');
  useEffect(() => {
    const isKnown = modelIds.split('\n').includes(value);
    setCustom(Boolean(value) && !isKnown);
    setText(isKnown ? '' : value);
  }, [modelIds, value]);

  const options = [
    { value: '', label: t('ai.bots.agent.modelDefault') },
    ...agent.models.map((m) => ({ value: m.id, label: m.label })),
    { value: CUSTOM, label: t('ai.bots.agent.modelCustom') },
  ];
  const selected = custom ? CUSTOM : value;
  const description = agent.models.find((m) => m.id === value)?.description;

  return (
    <div className="flex flex-col gap-1.5 ps-12">
      <div className="flex flex-wrap items-center gap-2 text-xs text-text-secondary">
        <span id={`model-${agent.id}`}>{t('ai.bots.agent.model')}</span>
        <Dropdown
          className="w-60"
          controlSize="sm"
          ariaLabel={t('ai.bots.agent.model')}
          value={selected}
          options={options}
          onChange={(v) => {
            if (v === CUSTOM) {
              setCustom(true);
              return;
            }
            setCustom(false);
            onSave(v);
          }}
        />
        {custom && (
          <Input
            dir="ltr"
            autoFocus
            className="h-8 w-56 font-mono text-xs"
            placeholder={agent.id === 'opencode' ? 'provider/model' : t('ai.bots.agent.modelCustomPlaceholder')}
            value={text}
            onChange={(e) => setText(e.target.value)}
            onBlur={() => text.trim() && onSave(text)}
            onKeyDown={(e) => {
              if (e.key === 'Enter') (e.target as HTMLInputElement).blur();
            }}
          />
        )}
      </div>
      {description && !custom && <p className="text-xs text-text-muted">{description}</p>}
      {agent.id === 'opencode' && <p className="text-xs text-text-muted">{t('ai.bots.agent.openCodeModels')}</p>}
    </div>
  );
}
