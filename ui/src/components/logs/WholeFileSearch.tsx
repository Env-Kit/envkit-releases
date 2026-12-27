import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Checkbox, IconButton, ProgressBar, SearchInput } from '@/components/ui/primitives';
import { Icon } from '@/components/Icon';
import { LogRow } from '@/components/logs/LogRow';
import { envkit } from '@/lib/envkit';
import { formatBytes, lineLevel } from '@/lib/log-lines';
import { stripAnsi } from '@shared/log-parse';
import { prettifyError } from '@/lib/pretty-error';
import { cn } from '@/lib/utils';
import type { LogRange, LogSearchHit, LogSearchResult } from '@shared/ipc';

/** Bytes loaded on each side of a hit, and per "load earlier/later". */
const CONTEXT_BYTES = 16 * 1024;
const MORE_BYTES = 32 * 1024;
/** Context lines kept in memory; loading more drops lines from the far side. */
const MAX_CONTEXT_LINES = 4000;

export interface SearchSource {
  id: string;
  /** Short name shown on each hit (the file). */
  label: string;
  /** Combined view: the source's tag colour (text class). */
  tone?: string;
}

type Line = LogRange['lines'][number];

/**
 * "Search whole file" (#143): unlike the filter box, which only sees the lines
 * already loaded, this streams every selected file from disk in the main
 * process (on a worker thread) and lists the matching entries; a hit opens the
 * file around it, with more loadable on either side.
 */
