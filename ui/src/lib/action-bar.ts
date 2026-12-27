/**
 * Collapse plan for an action bar that must stay on ONE line.
 *
 * Pure (no DOM): the component renders step 0 (every action with its label),
 * and while the row still overflows it advances one step and re-measures. Each
 * step collapses one more action, lowest priority first:
 *
 *   1. label → icon-only (with a tooltip), for every action that has an icon;
 *   2. icon-only → the "⋯" overflow menu, for every action that can run from a
 *      menu (custom-rendered actions without `onSelect` cannot).
 *
 * Ties in priority collapse from the END of the row first, so the row shrinks
 * from its trailing edge and the leading actions keep their labels longest.
 */

export type ActionMode = 'full' | 'icon' | 'menu';

export interface CollapsibleAction {
  id: string;
  /** Higher stays expanded longer. Default 0. */
  priority?: number;
  /** Can show icon-only. */
  hasIcon: boolean;
  /** Can move into the overflow menu. */
  menuable: boolean;
}

export interface CollapseStep {
  id: string;
  mode: Exclude<ActionMode, 'full'>;
}

export function collapseSteps(actions: readonly CollapsibleAction[]): CollapseStep[] {
  const order = actions
    .map((a, index) => ({ a, index }))
    .sort((x, y) => (x.a.priority ?? 0) - (y.a.priority ?? 0) || y.index - x.index)
    .map(({ a }) => a);
  return [
    ...order.filter((a) => a.hasIcon).map((a) => ({ id: a.id, mode: 'icon' as const })),
    ...order.filter((a) => a.menuable).map((a) => ({ id: a.id, mode: 'menu' as const })),
  ];
}

/** The mode of every action after applying the first `step` collapse steps. */
export function modesAtStep(
  actions: readonly CollapsibleAction[],
  steps: readonly CollapseStep[],
  step: number,
): Record<string, ActionMode> {
  const modes: Record<string, ActionMode> = {};
  for (const a of actions) modes[a.id] = 'full';
  for (const s of steps.slice(0, Math.max(0, step))) modes[s.id] = s.mode;
  return modes;
}
