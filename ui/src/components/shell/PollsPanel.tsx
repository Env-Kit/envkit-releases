import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { PollItem } from '@shared/ipc';
import { Icon } from '@/components/Icon';
import { Badge, Button } from '@/components/ui/primitives';
import { envkit } from '@/lib/envkit';
import { useStore } from '@/lib/store';
import { telemetryOffKey } from '@/lib/telemetry-off-note';
import { usePrefersReducedMotion } from '@/lib/use-prefers-reduced-motion';
import { useVisibilityPausedInterval } from '@/lib/use-visibility-paused-interval';
import {
  applyVote,
  diffPolls,
  hasPollChanges,
  readPollsCollapsed,
  readPollsSeen,
  snapshotOf,
  withPollSeen,
  writePollsCollapsed,
  writePollsSeen,
  type PollsSnapshot,
} from '@/lib/polls-model';
import { cn } from '@/lib/utils';

/** Re-fetch every 2 minutes, and only while the window is visible. */
const REFRESH_MS = 2 * 60 * 1000;
/** How long both vote buttons of a poll rest after a vote. */
const VOTE_COOLDOWN_MS = 3000;

type NoteKind = 'telemetryOff' | 'voteFailed' | 'removed';

/**
 * The EnvKit team's polls on the inline-end edge of the window (right in LTR,
 * left in RTL: it is the last child of the shell's flex row). Open by default,
 * collapses to a slim rail; not rendered at all while there are no active polls.
 * Owns its own state (no store read), so the memoized Shell doesn't re-render it
 * on the status tick.
 *
 * Both layers (rail and panel) stay mounted so the width change can animate:
 * the hidden one is `inert` and faded out. The width transition runs once per
 * click, never in a loop; everything else is transform/opacity (globals.css,
 * "Polls side panel"), and all of it is off under reduced motion / Reduce
 * visual effects.
 */
