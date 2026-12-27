/**
 * The combined log view (#143): several log files shown as one stream, ordered
 * by each entry's timestamp and tagged with the file it came from.
 *
 * Every stream is first grouped into whole entries (a timestamped head line
 * plus its stack frames — `groupLogEntries`, the same rules as the single-file
 * view), then the streams are merged entry by entry:
 *
 * - entries are compared by their head line's timestamp;
 * - an entry without a parseable timestamp (lines before the first stamp, a
 *   log that has none, a continuity marker) is never given an invented time:
 *   it is emitted as soon as it reaches the head of its stream, so it stays
 *   right after the entry that preceded it in its own file;
 * - within one file the order is always file order (the merge is stable), and
 *   on equal timestamps the earlier-listed file goes first.
 *
 * Mixed time zones are read per line (see shared/log-entry.ts timestampMs):
 * an explicit zone is honoured, a zone-less stamp is local time.
 */
import { lineTimestampMs } from '@shared/log-entry';
import { groupLogEntries, type LogEntry, type LogLine } from './log-lines';

export interface MergedLine extends LogLine {
  /** Index of the stream (selected file) the line came from. */
  src: number;
}

export interface MergedEntry extends LogEntry {
  lines: MergedLine[];
  src: number;
  /** Epoch ms of the head line, or null when it has none. */
  ts: number | null;
}

/** Lines the combined view keeps in memory across all its files. */
export const MAX_COMBINED_LINES = 6000;

/**
 * One candidate per file: "newest laravel.log" and the file it means now are the same lines, so
 * only the first stays. `also` holds the ids it stands for (a saved selection may name them).
 */
export function oncePerFile<T extends { id: string; path?: string; logical?: boolean }>(sources: T[]): { source: T; also: string[] }[] {
  const newest = new Map(sources.filter((s) => s.logical && s.path).map((s) => [s.path, s]));
  return sources
    .filter((s) => s.logical || !newest.has(s.path))
    .map((s) => ({ source: s, also: s.logical ? sources.filter((o) => !o.logical && newest.get(o.path) === s).map((o) => o.id) : [] }));
}

/** Keep only the last `max` lines of `text` (same string back when nothing was dropped). */
export function capLines(text: string, max: number): { text: string; dropped: boolean } {
  let idx = text.endsWith('\n') ? text.length - 1 : text.length;
  let cut = -1;
  for (let i = 0; i < max; i++) {
    idx = text.lastIndexOf('\n', idx - 1);
    if (idx < 0) return { text, dropped: false };
    cut = idx;
  }
  return { text: text.slice(cut + 1), dropped: true };
}

/** Per-file line budget so the whole combined buffer stays under {@link MAX_COMBINED_LINES}. */
export function perStreamLineBudget(streams: number): number {
  return Math.max(200, Math.floor(MAX_COMBINED_LINES / Math.max(1, streams)));
}

function streamEntries(text: string, src: number): MergedEntry[] {
  const raw = text.split('\n');
  if (raw.length && raw[raw.length - 1] === '') raw.pop();
  return groupLogEntries(raw).entries.map((e) => ({
    ...e,
    src,
    lines: e.lines.map((l) => ({ ...l, src })),
    ts: e.marker || !e.headed ? null : lineTimestampMs(e.lines[0]!.text),
  }));
}

/**
 * Merge the text of several log files into one entry list (see the module
 * comment for the ordering rules). Rows are renumbered 1…N in merged order so
 * `n` stays a unique, stable key. `total` counts log lines (not markers).
 */
export function mergeLogStreams(texts: string[]): { entries: MergedEntry[]; total: number } {
  const queues = texts.map((text, i) => streamEntries(text, i));
  const heads = queues.map(() => 0);
  const out: MergedEntry[] = [];
  for (;;) {
    // Untimed heads go out first, in stream order: they belong right after
    // whatever their own file emitted last.
    let progressed = true;
    while (progressed) {
      progressed = false;
      for (let s = 0; s < queues.length; s++) {
        while (heads[s]! < queues[s]!.length && queues[s]![heads[s]!]!.ts === null) {
          out.push(queues[s]![heads[s]!]!);
          heads[s]!++;
          progressed = true;
        }
      }
    }
    let best = -1;
    let bestTs = Infinity;
    for (let s = 0; s < queues.length; s++) {
      const e = queues[s]![heads[s]!];
      if (e && e.ts !== null && e.ts < bestTs) {
        best = s;
        bestTs = e.ts;
      }
    }
    if (best < 0) break;
    out.push(queues[best]![heads[best]!]!);
    heads[best]!++;
  }
  let n = 0;
  let total = 0;
  const entries = out.map((e) => ({
    ...e,
    lines: e.lines.map((l) => {
      if (!l.marker) total++;
      return { ...l, n: ++n };
    }),
  }));
  return { entries, total };
}
