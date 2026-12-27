import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Checkbox, IconButton, SearchInput, SegmentedControl } from '@/components/ui/primitives';
import { Icon } from '@/components/Icon';
import { LogMarkerRow, LogRow } from '@/components/logs/LogRow';
import { useNewestPin } from '@/components/logs/use-newest-pin';
import { WholeFileSearch } from '@/components/logs/WholeFileSearch';
import { envkit } from '@/lib/envkit';
import { entryRows, filterLogEntries, markerLine, markerText, type LevelFilter } from '@/lib/log-lines';
import { capLines, mergeLogStreams, perStreamLineBudget } from '@/lib/log-merge';
import { cn } from '@/lib/utils';

export interface CombinedCandidate {
  id: string;
  /** Ids of the same file under another name. */
  also?: string[];
  /** Short name of the file (shown on every row). */
  short: string;
  /** Full label (tooltip, picker). */
  label: string;
  group: 'site' | 'service';
  /** null = the file doesn't exist yet. */
  size: number | null;
}

/**
 * Source colours: label + colour (the Status-Plus-Label rule), never the
 * brand mint, readable in both themes.
 */
const TONES = [
  'text-sky-600 dark:text-sky-300',
  'text-violet-600 dark:text-violet-300',
  'text-amber-700 dark:text-amber-300',
  'text-rose-600 dark:text-rose-300',
  'text-lime-700 dark:text-lime-300',
  'text-orange-600 dark:text-orange-300',
  'text-fuchsia-600 dark:text-fuchsia-300',
  'text-cyan-700 dark:text-cyan-300',
];

/** Most files one combined view follows. */
const MAX_SELECTED = 8;

const storageKey = (site: string) => `envkit.logs.combined.${site}`;

function savedSelection(site: string): string[] | null {
  try {
    const raw = localStorage.getItem(storageKey(site));
    const list = raw ? (JSON.parse(raw) as unknown) : null;
    return Array.isArray(list) ? list.filter((x): x is string => typeof x === 'string') : null;
  } catch {
    return null;
  }
}

/**
 * Several log files in one stream (#143): merged by each entry's timestamp,
 * every row tagged with its file, following live. Untimed lines keep their
 * file order (see lib/log-merge.ts). Memory is capped per file. Following
 * stops while the window is hidden and catches up when it is shown again.
 */
