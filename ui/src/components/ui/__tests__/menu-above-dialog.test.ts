// The ⋯ button of a server's port forwarding seemed dead, so a
// forwarding could not be edited or deleted.
// The menu did open, but at --z-dropdown (150), behind the dialog it was opened from (--z-modal, 200).
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { MENU_Z_INDEX } from '../menu';

const SRC = join(__dirname, '..', '..', '..');
const read = (...p: string[]) => readFileSync(join(SRC, ...p), 'utf8');
const css = read('globals.css');
const token = (name: string) => Number(new RegExp(`--z-${name}:\\s*(\\d+);`).exec(css)?.[1]);

/** The number MENU_Z_INDEX comes to with the tokens in globals.css. */
function menuLayer(): number {
  const m = /^calc\(var\(--z-([a-z]+)\) \+ (\d+)\)$/.exec(MENU_Z_INDEX);
  if (!m) throw new Error(`unexpected MENU_Z_INDEX: ${MENU_Z_INDEX}`);
  return token(m[1]) + Number(m[2]);
}

describe('action menus opened inside a dialog', () => {
  it('stack above the dialog and below toasts', () => {
    expect(menuLayer()).toBeGreaterThan(token('modal'));
    expect(menuLayer()).toBeLessThan(token('toast'));
  });

  it.each(['OverflowMenu.tsx', 'ContextMenu.tsx'])('%s uses that layer', (file) => {
    const src = read('components', 'ui', file);
    expect(src).toContain('zIndex: MENU_Z_INDEX');
    expect(src).not.toContain('--z-dropdown');
  });
});
