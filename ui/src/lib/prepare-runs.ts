import { useEffect, useRef, useSyncExternalStore } from 'react';

import { envkit } from '@/lib/envkit';

/**
 * A site's Prepare run (Laravel, Laravel for Rust, Laravel for Go), kept outside the component:
 * the engine goes on when the user opens another tab or page, so coming back must show that run,
 * its steps and its output, not the plan with a second Run button.
 */
export interface PrepareRun {
  phase: 'plan' | 'running' | 'failed' | 'done';
  /** The step list as it was planned: a plan read during the run no longer has the done steps. */
  steps: string[];
  lines: string[];
  error: string | null;
}

export type ProgressSource = (cb: (p: { name: string; message: string }) => void) => () => void;

export const NO_RUN: PrepareRun = { phase: 'plan', steps: [], lines: [], error: null };

export class PrepareRuns {
  private runs = new Map<string, PrepareRun>();
  private work = new Map<string, () => Promise<unknown>>();
  private listeners = new Set<() => void>();

  constructor(private readonly onProgress: ProgressSource) {}

  subscribe = (cb: () => void): (() => void) => {
    this.listeners.add(cb);
    return () => this.listeners.delete(cb);
  };

  get = (key: string): PrepareRun => this.runs.get(key) ?? NO_RUN;

  /** `<kind>:<site>`; a site name has no colon. */
  private site = (key: string): string => key.slice(key.indexOf(':') + 1);

  private set(key: string, run: PrepareRun | null): void {
    if (run) this.runs.set(key, run);
    else this.runs.delete(key);
    for (const l of this.listeners) l();
  }

  /** Starts `work` as the site's run. A site that is already being prepared keeps its run. */
  async start(key: string, steps: string[], work: () => Promise<unknown>): Promise<void> {
    if (this.get(key).phase === 'running') return;
    this.work.set(key, work);
    // False once the site was removed (forgetSite): what still arrives belongs to no run.
    const mine = () => this.work.get(key) === work;
    this.set(key, { phase: 'running', steps, lines: [], error: null });
    const off = this.onProgress((p) => {
      // Every site's create and prepare lines come on this one channel.
      if (p.name !== this.site(key) || !mine()) return;
      const run = this.get(key);
      this.set(key, { ...run, lines: [...run.lines, p.message] });
    });
    try {
      await work();
      if (mine()) this.set(key, { ...this.get(key), phase: 'done' });
    } catch (e) {
      if (mine()) this.set(key, { ...this.get(key), phase: 'failed', error: e instanceof Error ? e.message : String(e) });
    } finally {
      off();
    }
  }

  /**
   * Runs a failed Prepare again with the answers it was started with: after a visit to another tab
   * the section's own checkboxes are back at their defaults (migrate, .env changes).
   */
  async retry(key: string): Promise<void> {
    const work = this.work.get(key);
    const run = this.get(key);
    if (work && run.phase === 'failed') await this.start(key, run.steps, work);
  }

  /** Forgets a finished run (its result was seen); a running one stays. */
  dismiss(key: string): void {
    const { phase } = this.get(key);
    if (phase !== 'done' && phase !== 'failed') return;
    this.work.delete(key);
    this.set(key, null);
  }

  /** The site is gone: so are its runs, a running one too. */
  forgetSite(name: string): void {
    for (const key of [...this.runs.keys()]) {
      if (this.site(key) !== name) continue;
      this.work.delete(key);
      this.set(key, null);
    }
  }
}

const runs = new PrepareRuns((cb) => envkit.site.onCreateProgress(cb));

/** Called by the store for a site that left the list. */
export const forgetPrepareRuns = (site: string): void => runs.forgetSite(site);

/** The run of `key`; `onDone` is called when it finishes while this component is on screen. */
export function usePrepareRun(key: string, onDone?: () => void) {
  const run = useSyncExternalStore(runs.subscribe, () => runs.get(key));
  const done = useRef(onDone);
  useEffect(() => {
    done.current = onDone;
  });
  const last = useRef(run.phase);
  useEffect(() => {
    if (last.current === 'running' && run.phase === 'done') done.current?.();
    last.current = run.phase;
  }, [run.phase]);
  // A result that was on screen is not shown again on the next visit.
  useEffect(() => () => runs.dismiss(key), [key]);
  return {
    run,
    start: (steps: string[], work: () => Promise<unknown>) => runs.start(key, steps, work),
    retry: () => runs.retry(key),
    dismiss: () => runs.dismiss(key),
  };
}
