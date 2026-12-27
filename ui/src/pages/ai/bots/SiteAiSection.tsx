import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useNavigate } from 'react-router-dom';
import type { BotId } from '@shared/ai-ops';
import { envkit } from '@/lib/envkit';
import { useToast } from '@/lib/toast';
import { useAgents } from './agents';
import { rosterFor, PACK_LABEL, packFor, type RosterBotId } from './bots';
import { BotRoster } from './BotRoster';
import { errorMessage } from './parts';
import { RunsList } from './RunsList';
import { useRuns } from './useRuns';
import { Empty, Hint } from '@/components/ui/primitives';

/** A site page's AI tab: the bots that know this site's stack, and its runs. */
export function SiteAiSection({ name, framework, phpVersion }: { name: string; framework: string; phpVersion?: string }) {
  const { t } = useTranslation();
  const toast = useToast();
  const navigate = useNavigate();
  const { active } = useAgents();
  const { runs } = useRuns();
  const [busy, setBusy] = useState<RosterBotId | null>(null);
  const pack = packFor(framework);
  const bots = rosterFor().filter((b) => !b.soon && pack && b.packs.includes(pack));
  const siteRuns = runs.filter((r) => r.site === name);

  const run = async (bot: RosterBotId) => {
    setBusy(bot);
    try {
      const r = await envkit.aiops.start(bot as BotId, name);
      navigate(`/ai?run=${encodeURIComponent(r.id)}`);
    } catch (err) {
      toast.error(errorMessage(err), { reported: false });
    } finally {
      setBusy(null);
    }
  };


  return (
    <div className="flex flex-col gap-4">
      <div className="flex items-center justify-between gap-3">
        <h2 className="text-sm font-semibold text-foreground">{t('ai.bots.site.title')}</h2>
        <span className="text-xs text-text-muted">
          {t('ai.bots.site.detected')} {[pack ? PACK_LABEL[pack] : framework, pack !== 'node' && phpVersion ? `PHP ${phpVersion}` : null].filter(Boolean).join(' · ')}
        </span>
      </div>
      {bots.length > 0 ? (
        <>
          {/* Said once, above the list: each bot keeps its own description, so the rows differ. */}
          {!active && <Hint>{t('ai.bots.site.noAgentHint')}</Hint>}
          <BotRoster bots={bots} onRun={(b) => void run(b)} busy={busy} />
        </>
      ) : (
        <Empty>{t('ai.bots.site.noBots')}</Empty>
      )}
      {siteRuns.length > 0 && (
        <section className="flex flex-col gap-2">
          <h2 className="px-1 text-sm font-semibold text-foreground">{t('ai.bots.recent')}</h2>
          <RunsList runs={siteRuns.slice(0, 5)} onOpen={(id) => navigate(`/ai?run=${encodeURIComponent(id)}`)} />
        </section>
      )}
    </div>
  );
}
