// The split menu's shortcut hints (⌘D, ⇧⌘D) were black on the dark menu (1.0.12-test.6, Mac):
// OverflowMenu drew them with `text-muted`, which is the MUTED SURFACE colour (--muted), not the
// muted text colour (`text-text-muted`). No renderer file may use the surface token as text.
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';

const SRC = join(__dirname, '..', '..', '..');

function sources(dir: string, out: string[] = []): string[] {
  for (const name of readdirSync(dir)) {
    const p = join(dir, name);
    if (statSync(p).isDirectory()) {
      if (name !== '__tests__' && name !== 'node_modules') sources(p, out);
    } else if (/\.tsx?$/.test(name)) out.push(p);
  }
  return out;
}

describe('menu text colours', () => {
  it('never uses the muted surface colour (text-muted) for text', () => {
    const bad = sources(SRC).filter((p) => /(?<![\w-])text-muted(?![\w-])/.test(readFileSync(p, 'utf8')));
    expect(bad).toEqual([]);
  });

  it('draws OverflowMenu shortcuts and hints in the muted text colour', () => {
    const menu = readFileSync(join(SRC, 'components', 'ui', 'OverflowMenu.tsx'), 'utf8');
    expect(menu).toContain('{item.shortcut}');
    expect(menu).toMatch(/<kbd className=\{cn\('[^']*text-text-muted/);
    expect(menu).toContain('text-xs text-text-muted">{item.hint}');
  });
});
