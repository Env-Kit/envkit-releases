import { useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useSearchParams } from 'react-router-dom';
import type { BotId } from '@shared/ai-ops';
import { Modal } from '@/components/ui/Modal';
import { Button } from '@/components/ui/primitives';
import { Dropdown } from '@/components/ui/Dropdown';
import { envkit } from '@/lib/envkit';
import { useStore } from '@/lib/store';
import { useToast } from '@/lib/toast';
import { AgentBar } from './agents';
import { rosterFor, botDef, packFor, PACK_LABEL, type RosterBotId } from './bots';
import { BotRoster } from './BotRoster';
import { errorMessage } from './parts';
import { RunScreen } from './RunScreen';
import { RunsList } from './RunsList';
import { RunsManager } from './RunsManager';
import { useRunDelete } from './useRunDelete';
import { useRuns } from './useRuns';

/**
 * The Bots and Runs tabs: pick a bot + site and start it, watch it work, read
 * `?run=<id>` (from a site page) opens that run.
 */
export function BotsArea({ tab, onManageAgent }: { tab: 'bots' | 'runs'; onManageAgent: () => void }) {
  const { t, i18n } = useTranslation();
  const toast = useToast();
  const { status } = useStore();
  const { runs } = useRuns();
  const [params, setParams] = useSearchParams();
  const [openId, setOpenId] = useState<string | null>(null);
  const [picking, setPicking] = useState<BotId | null>(null);
  const [site, setSite] = useState('');
  const [starting, setStarting] = useState(false);
  const del = useRunDelete();

  // Back to the list whenever the user switches tabs (declared before the deep link).
  useEffect(() => setOpenId(null), [tab]);
  useEffect(() => {
    const id = params.get('run');
    if (id) {
      setOpenId(id);
      setParams({}, { replace: true });
    }
  }, [params, setParams]);

  const pickingBot = picking ? botDef(picking) : null;
  const siteOptions = useMemo(() => {
    return (status?.sites ?? [])
      .filter((s) => {
        const pack = packFor(s.framework);
        return pack && pickingBot?.packs.includes(pack);
      })
      .map((s) => ({ value: s.name, label: s.hostname }));
  }, [status?.sites, pickingBot]);

  // Name what the bot supports instead of "a supported stack" (a PHP site that isn't
  // Laravel or WordPress is not one of them).
  const supportedStacks = useMemo(() => {
    const names = (pickingBot?.packs ?? []).map((p) => PACK_LABEL[p]);
    try {
      return new Intl.ListFormat(i18n.language, { type: 'disjunction' }).format(names);
    } catch {
      return names.join(' / ');
    }
  }, [pickingBot, i18n.language]);

  const start = async () => {
    if (!picking || !site) return;
    setStarting(true);
    try {
      const run = await envkit.aiops.start(picking, site);
      setPicking(null);
      setOpenId(run.id);
    } catch (err) {
      toast.error(errorMessage(err), { reported: false });
    } finally {
      setStarting(false);
    }
  };

  const open = openId ? runs.find((r) => r.id === openId) : null;
  if (openId && open) return <RunScreen run={open} onBack={() => setOpenId(null)} />;

  return (
    <div className="flex flex-col gap-4">
      {tab === 'bots' ? (
        <>
          <AgentBar onManage={onManageAgent} />
          <BotRoster
            bots={rosterFor()}
            onRun={(bot: RosterBotId) => {
              setPicking(bot as BotId);
              setSite('');
            }}
          />
          {runs.length > 0 && (
            <section className="flex flex-col gap-2">
              <h2 className="px-1 text-sm font-semibold text-foreground">{t('ai.bots.recent')}</h2>
              <RunsList runs={runs.slice(0, 3)} onOpen={setOpenId} actions={{ onDelete: (r) => del.remove(r), blockedReason: del.blockedReason }} />
            </section>
          )}
        </>
      ) : (
        <RunsManager runs={runs} onOpen={setOpenId} />
      )}
      {del.dialog}

      <Modal open={picking !== null} onClose={() => setPicking(null)} title={t('ai.bots.pickTitle', { bot: pickingBot?.name ?? '' })}>
        <div className="flex flex-col gap-4">
          <p className="text-sm text-text-secondary">{picking ? t(`ai.bots.pickBody.${picking}`) : ''}</p>
          <Dropdown
            className="w-full"
            ariaLabel={t('ai.bots.pickSite')}
            value={site}
            onChange={setSite}
            disabled={siteOptions.length === 0}
            placeholder={siteOptions.length ? t('ai.bots.pickSite') : t('ai.bots.noSites', { stacks: supportedStacks })}
            options={siteOptions.map((o) => ({ value: o.value, label: o.label }))}
          />
          <div className="flex flex-wrap justify-end gap-2">
            <Button size="sm" onClick={() => setPicking(null)}>
              {t('common.cancel')}
            </Button>
            <Button size="sm" variant="primary" disabled={!site} busy={starting} onClick={() => void start()}>
              {t('ai.bots.run')}
            </Button>
          </div>
        </div>
      </Modal>
    </div>
  );
}
