// The browser draws an unticked checkbox or radio button white, on the dark theme too. `Checkbox`
// and `Radio` in primitives.tsx take care of that, so no page draws its own.
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join, relative } from 'node:path';
import { describe, expect, it } from 'vitest';

const SRC = join(__dirname, '..', '..', '..');

function sources(dir: string, out: string[] = []): string[] {
  for (const name of readdirSync(dir)) {
    const p = join(dir, name);
    if (statSync(p).isDirectory()) {
      if (name !== '__tests__' && name !== 'node_modules') sources(p, out);
    } else if (name.endsWith('.tsx')) out.push(p);
  }
  return out;
}

describe('checkboxes and radio buttons', () => {
  it('come from primitives.tsx on every page', () => {
    const own = sources(SRC)
      .filter((p) => /type=(?:["']|\{["'])(?:checkbox|radio)/.test(readFileSync(p, 'utf8')))
      .map((p) => relative(SRC, p).replaceAll('\\', '/'));
    expect(own).toEqual(['components/ui/primitives.tsx']);
  });

  it('are not white while unticked on the dark theme', () => {
    const text = readFileSync(join(SRC, 'components/ui/primitives.tsx'), 'utf8');
    for (const type of ['checkbox', 'radio']) {
      expect(text).toMatch(new RegExp(`<input\\s+type="${type}"\\s+className=\\{cn\\([^)]*DARK_UNTICKED`));
    }
    expect(text).toMatch(/DARK_UNTICKED =\s+'[^']*dark:not-checked:not-indeterminate:bg-background/);
  });
});
