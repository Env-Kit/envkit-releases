/**
 * Shared types for the Debug window — the Herd-style stream that intercepts
 * dump()/dd(), SQL queries (with N+1 / slow-query flags), mail, rendered views,
 * dispatched events, queued jobs, and outgoing HTTP from a served PHP site
 * (Laravel or Symfony). Events are produced by the in-project EnvKit collector
 * and ingested over a localhost HTTP endpoint, then buffered per site + per git
 * worktree branch.
 */

/** The kinds of signal the debug window captures. */
export type DebugEventType =
  | 'dump'
  | 'query'
  | 'mail'
  | 'view'
  | 'cache'
  | 'event'
  | 'job'
  | 'http';

/** Analysis flags applied to a captured event (currently query-only). */
export type DebugFlag = 'n+1' | 'slow';

/** A single captured signal, as stored in the hub and streamed to the UI. */
export interface DebugEvent {
  /** Monotonic id assigned by the hub. */
  id: number;
  /** Epoch ms when the hub received it. */
  ts: number;
  type: DebugEventType;
  /** EnvKit site name this belongs to. */
  site: string;
  /** Git branch (or short sha) the site was on when captured; '' if not a repo. */
  branch: string;
  /** Short one-line summary for the row header. */
  label: string;
  /** Pre-rendered HTML body (dumps use the app's own VarDumper HtmlDumper). */
  html?: string;
  /** Structured payload (queries, mail, http, …) for non-dump signals. */
  data?: Record<string, unknown>;
  /** Duration in ms (queries, http). */
  durationMs?: number;
  /** N+1 / slow markers. */
  flags?: DebugFlag[];
  /** Source file/line where the signal originated, when known. */
  source?: { file: string; line: number };
  /** Per-request correlation id from the collector (groups a single request). */
  requestId?: string;
  /** Request line ("GET /orders/42") for the group header; absent for CLI workers. */
  request?: string;
  /** True when produced by a queue worker (CLI) rather than an HTTP request. */
  worker?: boolean;
}
