import { describe, expect, it } from 'vitest';
import { collapseSteps, modesAtStep, type CollapsibleAction } from '../action-bar';

const act = (id: string, priority?: number, extra: Partial<CollapsibleAction> = {}): CollapsibleAction => ({
  id,
  priority,
  hasIcon: true,
  menuable: true,
  ...extra,
});

describe('collapseSteps', () => {
  it('turns every action icon-only before moving any into the menu', () => {
    const steps = collapseSteps([act('a', 2), act('b', 1)]);
    expect(steps).toEqual([
      { id: 'b', mode: 'icon' },
      { id: 'a', mode: 'icon' },
      { id: 'b', mode: 'menu' },
      { id: 'a', mode: 'menu' },
    ]);
  });

  it('collapses equal priorities from the end of the row first', () => {
    const steps = collapseSteps([act('first'), act('middle'), act('last')]);
    expect(steps.slice(0, 3).map((s) => s.id)).toEqual(['last', 'middle', 'first']);
  });

  it('never makes an icon-less action icon-only, and keeps custom actions out of the menu', () => {
    const steps = collapseSteps([act('text', 0, { hasIcon: false }), act('custom', 0, { menuable: false })]);
    expect(steps).toEqual([
      { id: 'custom', mode: 'icon' },
      { id: 'text', mode: 'menu' },
    ]);
  });
});

describe('modesAtStep', () => {
  const actions = [act('open', 10), act('copy', 1)];
  const steps = collapseSteps(actions);

  it('starts with every label shown', () => {
    expect(modesAtStep(actions, steps, 0)).toEqual({ open: 'full', copy: 'full' });
  });

  it('applies the steps in order, the later mode winning', () => {
    expect(modesAtStep(actions, steps, 1)).toEqual({ open: 'full', copy: 'icon' });
    expect(modesAtStep(actions, steps, 3)).toEqual({ open: 'icon', copy: 'menu' });
  });
});
