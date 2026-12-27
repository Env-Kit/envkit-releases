import { afterEach, describe, expect, it, vi } from 'vitest';
import { DirtyForm, discardUnsavedEdits, hasUnsavedEdits, mayLeaveForms } from '../dirty-guard';

const noop = () => {};

describe('unsaved edits', () => {
  afterEach(discardUnsavedEdits);

  it('a form counts while it is dirty and mounted', () => {
    const form = new DirtyForm();
    form.show(false, 'a', noop);
    expect(hasUnsavedEdits()).toBe(false);
    form.show(true, 'ab', noop);
    expect(hasUnsavedEdits()).toBe(true);
    form.gone();
    expect(hasUnsavedEdits()).toBe(false);
  });

  it('text the engine stored is not asked about while the page still reads it back', () => {
    const form = new DirtyForm();
    form.show(true, 'note', noop);
    // The save is on its way: it can still fail.
    expect(hasUnsavedEdits()).toBe(true);
    form.stored('note');
    expect(hasUnsavedEdits()).toBe(false);
  });

  it('text typed while the save ran, or after it, counts', () => {
    const form = new DirtyForm();
    form.show(true, 'note', noop);
    form.show(true, 'note, and more', noop);
    form.stored('note');
    expect(hasUnsavedEdits()).toBe(true);
    form.stored('note, and more');
    form.show(true, 'note', noop);
    expect(hasUnsavedEdits()).toBe(true);
  });

  it('one stored form leaves another form alone, and Discard reaches only what is left', () => {
    const [a, b] = [new DirtyForm(), new DirtyForm()];
    const [dropA, dropB] = [vi.fn(), vi.fn()];
    a.show(true, 'a', dropA);
    b.show(true, 'b', dropB);
    a.stored('a');
    expect(hasUnsavedEdits()).toBe(true);
    discardUnsavedEdits();
    expect([dropA.mock.calls.length, dropB.mock.calls.length]).toEqual([0, 1]);
    expect(hasUnsavedEdits()).toBe(false);
  });

  it('a tab bar asks only when something is unsaved, and Discard resets a form that stays on the page', async () => {
    const t = ((key: string) => key) as never;
    const ask = vi.fn(async () => false);
    expect(await mayLeaveForms(ask, t)).toBe(true);
    expect(ask).not.toHaveBeenCalled();
    const drop = vi.fn();
    new DirtyForm().show(true, 'a', drop);
    expect(await mayLeaveForms(ask, t)).toBe(false);
    expect([hasUnsavedEdits(), drop.mock.calls.length]).toEqual([true, 0]);
    expect(await mayLeaveForms(async () => true, t)).toBe(true);
    expect([hasUnsavedEdits(), drop.mock.calls.length]).toEqual([false, 1]);
  });
});
