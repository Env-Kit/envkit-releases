// A dialog's motion is decided on its first render. With the OS "reduce motion" setting on (Windows
// with animations off), the side drawer used to start sliding in from off-screen, then switch to
// the fade on the next render, which dropped `x` from the target: the scrim showed and the drawer
// stayed off-screen (1.0.12-test.5, Files → "+").
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { afterEach, describe, expect, it } from 'vitest';
import { useDialogMotion } from '@/lib/use-dialog-motion';
import { readReducedMotion } from '@/lib/use-prefers-reduced-motion';

const g = globalThis as unknown as { window?: unknown; document?: unknown };
const saved = { window: g.window, document: g.document };
function fakeDom(reduce: boolean, classes: string[] = []) {
  g.window = { matchMedia: () => ({ matches: reduce, addEventListener() {}, removeEventListener() {} }) };
  g.document = { documentElement: { dir: 'ltr', classList: { contains: (c: string) => classes.includes(c) } }, createElement: () => ({ getContext: () => null }) };
}
afterEach(() => {
  g.window = saved.window;
  g.document = saved.document;
});

function firstRender(side: boolean) {
  let got: ReturnType<typeof useDialogMotion> | null = null;
  const Probe = () => {
    got = useDialogMotion(side);
    return null;
  };
  renderToStaticMarkup(createElement(Probe));
  return got!;
}

describe('dialog motion on the first render', () => {
  it('reads reduced motion at once (OS setting or Reduce visual effects)', () => {
    fakeDom(true);
    expect(readReducedMotion()).toBe(true);
    fakeDom(false, ['reduce-effects']);
    expect(readReducedMotion()).toBe(true);
    fakeDom(false);
    expect(readReducedMotion()).toBe(false);
  });

  it('a side drawer with reduced motion fades from the first render and never starts off-screen', () => {
    fakeDom(true);
    const m = firstRender(true);
    expect(m.panel.initial).not.toHaveProperty('x');
    // Whatever ran before, it settles on screen.
    expect(m.panel.animate).toMatchObject({ x: 0 });
  });

  it('a side drawer without reduced motion still slides in', () => {
    fakeDom(false);
    const m = firstRender(true);
    expect(m.panel.initial).toEqual({ x: '100%' });
    expect(m.panel.animate).toEqual({ x: 0 });
  });
});
