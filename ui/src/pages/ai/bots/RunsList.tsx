import { useTranslation } from 'react-i18next';
import type { RunRecord } from '@shared/ai-ops';
import { Icon } from '@/components/Icon';
import { InlineMarkdown } from '@/components/Markdown';
import { OverflowMenu } from '@/components/ui/OverflowMenu';
import { botDef } from './bots';
import { BotAvatar, OutcomeLabel, useRelativeTime } from './parts';
import { Empty, Panel } from '@/components/ui/primitives';

export interface RunRowActions {
  onDelete: (run: RunRecord) => void;
  /** Why a run can't be deleted yet (the menu item is disabled with this hint), or null. */
  blockedReason: (run: RunRecord) => string | null;
}

/** Runs in the order given; a row opens the run, its ⋯ menu deletes it. */
export function RunsList({
  runs,
  onOpen,
  actions,
  time = 'ago',
}: {
  runs: RunRecord[];
  onOpen: (id: string) => void;
  actions?: RunRowActions;
  /** 'clock' under a day heading (the day is already said), 'ago' elsewhere. */
  time?: 'ago' | 'clock';
}) {
  const { t, i18n } = useTranslation();
  const ago = useRelativeTime();
  if (runs.length === 0) {
    return <Empty>{t('ai.bots.noRuns')}</Empty>;
  }
  const clock = new Intl.DateTimeFormat(i18n.language, { hour: 'numeric', minute: '2-digit' });
  return (
    <Panel as="ul" flush className="divide-y divide-border">
      {runs.map((run) => {
        const bot = botDef(run.bot);
        const blocked = actions?.blockedReason(run) ?? null;
        return (
          <li key={run.id} className="flex items-center">
            <button
              type="button"
              onClick={() => onOpen(run.id)}
              className="flex min-w-0 flex-1 items-center gap-4 px-4 py-3 text-start transition-colors hover:bg-surface/60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/60"
            >
              <BotAvatar bot={bot} size="sm" />
              <div className="min-w-0 flex-1">
                <p className="text-sm font-medium text-foreground">
                  {bot.name} · <span dir="ltr">{run.hostname}</span>
                </p>
                <p className="mt-0.5 truncate text-xs text-text-muted">
                  {time === 'clock' ? clock.format(run.createdAt) : ago(run.createdAt)}
                  {run.summary && (
                    <>
                      {' · '}
                      <InlineMarkdown text={run.summary} />
                    </>
                  )}
                </p>
              </div>
              <span className="shrink-0 text-sm">
                <OutcomeLabel run={run} />
              </span>
              <Icon name="chevronRight" size={14} className="shrink-0 text-text-muted rtl:rotate-180" />
            </button>
            {actions && (
              // Outside the row button and behind a menu, so a click on the row never deletes.
              <div className="shrink-0 pe-2">
                <OverflowMenu
                  label={t('ai.bots.manage.rowActions')}
                  items={[
                    {
                      id: 'delete',
                      label: t('ai.bots.manage.delete'),
                      icon: 'trash',
                      danger: true,
                      disabled: blocked !== null,
                      hint: blocked ?? undefined,
                      onSelect: () => actions.onDelete(run),
                    },
                  ]}
                />
              </div>
            )}
          </li>
        );
      })}
    </Panel>
  );
}
