import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';
import { applySquarePopoverRoot, trayCardCorners } from '../tray-card';

describe('trayCardCorners', () => {
  it('draws the card square where Windows does not round the popover window', () => {
    // envkit-releases #235: "Black corners in the new pop-up tray menu." (Windows 10 x64 LTSC)
    expect(trayCardCorners({ __envkitSquarePopover: true })).toBe('rounded-none');
  });

  it('keeps the rounded card elsewhere (Windows 11, macOS, Linux, classic)', () => {
    expect(trayCardCorners({})).toBe('rounded-2xl');
    expect(trayCardCorners({ __envkitSquarePopover: 'true' })).toBe('rounded-2xl');
  });
});

describe('applySquarePopoverRoot', () => {
  // envkit-releases #235 on 1.0.1: "Can't confirm that the bug fixed in 1.0.1." The card was square,
  // but #root kept its 10px rounded clip from globals.css and cut the corners black.
  const root = () => {
    const set = new Set<string>();
    return { set, classList: { toggle: (t: string, f?: boolean) => (f ? set.add(t) : set.delete(t), !!f) } };
  };

  it('squares #root where the card is square', () => {
    const r = root();
    applySquarePopoverRoot(r, { __envkitSquarePopover: true });
    expect(r.set.has('square-popover')).toBe(true);
  });

  it('leaves #root rounded elsewhere', () => {
    const r = root();
    applySquarePopoverRoot(r, {});
    expect(r.set.has('square-popover')).toBe(false);
  });

  it('globals.css squares #root for html.square-popover', () => {
    const css = readFileSync(resolve(__dirname, '../../globals.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '');
    const at = css.indexOf('html.square-popover #root');
    expect(at, 'html.square-popover #root rule').toBeGreaterThan(-1);
    expect(css.slice(at, css.indexOf('}', at))).toMatch(/border-radius:\s*0/);
  });
});