export function PollsPanel() {
  const { t } = useTranslation();
  const { config } = useStore();
  const listId = useId();
  const reduced = usePrefersReducedMotion();
  const [polls, setPolls] = useState<PollItem[]>([]);
  const [canVote, setCanVote] = useState(true);
  const [collapsed, setCollapsed] = useState<boolean>(() => readPollsCollapsed());
  const [note, setNote] = useState<NoteKind | null>(null);
  // Ids that just arrived or moved: they settle in with a brief tint once.
  const [flash, setFlash] = useState<ReadonlySet<string>>(() => new Set());
  // Collapsed while something new arrived: the rail shows a dot until opened.
  const [unseen, setUnseen] = useState(false);
  const [countBump, setCountBump] = useState(0);
  // Bumped on every expand so the cards stagger in again.
  const [openCount, setOpenCount] = useState(0);

  const seenRef = useRef<PollsSnapshot>(readPollsSeen());
  const collapsedRef = useRef(collapsed);
  collapsedRef.current = collapsed;
  const reducedRef = useRef(reduced);
  reducedRef.current = reduced;
  const pollsRef = useRef(polls);
  pollsRef.current = polls;
  const pendingRef = useRef(new Set<string>());
  const notifiedRef = useRef('');

  const markSeen = useCallback((list: PollItem[]) => {
    const diff = diffPolls(seenRef.current, list);
    if (!reducedRef.current && hasPollChanges(diff)) {
      setFlash(new Set([...diff.newIds, ...diff.changedIds]));
    }
    seenRef.current = snapshotOf(list);
    writePollsSeen(seenRef.current);
    notifiedRef.current = '';
  }, []);

  const refresh = useCallback(async () => {
    let res;
    try {
      res = await envkit.polls.list();
    } catch {
      return;
    }
    if (!res.ok) {
      // Sending turned off in Settings: the panel goes (it shows only with polls).
      if (res.reason === 'telemetry_off') setPolls([]);
      return; // offline: keep the last list
    }
    // A vote still in flight keeps its optimistic row.
    const list = res.polls.map((p) =>
      pendingRef.current.has(p.id) ? (pollsRef.current.find((q) => q.id === p.id) ?? p) : p,
    );
    setPolls(list);
    setCanVote(res.canVote);
    const diff = diffPolls(seenRef.current, list);
    if (!collapsedRef.current) {
      markSeen(list);
    } else if (hasPollChanges(diff)) {
      // Bump the rail once per distinct change, not on every refresh.
      const key = JSON.stringify(diff);
      if (key !== notifiedRef.current) {
        notifiedRef.current = key;
        setUnseen(true);
        if (!reducedRef.current) setCountBump((n) => n + 1);
      }
    } else {
      setUnseen(false);
    }
  }, [markSeen]);

  useEffect(() => {
    if (!document.hidden) void refresh();
  }, [refresh]);
  // Paused entirely while hidden; refreshes once on becoming visible.
  useVisibilityPausedInterval(() => void refresh(), REFRESH_MS);

  const toggle = useCallback(() => {
    const next = !collapsedRef.current;
    setCollapsed(next);
    writePollsCollapsed(next);
    if (!next) {
      setUnseen(false);
      setOpenCount((n) => n + 1);
      markSeen(pollsRef.current);
    }
  }, [markSeen]);

  const replace = (poll: PollItem) =>
    setPolls((list) => list.map((p) => (p.id === poll.id ? poll : p)));

  const vote = async (poll: PollItem, pressed: 1 | -1) => {
    if (!canVote) {
      setNote('telemetryOff');
      return;
    }
    if (pendingRef.current.has(poll.id)) return;
    const optimistic = applyVote(poll, pressed);
    pendingRef.current.add(poll.id);
    replace(optimistic);
    let res;
    try {
      res = await envkit.polls.vote(poll.id, optimistic.myVote);
    } catch {
      res = { ok: false as const, reason: 'network' as const };
    } finally {
      pendingRef.current.delete(poll.id);
    }
    if (res.ok) {
      replace(res.poll);
      seenRef.current = withPollSeen(seenRef.current, res.poll);
      writePollsSeen(seenRef.current);
      setNote((n) => (n === 'voteFailed' ? null : n));
      return;
    }
    if (res.reason === 'not_found') {
      setPolls((list) => list.filter((p) => p.id !== poll.id));
      setNote('removed');
      return;
    }
    replace(poll);
    if (res.reason === 'telemetry_off') {
      setCanVote(false);
      setNote('telemetryOff');
    } else {
      setNote('voteFailed');
    }
  };

  const clearFlash = (id: string) =>
    setFlash((prev) => {
      if (!prev.has(id)) return prev;
      const next = new Set(prev);
      next.delete(id);
      return next;
    });

  if (polls.length === 0) return null;

  return (
    <aside
      aria-labelledby={`${listId}-title`}
      data-collapsed={collapsed || undefined}
      className="polls-aside app-chrome relative shrink-0 overflow-hidden border-s border-border"
    >
      {/* Collapsed rail */}
      <div
        inert={!collapsed}
        className={cn(
          'polls-layer absolute inset-y-0 start-0 flex w-11 flex-col items-center pt-3',
          !collapsed && 'polls-layer-off',
        )}
      >
        <button
          type="button"
          onClick={toggle}
          aria-expanded={false}
          aria-label={t('polls.expand', { count: polls.length })}
          title={t('polls.expand', { count: polls.length })}
          className="group flex flex-col items-center gap-2.5 rounded-xl px-1.5 py-2 transition-colors hover:bg-surface/80 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
        >
          <span className="relative">
            <Icon name="vote" size={16} className="text-text-secondary group-hover:text-foreground" />
            {unseen && <span className="poll-dot" aria-hidden />}
          </span>
          <Badge key={countBump} count tone={unseen ? 'accent' : 'neutral'} className={cn(countBump > 0 && 'poll-count-in')}>
            {polls.length}
          </Badge>
          <span className="poll-rail-label text-2xs font-medium tracking-wide text-text-muted transition-colors group-hover:text-foreground">
            {t('polls.title')}
          </span>
          {unseen && <span className="sr-only">{t('polls.newHint')}</span>}
        </button>
      </div>

      {/* Open panel: fixed width, so it doesn't reflow while the aside animates. */}
      <div
        inert={collapsed}
        className={cn(
          'polls-layer absolute inset-y-0 start-0 flex w-[288px] flex-col bg-background',
          collapsed && 'polls-layer-off',
        )}
      >
        <div className="flex items-start gap-3 px-4 pb-3 pt-4">
          <Icon name="vote" size={16} className="mt-0.5 shrink-0 text-text-secondary" />
          <div className="min-w-0 flex-1">
            <h2 id={`${listId}-title`} className="flex items-center gap-2 text-sm font-semibold tracking-tight">
              {t('polls.title')}
<Badge count tone="neutral">
                {polls.length}
              </Badge>
            </h2>
            <p className="mt-0.5 text-xs leading-relaxed text-text-muted">{t('polls.subtitle')}</p>
          </div>
          <button
            type="button"
            onClick={toggle}
            aria-label={t('polls.collapse')}
            title={t('polls.collapse')}
            aria-expanded
            aria-controls={listId}
            className="-me-1 grid size-7 shrink-0 place-items-center rounded-lg text-text-muted transition-colors hover:bg-surface hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
          >
            <Icon name="chevronRight" size={14} className="rtl:-scale-x-100" />
          </button>
        </div>

        {note && (
          <div
            role="status"
            className="mx-3 mb-2 flex items-start gap-2.5 rounded-lg border border-border bg-surface px-3 py-2.5 text-xs leading-relaxed text-text-secondary"
          >
            <Icon name="shield" size={14} className="mt-px shrink-0 text-text-muted" />
            <span className="min-w-0 flex-1">
              {t(note === 'telemetryOff' ? telemetryOffKey('polls.telemetryOff', config?.general) : `polls.${note}`)}
            </span>
            <button
              type="button"
              onClick={() => setNote(null)}
              aria-label={t('polls.dismiss')}
              className="-me-1 shrink-0 rounded p-0.5 text-text-muted hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
            >
              <Icon name="dismiss" size={12} />
            </button>
          </div>
        )}

        <ul id={listId} key={openCount} className="polls-list flex min-h-0 flex-1 flex-col gap-2.5 overflow-y-auto ps-3 pe-2 pb-3">
          {polls.map((p) => (
            <PollCard
              key={p.id}
              poll={p}
              flash={flash.has(p.id)}
              onFlashEnd={() => clearFlash(p.id)}
              onVote={(v) => void vote(p, v)}
            />
          ))}
        </ul>

        <div className="border-t border-border/70 px-4 py-2.5">
          <p className="flex items-center gap-1.5 text-2xs text-text-muted">
            <Icon name="shield" size={12} className="shrink-0" />
            {t('polls.oneVote')}
          </p>
        </div>
      </div>
    </aside>
  );
}

