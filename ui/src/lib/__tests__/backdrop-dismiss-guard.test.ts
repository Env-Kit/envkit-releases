import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { useBackdropDismiss } from '../use-backdrop-dismiss';

/**
 * #185: changing the adapter in "Share on local network" and clicking the X
 * asked "Discard changes?", though that panel saves nothing. The hook's handlers
 * are real here: they're taken from one server render and called directly.
 */
function setup(guardChanges?: boolean) {
  const onDismiss = vi.fn();
  let hook!: ReturnType<typeof useBackdropDismiss>;
  const Probe = () => {
    hook = useBackdropDismiss(true, onDismiss, guardChanges === undefined ? undefined : { guardChanges });
    return null;
  };
  renderToStaticMarkup(createElement(Probe));
  return { onDismiss, hook };
}

const SELECT = { tagName: 'SELECT' };

function backdropClick(hook: ReturnType<typeof useBackdropDismiss>) {
  const target = {};
  const e = { target, currentTarget: target } as never;
  hook.backdropProps.onMouseDown(e);
  hook.backdropProps.onClick(e);
}

describe('useBackdropDismiss guardChanges', () => {
  beforeEach(() => {
    // onEscape remembers the focused element before it asks.
    vi.stubGlobal('document', { activeElement: null });
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it('closes at once after a field changed when the dialog holds nothing to lose', () => {
    const { hook, onDismiss } = setup(false);
    hook.panelProps.onChange({ target: SELECT } as never);
    hook.onEscape();
    expect(onDismiss).toHaveBeenCalledTimes(1);
  });

  it('lets a backdrop click close it too', () => {
    const { hook, onDismiss } = setup(false);
    hook.panelProps.onChange({ target: SELECT } as never);
    backdropClick(hook);
    expect(onDismiss).toHaveBeenCalledTimes(1);
  });

  it('still protects an edited form by default', () => {
    const { hook, onDismiss } = setup();
    hook.panelProps.onChange({ target: SELECT } as never);
    hook.onEscape();
    backdropClick(hook);
    expect(onDismiss).not.toHaveBeenCalled();
  });
});
