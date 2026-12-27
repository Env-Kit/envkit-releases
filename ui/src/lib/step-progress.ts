import { parseStepLine, stepStates } from '@shared/laravel-setup';

/**
 * A step checklist's overall progress: which step runs (1-based `current`), how many there are,
 * how many are done, and the percent the bar shows (done steps, plus half of the running one so
 * the bar moves when a long step starts).
 */
export function stepProgress(steps: string[], lines: string[], end: 'running' | 'done' | 'failed') {
  const states = stepStates(steps, lines, end);
  const done = steps.filter((s) => states[s] === 'done').length;
  const activeIdx = steps.findIndex((s) => states[s] === 'active' || states[s] === 'failed');
  const active = activeIdx >= 0 ? steps[activeIdx] : null;
  const total = steps.length;
  const current = end === 'done' ? total : activeIdx >= 0 ? activeIdx + 1 : Math.min(total, done + 1);
  const percent = total === 0 ? 0 : end === 'done' ? 100 : ((done + (active && end === 'running' ? 0.5 : 0)) / total) * 100;
  return { current, total, done, active, percent };
}

/** One line of the live output: the step it belongs to (null: no step tag) and its text. */
export interface LogLine {
  step: string | null;
  text: string;
}

/**
 * The progress lines as a log, keeping the last `max` non-empty ones, each with its step (a line
 * without a tag belongs to the step before it).
 */
export function stepLog(lines: string[], max = 400): LogLine[] {
  const out: LogLine[] = [];
  let step: string | null = null;
  for (const l of lines) {
    const p = parseStepLine(l);
    if (p.step) step = p.step;
    if (p.text.trim() === '') continue;
    out.push({ step, text: p.text });
  }
  return out.length > max ? out.slice(out.length - max) : out;
}
