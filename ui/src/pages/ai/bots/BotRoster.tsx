import { useTranslation } from 'react-i18next';
import { Button, Panel } from '@/components/ui/primitives';
import { BotAvatar } from './parts';
import type { BotDef, RosterBotId } from './bots';

/**
 * The bot team as a plain list: face, name, one line on what it does, Run.
 * Bots that aren't ready yet collapse into one quiet line underneath.
 */
export function BotRoster({
  bots,
  onRun,
  hintFor,
  busy,
}: {
  bots: BotDef[];
  onRun: (bot: RosterBotId) => void;
  /** Optional per-bot line that replaces the description (site context). */
  hintFor?: (bot: BotDef) => string | null;
  busy?: RosterBotId | null;
}) {
  const { t } = useTranslation();
  const ready = bots.filter((b) => !b.soon);
  const soon = bots.filter((b) => b.soon);

  return (
    <div className="flex flex-col gap-3">
      <Panel as="ul" flush className="divide-y divide-border">
        {ready.map((bot) => (
          <li key={bot.id} className="flex items-center gap-4 px-4 py-3.5">
            <BotAvatar bot={bot} />
            <div className="min-w-0 flex-1">
              <p className="text-sm font-semibold text-foreground">{bot.name}</p>
              <p className="mt-0.5 text-sm text-text-secondary">{hintFor?.(bot) ?? t(`ai.bots.desc.${bot.id}`)}</p>
            </div>
            <Button size="sm" busy={busy === bot.id} disabled={Boolean(busy)} onClick={() => onRun(bot.id)}>
              {t('ai.bots.run')}
            </Button>
          </li>
        ))}
      </Panel>
      {soon.length > 0 && (
        <p className="px-1 text-xs text-text-muted">{t('ai.bots.comingSoon', { names: soon.map((b) => b.name).join(' · ') })}</p>
      )}
    </div>
  );
}
