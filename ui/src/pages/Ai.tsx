import { lazy, Suspense, useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useSearchParams } from 'react-router-dom';
import { Icon } from '@/components/Icon';
import { Tabs, tabPanelProps } from '@/components/ui/Tabs';
import { useToast } from '@/lib/toast';
import { SetupSkeleton } from '@/pages/ai/SetupSkeleton';
import { Disclosure } from '@/pages/ai/Disclosure';
import { BotsArea } from '@/pages/ai/bots/BotsArea';
import { AgentPicker } from '@/pages/ai/bots/agents';
import { copyText } from '@/lib/clipboard';

const SetupPanel = lazy(() =>
  import('@/pages/ai/SetupPanel').then((m) => ({ default: m.SetupPanel })),
);

// `title` is an i18n key (the group names were English in every language).
const TOOL_GROUPS: { title: 'ux3.aiTools.sites' | 'ux3.aiTools.databases' | 'ux3.aiTools.services' | 'ux3.aiTools.heal' | 'ux3.aiTools.logs' | 'ux3.aiTools.import'; tools: string[] }[] = [
  { title: 'ux3.aiTools.sites', tools: ['status', 'config', 'paths', 'list_sites', 'add_site', 'remove_site', 'create_laravel_site', 'list_blueprints', 'create_site_from_blueprint'] },
  { title: 'ux3.aiTools.databases', tools: ['list_databases', 'create_database', 'drop_database', 'list_db_users', 'create_db_user', 'update_db_user', 'delete_db_user'] },
  { title: 'ux3.aiTools.services', tools: ['list_services', 'start_service', 'stop_service', 'restart_service'] },
  { title: 'ux3.aiTools.heal', tools: ['diagnose_service', 'repair_service'] },
  { title: 'ux3.aiTools.logs', tools: ['list_logs', 'tail_log', 'php_versions', 'default_php', 'set_default_php', 'nvm_status'] },
  { title: 'ux3.aiTools.import', tools: ['laragon_detect', 'wamp_detect'] },
];

const EXAMPLES = [
  'start redis',
  "diagnose why mysql won't start, then repair it",
  'create a new Laravel site called shop',
  'show the last 50 lines of the nginx error log',
];

/** An example prompt the user can click to copy — a low-friction way to try one. */
function ExamplePrompt({ text }: { text: string }) {
  const { t } = useTranslation();
  const toast = useToast();
  const copy = async () => {
    if (await copyText(text)) toast.success(t('settings.mcp.copied'));
    else toast.error(t('settings.mcp.copyFailed'), { reported: false });
  };
  return (
    <button
      type="button"
      onClick={() => void copy()}
      title={t('settings.mcp.copyConfig')}
      className="group flex items-center gap-2 rounded-lg bg-surface/40 px-3.5 py-2.5 text-start text-sm text-text-secondary ring-1 ring-inset ring-border transition-colors hover:text-foreground hover:ring-primary/40 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
    >
      <span className="min-w-0 flex-1 truncate">“{text}”</span>
      <Icon
        name="copy"
        size={12}
        className="shrink-0 text-text-muted opacity-0 transition-opacity group-hover:opacity-100 group-focus-visible:opacity-100"
      />
    </button>
  );
}

type AiTab = 'bots' | 'runs' | 'connect';

/**
 * The AI page: the bot team (Bots), what they did (Runs), and the existing
 * MCP / agent setup (Connect). Bots + Runs are a PROTOTYPE on sample data.
 */
export function Ai() {
  const { t } = useTranslation();
  const [params] = useSearchParams();
  // Connect first: it is the part that works with real data; Bots and Runs
  // are still a prototype. A run opened from a site page still lands on Bots (below).
  const [tab, setTab] = useState<AiTab>(() => (params.get('run') ? 'bots' : 'connect'));

  // A run opened from a site page always lands on the Bots tab.
  useEffect(() => {
    if (params.get('run')) setTab('bots');
  }, [params]);

  return (
    <div className="flex flex-col gap-5">
      <Tabs<AiTab>
        idPrefix="ai"
        aria-label={t('nav.ai')}
        active={tab}
        onSelect={setTab}
        tabs={[
          { id: 'connect', label: t('ai.bots.tab.connect') },
          { id: 'bots', label: t('ai.bots.tab.bots') },
          { id: 'runs', label: t('ai.bots.tab.runs') },
        ]}
        className="overflow-y-hidden"
      />

      <div {...tabPanelProps('ai', tab)}>
        {tab === 'connect' ? <ConnectPanel /> : <BotsArea tab={tab} onManageAgent={() => setTab('connect')} />}
      </div>
    </div>
  );
}

/** The original AI page: MCP switch + detected apps, example prompts, tool list. */
function ConnectPanel() {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-8">
      <AgentPicker />

      <hr className="border-border" />
      <Suspense fallback={<SetupSkeleton />}>
        <SetupPanel />
      </Suspense>

      <section className="flex flex-col gap-3">
        <h2 className="text-sm font-semibold text-foreground">{t('ai.examplesTitle')}</h2>
        <div className="grid gap-2 sm:grid-cols-2">
          {EXAMPLES.map((ex) => (
            <ExamplePrompt key={ex} text={ex} />
          ))}
        </div>
      </section>

      <Disclosure title={t('ai.toolsTitle')}>
        <p className="text-sm text-text-secondary">{t('ai.toolsIntro')}</p>
        {TOOL_GROUPS.map((g) => (
          <div key={g.title} className="flex flex-col gap-1.5">
            <span className="text-xs font-medium text-text-muted">{t(g.title)}</span>
            <div className="flex flex-wrap gap-1.5">
              {g.tools.map((tool) => (
                <span key={tool} dir="ltr" className="rounded-md bg-background px-2 py-0.5 font-mono text-xs text-text-secondary ring-1 ring-inset ring-border">
                  {tool}
                </span>
              ))}
            </div>
          </div>
        ))}
      </Disclosure>
    </div>
  );
}