function PollCard({
  poll,
  flash,
  onFlashEnd,
  onVote,
}: {
  poll: PollItem;
  flash: boolean;
  onFlashEnd: () => void;
  onVote: (pressed: 1 | -1) => void;
}) {
  const { t } = useTranslation();
  const bodyRef = useRef<HTMLParagraphElement>(null);
  const [expanded, setExpanded] = useState(false);
  const [overflows, setOverflows] = useState(false);
  // After a vote both buttons rest for a few seconds, so repeated clicks
  // can't flood the server (it also caps a device at 30 votes a minute).
  const [cooling, setCooling] = useState(false);
  const coolTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEffect(() => () => clearTimeout(coolTimer.current), []);
  const press = (v: 1 | -1) => {
    if (cooling) return;
    setCooling(true);
    coolTimer.current = setTimeout(() => setCooling(false), VOTE_COOLDOWN_MS);
    onVote(v);
  };
  const total = poll.up + poll.down;
  const agreePct = total > 0 ? Math.round((poll.up / total) * 100) : 0;

  useLayoutEffect(() => {
    const el = bodyRef.current;
    if (!el || expanded) return;
    setOverflows(el.scrollHeight > el.clientHeight + 1);
  }, [poll.body, expanded]);

  return (
    <li
      className={cn('poll-card', flash && 'poll-flash')}
      onAnimationEnd={(e) => {
        if (e.animationName === 'poll-tint') onFlashEnd();
      }}
    >
      {/* Server text: its own direction, whatever the UI language. */}
      <p dir="auto" className="break-words text-sm font-semibold leading-snug tracking-tight">
        {poll.title}
      </p>
      {poll.body && (
        <>
          <p
            ref={bodyRef}
            dir="auto"
            className={cn(
              'mt-1.5 whitespace-pre-line break-words text-xs leading-relaxed text-text-secondary',
              !expanded && 'line-clamp-3',
            )}
          >
            {poll.body}
          </p>
          {(overflows || expanded) && (
            <Button variant="link" size="sm" className="mt-1 self-start" onClick={() => setExpanded((v) => !v)} aria-expanded={expanded}>
              {expanded ? t('polls.showLess') : t('polls.showMore')}
            </Button>
          )}
        </>
      )}

      {/* Result: agree vs disagree, as a split bar with both shares. */}
      <div className="poll-result mt-3" aria-hidden>
        <div className="poll-split">
          <span className="poll-split-up" style={{ flexGrow: total > 0 ? poll.up : 0 }} />
          <span className="poll-split-down" style={{ flexGrow: total > 0 ? poll.down : 0 }} />
          {total === 0 && <span className="poll-split-empty" />}
        </div>
        <div className="mt-1.5 flex items-center justify-between text-2xs font-medium tabular-nums">
          {total > 0 ? (
            <>
              <span className="text-text-secondary">{agreePct}%</span>
              <span className="text-text-muted">{100 - agreePct}%</span>
            </>
          ) : (
            <span className="text-text-muted">{t('polls.noVotes')}</span>
          )}
        </div>
      </div>

      <div className="mt-2.5 flex items-center gap-1.5" role="group" aria-label={poll.title}>
        <VoteButton
          kind="up"
          count={poll.up}
          pressed={poll.myVote === 1}
          disabled={cooling}
          label={t('polls.agreeCount', { count: poll.up })}
          onClick={() => press(1)}
        />
        <VoteButton
          kind="down"
          count={poll.down}
          pressed={poll.myVote === -1}
          disabled={cooling}
          label={t('polls.disagreeCount', { count: poll.down })}
          onClick={() => press(-1)}
        />
      </div>
    </li>
  );
}

function VoteButton({
  kind,
  count,
  pressed,
  disabled,
  label,
  onClick,
}: {
  kind: 'up' | 'down';
  count: number;
  pressed: boolean;
  disabled: boolean;
  label: string;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      disabled={disabled}
      aria-pressed={pressed}
      aria-label={label}
      title={label}
      data-kind={kind}
      className="poll-vote focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
    >
      <Icon name={kind === 'up' ? 'thumbsUp' : 'thumbsDown'} size={14} />
      <span className="tabular-nums">{count}</span>
    </button>
  );
}
