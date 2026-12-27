import { describe, expect, it } from 'vitest';

import { stepLog, stepProgress } from '../step-progress';

const steps = ['tools', 'rust', 'build', 'site'];

describe('stepProgress', () => {
  it('counts the running step as half done', () => {
    const p = stepProgress(steps, ['[step:tools] ok', '[step:rust] Rust 1.99', '[step:build] Compiling'], 'running');
    expect(p).toMatchObject({ current: 3, total: 4, done: 2, active: 'build' });
    expect(p.percent).toBeCloseTo(62.5);
  });

  it('is step 1 before any line and full when done', () => {
    expect(stepProgress(steps, [], 'running')).toMatchObject({ current: 1, done: 0, percent: 0 });
    expect(stepProgress(steps, [], 'done')).toMatchObject({ current: 4, done: 4, percent: 100 });
  });

  it('names the failed step', () => {
    const p = stepProgress(steps, ['[step:tools] ok', '[step:rust] boom'], 'failed');
    expect(p).toMatchObject({ current: 2, active: 'rust', done: 1 });
  });
});

describe('stepLog', () => {
  it('tags each line with its step and drops blanks', () => {
    expect(stepLog(['[step:build] Compiling a', 'warning: x', '[step:build] ', '[step:site] up'])).toEqual([
      { step: 'build', text: 'Compiling a' },
      { step: 'build', text: 'warning: x' },
      { step: 'site', text: 'up' },
    ]);
  });

  it('keeps the last lines only', () => {
    const lines = Array.from({ length: 10 }, (_, i) => `[step:build] ${i}`);
    expect(stepLog(lines, 3).map((l) => l.text)).toEqual(['7', '8', '9']);
  });
});
