import { describe, expect, it } from 'vitest';
import {
  escapeAction,
  isChoiceClickTarget,
  isChoiceKeyTarget,
  isFormFieldTarget,
  shouldDismissOnBackdrop,
} from '../use-backdrop-dismiss';

// Feature request: Escape on a dialog with typed content silently wiped it.
// An edited dialog asks "Discard changes?" first; an untouched one still closes.
describe('escapeAction', () => {
  it('closes an untouched dialog at once', () => {
    expect(escapeAction({ dirty: false, confirming: false })).toBe('close');
  });

  it('asks before closing a dialog whose fields changed', () => {
    expect(escapeAction({ dirty: true, confirming: false })).toBe('confirm');
  });

  it('answers "Keep editing" when pressed again while the question shows', () => {
    expect(escapeAction({ dirty: true, confirming: true })).toBe('keep');
  });
});

// "When Typing If there is any misclick outside the content
// goes wiped and the menu closed." A backdrop click must not close a dialog
// whose fields changed since it opened.
describe('shouldDismissOnBackdrop', () => {
  const clean = { dirty: false, pressStartedOnBackdrop: true, clickOnBackdrop: true };

  it('closes an untouched dialog on a plain backdrop click', () => {
    expect(shouldDismissOnBackdrop(clean)).toBe(true);
  });

  it('keeps a dialog open once a field was changed', () => {
    expect(shouldDismissOnBackdrop({ ...clean, dirty: true })).toBe(false);
  });

  it('ignores a text-selection drag that started in the panel and ended on the backdrop', () => {
    expect(shouldDismissOnBackdrop({ ...clean, pressStartedOnBackdrop: false })).toBe(false);
  });

  it('ignores a click whose target is inside the panel', () => {
    expect(shouldDismissOnBackdrop({ ...clean, clickOnBackdrop: false })).toBe(false);
  });
});

describe('isFormFieldTarget', () => {
  it.each(['INPUT', 'TEXTAREA', 'SELECT', 'input'])('counts a %s as a field', (tagName) => {
    expect(isFormFieldTarget({ tagName })).toBe(true);
  });

  it('counts a contenteditable element (CodeMirror editors) as a field', () => {
    expect(isFormFieldTarget({ tagName: 'DIV', isContentEditable: true })).toBe(true);
  });

  it.each([{ tagName: 'BUTTON' }, { tagName: 'DIV' }, null, undefined, 'INPUT'])(
    'does not count %o',
    (target) => {
      expect(isFormFieldTarget(target)).toBe(false);
    },
  );
});

/** A fake element that answers `closest` for the selectors it "is inside". */
function inside(...attrs: string[]) {
  return {
    tagName: 'SVG',
    closest: (selector: string) => (selector.split(',').some((s) => attrs.includes(s)) ? {} : null),
  };
}

// Picking a starter kit, a framework card, a rating star or a Dropdown option
// fires no input/change event, so it has to count as an edit too.
describe('isChoiceClickTarget', () => {
  it.each(['[role="radio"]', '[role="option"]', '[role="switch"]', '[role="checkbox"]'])(
    'counts a click inside %s',
    (attr) => {
      expect(isChoiceClickTarget(inside(attr))).toBe(true);
    },
  );

  it('does not count a plain button (Cancel), a tab or a reveal toggle', () => {
    expect(isChoiceClickTarget(inside())).toBe(false);
    expect(isChoiceClickTarget(inside('[role="tab"]'))).toBe(false);
    expect(isChoiceClickTarget({ tagName: 'BUTTON' })).toBe(false);
    expect(isChoiceClickTarget(null)).toBe(false);
  });

  it('does not count a choice marked as no loss (which way to share)', () => {
    const card = inside('[role="radio"]', '[data-choice-no-loss]');
    expect(isChoiceClickTarget(card)).toBe(false);
    for (const key of [' ', 'Enter', 'ArrowRight']) expect(isChoiceKeyTarget(card, key)).toBe(false);
  });
});

describe('isChoiceKeyTarget', () => {
  const openTrigger = inside('[aria-haspopup="listbox"][aria-expanded="true"]');

  it('counts Enter/Space on an open Dropdown trigger (a keyboard pick)', () => {
    expect(isChoiceKeyTarget(openTrigger, 'Enter')).toBe(true);
    expect(isChoiceKeyTarget(openTrigger, ' ')).toBe(true);
  });

  it('counts Space on a radio card', () => {
    expect(isChoiceKeyTarget(inside('[role="radio"]'), ' ')).toBe(true);
  });

  it('ignores navigation keys and Enter on a closed trigger or plain button', () => {
    expect(isChoiceKeyTarget(openTrigger, 'ArrowDown')).toBe(false);
    expect(isChoiceKeyTarget(inside('[aria-haspopup="listbox"][aria-expanded="false"]'), 'Enter')).toBe(false);
    expect(isChoiceKeyTarget(inside(), 'Enter')).toBe(false);
  });
});
