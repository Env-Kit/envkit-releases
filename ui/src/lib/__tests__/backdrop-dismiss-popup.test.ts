// Files → New connection: a click outside with a list open closed the list and the whole dialog.
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { isPopupOpen, trackPopup } from '../open-popups';
import { isChoiceKeyTarget, useBackdropDismiss } from '../use-backdrop-dismiss';

function setup(changed?: boolean) {
  const onDismiss = vi.fn();
  let hook!: ReturnType<typeof useBackdropDismiss>;
  const Probe = () => {
    hook = useBackdropDismiss(true, onDismiss, { changed });
    return null;
  };
  renderToStaticMarkup(createElement(Probe));
  const target = {};
  const e = { target, currentTarget: target } as never;
  return { onDismiss, hook, press: () => hook.backdropProps.onMouseDown(e), release: () => hook.backdropProps.onClick(e) };
}

describe('a click outside while a list is open', () => {
  it('closes only the list; the next one closes the untouched dialog', () => {
    const close = trackPopup();
    const { onDismiss, press, release } = setup();
    press();
    close(); // the list's own outside-press handler
    release();
    expect(onDismiss).not.toHaveBeenCalled();
    expect(isPopupOpen()).toBe(false);
    press();
    release();
    expect(onDismiss).toHaveBeenCalledTimes(1);
  });
});

describe('a form that says itself whether something typed would be lost', () => {
  beforeEach(() => vi.stubGlobal('document', { activeElement: null }));
  afterEach(() => vi.unstubAllGlobals());

  it('stays on a click outside and asks on Escape', () => {
    const { onDismiss, hook, press, release } = setup(true);
    press();
    release();
    hook.onEscape();
    expect(onDismiss).not.toHaveBeenCalled();
  });

  it('closes when only a choice was tried or the text was taken back', () => {
    const { onDismiss, hook, press, release } = setup(false);
    hook.panelProps.onChange({ target: { tagName: 'INPUT' } } as never);
    press();
    release();
    expect(onDismiss).toHaveBeenCalledTimes(1);
  });
});

it('counts an arrow key in a radio group as a change', () => {
  const radio = { closest: (s: string) => (s.includes('radio') ? {} : null) };
  const field = { closest: () => null };
  expect(isChoiceKeyTarget(radio, 'ArrowDown')).toBe(true);
  expect(isChoiceKeyTarget(field, 'ArrowDown')).toBe(false);
});