export function CombinedLogView({ site, candidates }: { site: string; candidates: CombinedCandidate[] }) {
  const { t } = useTranslation();
  const [selected, setSelected] = useState<string[]>(() => {
    const saved = savedSelection(site);
    if (saved) return [...new Set(saved.map((id) => candidates.find((c) => c.also?.includes(id))?.id ?? id))];
    return candidates.filter((c) => c.group === 'site' && c.size !== null).slice(0, 3).map((c) => c.id);
  });
  const [picking, setPicking] = useState(false);
  const [searching, setSearching] = useState(false);
  const [query, setQuery] = useState('');
  const [level, setLevel] = useState<LevelFilter>('all');
  const [texts, setTexts] = useState<Record<string, string>>({});
  const [cut, setCut] = useState(false);
  const textsRef = useRef<Record<string, string>>({});
  const bodyRef = useRef<HTMLDivElement>(null);

  // Only ids that still exist, in a stable order (the order decides ties and colours).
  const active = useMemo(() => selected.filter((id) => candidates.some((c) => c.id === id)).slice(0, MAX_SELECTED), [selected, candidates]);
  const activeKey = active.join('\n');
  const budget = perStreamLineBudget(active.length);

  useEffect(() => {
    try {
      localStorage.setItem(storageKey(site), JSON.stringify(selected));
    } catch {
      // storage full / disabled — the selection just isn't remembered
    }
  }, [site, selected]);

  const setText = useCallback((id: string, text: string) => {
    textsRef.current = { ...textsRef.current, [id]: text };
    setTexts(textsRef.current);
  }, []);

  // Load the tails and follow every selected file while the window is visible.
  useEffect(() => {
    const ids = activeKey ? activeKey.split('\n') : [];
    let alive = true;
    // Bumped by every stop: a start whose tails arrive after a newer stop/start is dropped.
    let gen = 0;
    let followed: string[] = [];
    let offAppend: (() => void) | null = null;

    const stop = () => {
      gen++;
      offAppend?.();
      offAppend = null;
      for (const id of followed) void envkit.logs.unfollow(id).catch(() => {});
      followed = [];
    };
    const start = async () => {
      stop();
      const my = gen;
      const tails = await Promise.all(ids.map((id) => envkit.logs.tail(id, budget).catch(() => null)));
      if (!alive || document.hidden || my !== gen) return;
      const next: Record<string, string> = {};
      let anyCut = false;
      ids.forEach((id, i) => {
        const tail = tails[i];
        next[id] = tail?.lines.length ? `${tail.lines.join('\n')}\n` : '';
        if (tail && tail.truncated !== 'none') anyCut = true;
      });
      textsRef.current = next;
      setTexts(next);
      setCut(anyCut);
      offAppend = envkit.logs.onAppend(({ id, chunk, event }) => {
        if (!ids.includes(id)) return;
        const add = event ? markerLine(event) : chunk;
        if (!add) return;
        const prev = textsRef.current[id] ?? '';
        const joined = event && prev && !prev.endsWith('\n') ? `${prev}\n${add}` : prev + add;
        const capped = capLines(joined, budget);
        if (capped.dropped) setCut(true);
        setText(id, capped.text);
      });
      for (const id of ids) {
        followed.push(id);
        void envkit.logs.follow(id).catch(() => {});
      }
    };
    const onVisibility = () => {
      if (document.hidden) stop();
      else void start();
    };
    if (!document.hidden) void start();
    document.addEventListener('visibilitychange', onVisibility);
    return () => {
      alive = false;
      document.removeEventListener('visibilitychange', onVisibility);
      stop();
    };
  }, [activeKey, budget, setText]);

  const merged = useMemo(() => mergeLogStreams(active.map((id) => texts[id] ?? '')), [active, texts]);
  const q = query.trim().toLowerCase();
  const view = useMemo(() => filterLogEntries(merged.entries, { query: q, level, order: 'desc' }), [merged, q, level]);
  const rows = useMemo(() => view.kept.flatMap((e) => entryRows(e).map((l) => ({ ...l, src: e.src }))), [view]);
  // Newest row is first. Stay there while the reader is at the top; don't
  // pull them back if they scrolled down into older lines.
  const pin = useNewestPin(bodyRef, rows, true);

  const tagOf = useMemo(() => {
    const map = active.map((id, i) => {
      const c = candidates.find((x) => x.id === id);
      return { label: c?.short ?? id, title: c?.label ?? id, tone: TONES[i % TONES.length]! };
    });
    return (src: number) => map[src]!;
  }, [active, candidates]);

  const toggle = (id: string) =>
    setSelected((prev) => (prev.includes(id) ? prev.filter((x) => x !== id) : prev.length >= MAX_SELECTED ? prev : [...prev, id]));

  const groups: Array<{ key: 'site' | 'service'; title: string }> = [
    { key: 'site', title: t('logs.combined.siteGroup') },
    { key: 'service', title: t('logs.combined.serviceGroup') },
  ];

  return (
    <div className="flex flex-col">
      <div className="flex flex-wrap items-center gap-2 border-t border-border/60 px-4 py-3">
        <Button size="sm" variant="outline" aria-expanded={picking} onClick={() => setPicking((v) => !v)}>
          <Icon name="layers" size={13} aria-hidden />
          {t('logs.combined.pick', { count: active.length })}
        </Button>
        <div className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1">
          {active.map((id, i) => {
            const tag = tagOf(i);
            return (
              <span key={id} title={tag.title} className={cn('flex min-w-0 items-center gap-1 text-2xs', tag.tone)}>
                <span aria-hidden className="size-1.5 rounded-full bg-current" />
                <bdi className="max-w-40 truncate font-mono">{tag.label}</bdi>
              </span>
            );
          })}
        </div>
        <SearchInput
          wrapperClassName="ms-auto min-w-[10rem] flex-1 sm:max-w-xs"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder={t('logs.filterPlaceholder')}
          aria-label={t('logs.filterPlaceholder')}
        />
        <SegmentedControl
          aria-label={t('logs.levelLabel')}
          value={level}
          onChange={setLevel}
          options={[
            { value: 'all', label: t('logs.levelAll') },
            { value: 'error', label: t('logs.levelErrors') },
            { value: 'warn', label: t('logs.levelWarnings') },
          ]}
        />
        <IconButton
          size="sm"
          label={t('logs.search.actionMany')}
          title={t('logs.search.actionMany')}
          aria-pressed={searching}
          disabled={active.length === 0}
          onClick={() => setSearching((v) => !v)}
        >
          <Icon name="search" size={14} />
        </IconButton>
      </div>

      {picking && (
        <div className="grid gap-4 border-t border-border/60 bg-background/30 px-4 py-3 sm:grid-cols-2">
          <p className="text-xs text-text-muted sm:col-span-2">{t('logs.combined.pickHint', { max: MAX_SELECTED })}</p>
          {groups.map((g) => {
            const list = candidates.filter((c) => c.group === g.key);
            if (list.length === 0) return null;
            return (
              <fieldset key={g.key} className="flex min-w-0 flex-col gap-1">
                <legend className="mb-1 text-xs font-medium text-text-secondary">{g.title}</legend>
                {list.map((c) => {
                  const on = selected.includes(c.id);
                  return (
                    <label key={c.id} className="flex min-w-0 cursor-pointer items-center gap-2 rounded-md px-1.5 py-1 text-xs hover:bg-surface/60" title={c.label}>
                      <Checkbox checked={on} disabled={!on && selected.length >= MAX_SELECTED} onChange={() => toggle(c.id)} />
                      <bdi className="min-w-0 truncate font-mono text-text-secondary">{c.short}</bdi>
                      {c.size === null && <span className="shrink-0 text-2xs text-text-muted">{t('logs.combined.notYet')}</span>}
                    </label>
                  );
                })}
              </fieldset>
            );
          })}
        </div>
      )}

      {searching && active.length > 0 && (
        <WholeFileSearch
          sources={active.map((id, i) => ({ id, label: tagOf(i).label, tone: tagOf(i).tone }))}
          onClose={() => setSearching(false)}
        />
      )}

      <div className="relative">
        <div
          ref={bodyRef}
          dir="ltr"
          role="log"
          aria-label={t('logs.combined.title')}
          onScroll={(e) => pin.onScroll(e.currentTarget)}
          className="h-[min(56vh,32rem)] overflow-auto border-t border-border/60 bg-background py-2 font-mono text-xs leading-relaxed [contain:strict]"
        >
          {active.length > 0 && cut && (
            <p role="note" className="mx-3 mb-1 flex items-center gap-2 rounded-md bg-surface-raised/50 px-2.5 py-1.5 font-sans text-2xs text-text-muted ring-1 ring-inset ring-border">
              <Icon name="clock" size={12} className="shrink-0" aria-hidden />
              {t('logs.combined.capNote', { count: budget })}
            </p>
          )}
          {active.length === 0 ? (
            <div className="flex h-full flex-col items-center justify-center gap-2 font-sans text-text-muted">
              <Icon name="layers" size={22} className="opacity-50" />
              <span className="text-sm">{t('logs.combined.none')}</span>
            </div>
          ) : rows.length === 0 ? (
            <div className="flex h-full flex-col items-center justify-center gap-2 font-sans text-text-muted">
              <Icon name="log" size={22} className="opacity-50" />
              <span className="text-sm">{q || level !== 'all' ? t('logs.noMatch') : t('siteDetail.overview.logEmpty')}</span>
            </div>
          ) : (
            rows.map((l) =>
              l.marker ? (
                <LogMarkerRow key={l.n} n={l.n} text={`${tagOf(l.src).label}: ${markerText(t, l.marker)}`} />
              ) : (
                <LogRow key={l.n} n={l.n} text={l.text} level={l.level} q={q} cont={l.cont} tag={tagOf(l.src)} />
              ),
            )
          )}
        </div>
        {!pin.pinned && rows.length > 0 && (
          <button
            type="button"
            onClick={pin.stick}
            className="absolute bottom-4 left-1/2 flex -translate-x-1/2 items-center gap-1.5 rounded-full bg-surface px-3.5 py-1.5 text-xs font-medium text-primary shadow-lg ring-1 ring-primary/40 transition-colors hover:bg-primary/10 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
          >
            <Icon name="arrowUp" size={13} />
            {t('logs.jumpToLatest')}
          </button>
        )}
      </div>
    </div>
  );
}