export function WholeFileSearch({
  sources,
  onClose,
  onShowInViewer,
}: {
  sources: SearchSource[];
  onClose: () => void;
  /** Logs viewer v2: open the hit as an expanded entry in the table. */
  onShowInViewer?: (hit: LogSearchHit) => void;
}) {
  const { t } = useTranslation();
  const [query, setQuery] = useState('');
  const [regex, setRegex] = useState(false);
  const [caseSensitive, setCaseSensitive] = useState(false);
  const [running, setRunning] = useState<string | null>(null);
  const [progress, setProgress] = useState<{ scanned: number; total: number } | null>(null);
  const [result, setResult] = useState<LogSearchResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState<{ hit: LogSearchHit; start: number; end: number; size: number; lines: Line[]; loading: boolean } | null>(null);
  const runningRef = useRef<string | null>(null);
  const [jump, setJump] = useState(0);
  const ids = sources.map((s) => s.id);
  const idsKey = ids.join('\n');

  const cancel = useCallback(() => {
    const id = runningRef.current;
    if (id) void envkit.logs.cancelSearch(id);
  }, []);

  // Stop a running search when the panel closes or the files change.
  useEffect(() => cancel, [cancel]);
  useEffect(() => {
    cancel();
    setResult(null);
    setOpen(null);
  }, [idsKey, cancel]);

  const run = async () => {
    if (!query.trim() || ids.length === 0) return;
    cancel();
    const searchId = crypto.randomUUID();
    runningRef.current = searchId;
    setRunning(searchId);
    setError(null);
    setResult(null);
    setOpen(null);
    setProgress({ scanned: 0, total: 0 });
    const off = envkit.logs.onSearchProgress((p) => {
      if (p.searchId === searchId) setProgress({ scanned: p.scannedBytes, total: p.totalBytes });
    });
    try {
      const r = await envkit.logs.search(searchId, ids, { query, regex, caseSensitive });
      if (runningRef.current === searchId) setResult(r);
    } catch (err) {
      if (runningRef.current === searchId) setError(prettifyError(err));
    } finally {
      off();
      if (runningRef.current === searchId) {
        runningRef.current = null;
        setRunning(null);
        setProgress(null);
      }
    }
  };

  const openHit = async (hit: LogSearchHit) => {
    setOpen({ hit, start: hit.offset, end: hit.offset, size: 0, lines: [], loading: true });
    try {
      const r = await envkit.logs.readRange(hit.id, hit.offset, CONTEXT_BYTES, CONTEXT_BYTES + hit.length);
      setOpen({ hit, start: r.start, end: r.end, size: r.size, lines: r.lines, loading: false });
      setJump((j) => j + 1);
    } catch (err) {
      setError(prettifyError(err));
      setOpen(null);
    }
  };

  const loadMore = async (dir: 'earlier' | 'later') => {
    if (!open || open.loading) return;
    const cur = open;
    setOpen({ ...cur, loading: true });
    try {
      const r =
        dir === 'earlier'
          ? await envkit.logs.readRange(cur.hit.id, cur.start, MORE_BYTES, 0)
          : await envkit.logs.readRange(cur.hit.id, cur.end, 0, MORE_BYTES);
      if (dir === 'earlier') {
        const fresh = r.lines.filter((l) => l.offset < cur.start);
        let lines = [...fresh, ...cur.lines];
        let end = cur.end;
        if (lines.length > MAX_CONTEXT_LINES) {
          // Drop from the far (later) end; "load later" resumes at the first dropped line.
          end = lines[MAX_CONTEXT_LINES]!.offset;
          lines = lines.slice(0, MAX_CONTEXT_LINES);
        }
        setOpen({ ...cur, lines, start: fresh.length ? fresh[0]!.offset : cur.start, end, size: r.size || cur.size, loading: false });
      } else {
        const fresh = r.lines.filter((l) => l.offset >= cur.end);
        let lines = [...cur.lines, ...fresh];
        if (lines.length > MAX_CONTEXT_LINES) lines = lines.slice(lines.length - MAX_CONTEXT_LINES);
        setOpen({ ...cur, lines, start: lines[0]?.offset ?? cur.start, end: fresh.length ? r.end : cur.end, size: r.size || cur.size, loading: false });
      }
    } catch (err) {
      setError(prettifyError(err));
      setOpen({ ...cur, loading: false });
    }
  };

  const sourceOf = (id: string) => sources.find((s) => s.id === id);
  const highlightQ = regex || caseSensitive ? '' : query.trim().toLowerCase();
  const pct = progress && progress.total > 0 ? Math.min(100, Math.round((progress.scanned / progress.total) * 100)) : 0;

  // Centre the hit once when it opens — not again when more context loads.
  const firstHitRow = useRef<HTMLDivElement>(null);
  const contextRef = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const row = firstHitRow.current;
    const box = contextRef.current;
    // Inside the context box only: scrollIntoView would also scroll the page.
    if (jump > 0 && row && box) box.scrollTop = Math.max(0, row.offsetTop - box.clientHeight / 2);
  }, [jump]);

  return (
    <div className="flex flex-col border-t border-border/60 bg-background/30" role="region" aria-label={t('logs.search.title')}>
      <form
        className="flex flex-wrap items-center gap-2 px-4 py-2"
        onSubmit={(e) => {
          e.preventDefault();
          void run();
        }}
      >
        <SearchInput
          wrapperClassName="min-w-48 flex-1"
          dir="ltr"
          value={query}
          spellCheck={false}
          autoFocus
          onChange={(e) => setQuery(e.target.value)}
          placeholder={t('logs.search.placeholder')}
          aria-label={t('logs.search.placeholder')}
          className={cn(regex && 'font-mono')}
        />
        <label className="flex cursor-pointer items-center gap-1.5 text-xs text-text-secondary">
          <Checkbox checked={regex} onChange={(e) => setRegex(e.target.checked)} />
          {t('logs.search.regex')}
        </label>
        <label className="flex cursor-pointer items-center gap-1.5 text-xs text-text-secondary">
          <Checkbox checked={caseSensitive} onChange={(e) => setCaseSensitive(e.target.checked)} />
          {t('logs.search.caseSensitive')}
        </label>
        {running ? (
          <Button size="sm" type="button" variant="danger" onClick={cancel}>
            <Icon name="stop" size={13} aria-hidden />
            {t('logs.search.cancel')}
          </Button>
        ) : (
          <Button size="sm" type="submit" variant="primary" disabled={!query.trim() || ids.length === 0}>
            {t('logs.search.run')}
          </Button>
        )}
        <IconButton size="sm" type="button" label={t('logs.search.close')} onClick={onClose}>
          <Icon name="dismiss" size={14} />
        </IconButton>
      </form>

      {running && progress && (
        <div className="flex items-center gap-3 px-4 pb-2 text-2xs text-text-muted" role="status">
          <ProgressBar percent={pct} indeterminate={progress.total === 0} className="max-w-xs flex-1" />
          <span className="tabular-nums">{t('logs.search.progress', { scanned: formatBytes(progress.scanned), total: formatBytes(progress.total) })}</span>
        </div>
      )}
      {!running && !result && !error && <p className="px-4 pb-2 text-2xs text-text-muted">{t('logs.search.hint')}</p>}
      {error && (
        <p className="px-4 pb-2 text-xs text-danger" role="alert">
          {error}
        </p>
      )}

      {result && !open && (
        <div className="flex max-h-[min(40vh,22rem)] flex-col overflow-y-auto border-t border-border/60">
          <p className="sticky top-0 bg-background/95 px-4 py-1.5 text-2xs text-text-muted" role="status">
            {result.hits.length === 0
              ? t('logs.search.noResults', { size: formatBytes(result.scannedBytes) })
              : t('logs.search.resultsCount', { count: result.hits.length, size: formatBytes(result.scannedBytes) })}
            {result.truncated && <> · {t('logs.search.resultsTruncated', { count: result.hits.length })}</>}
            {result.cancelled && <> · {t('logs.search.cancelled')}</>}
          </p>
          <ul className="flex flex-col">
            {result.hits.map((hit) => {
              const src = sourceOf(hit.id);
              const preview = stripAnsi(hit.text).split('\n').slice(0, 3).join('\n');
              return (
                <li key={`${hit.id}:${hit.offset}`}>
                  <button
                    type="button"
                    onClick={() => void openHit(hit)}
                    className="flex w-full flex-col gap-0.5 px-4 py-1.5 text-start transition-colors hover:bg-surface/70 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/60"
                  >
                    <span className="flex items-center gap-2 text-2xs text-text-muted">
                      {sources.length > 1 && src && (
                        <span className={cn('flex min-w-0 items-center gap-1', src.tone ?? 'text-text-secondary')}>
                          <span aria-hidden className="size-1.5 rounded-full bg-current" />
                          <bdi className="truncate font-mono">{src.label}</bdi>
                        </span>
                      )}
                      <span className="tabular-nums">{t('logs.search.line', { line: hit.line })}</span>
                    </span>
                    <span dir="ltr" className={cn('line-clamp-3 whitespace-pre-wrap text-start font-mono text-xs [overflow-wrap:anywhere]', lineLevel(preview) === 'error' ? 'text-foreground' : 'text-text-secondary')}>
                      {preview}
                      {hit.clipped && ' …'}
                    </span>
                  </button>
                </li>
              );
            })}
          </ul>
        </div>
      )}

      {open && (
        <div className="flex flex-col border-t border-border/60">
          <div className="flex flex-wrap items-center gap-2 px-4 py-1.5 text-2xs text-text-muted">
            <Button size="sm" variant="ghost" onClick={() => setOpen(null)}>
              <Icon name="chevronLeft" size={13} className="rtl:rotate-180" aria-hidden />
              {t('logs.search.back')}
            </Button>
            <span className="min-w-0 truncate">
              <bdi className="font-mono">{sourceOf(open.hit.id)?.label ?? ''}</bdi> · {t('logs.search.line', { line: open.hit.line })}
            </span>
            <span className="ms-auto flex items-center gap-1">
              {onShowInViewer && (
                <Button size="sm" variant="outline" onClick={() => onShowInViewer(open.hit)}>
                  {t('logs.v2.showInViewer')}
                </Button>
              )}
              <Button size="sm" variant="ghost" disabled={open.loading || open.start <= 0} onClick={() => void loadMore('earlier')}>
                {t('logs.search.loadEarlier')}
              </Button>
              <Button size="sm" variant="ghost" disabled={open.loading || (open.size > 0 && open.end >= open.size)} onClick={() => void loadMore('later')}>
                {t('logs.search.loadLater')}
              </Button>
            </span>
          </div>
          <div ref={contextRef} dir="ltr" className="relative max-h-[min(50vh,26rem)] overflow-y-auto bg-background py-2 font-mono text-xs leading-5">
            {open.lines.map((l, i) => {
              const text = stripAnsi(l.text);
              const inHit = l.offset >= open.hit.offset && l.offset < open.hit.offset + Math.max(1, open.hit.length);
              const isFirst = l.offset === open.hit.offset;
              return (
                <div key={l.offset} ref={isFirst ? firstHitRow : undefined}>
                  <LogRow n={i + 1} text={text} level={lineLevel(text)} q={highlightQ} highlighted={inHit} />
                </div>
              );
            })}
          </div>
        </div>
      )}
    </div>
  );
}
