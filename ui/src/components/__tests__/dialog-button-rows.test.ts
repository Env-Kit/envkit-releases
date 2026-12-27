import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join, relative } from 'node:path';
import { describe, expect, it } from 'vitest';

// envkit-releases #222 ("Some buttons are outside the modal window frame. For example, when
// attempting to switch between MariaDB versions") and #223 (longer Russian labels): a dialog's
// body clips sideways (Modal: overflow-x-hidden), so a right-aligned row of buttons that cannot
// wrap loses a button off the edge as soon as the labels get long. ConfirmModal was fixed for
// #222; every other dialog button row has to wrap too.

const SRC = join(__dirname, '..', '..');
const ROW = /className="((?:mt-\d+ )?flex (?:items-center )?justify-end gap-[23](?: border-t[^"]*)?)"/g;

function tsxFiles(dir: string): string[] {
  const out: string[] = [];
  for (const name of readdirSync(dir)) {
    const p = join(dir, name);
    if (statSync(p).isDirectory()) {
      if (name !== '__tests__' && name !== 'node_modules') out.push(...tsxFiles(p));
    } else if (name.endsWith('.tsx')) {
      out.push(p);
    }
  }
  return out;
}

describe('dialog button rows', () => {
  it('wrap instead of pushing a button out of the dialog', () => {
    const bad: string[] = [];
    for (const f of tsxFiles(SRC)) {
      for (const m of readFileSync(f, 'utf8').matchAll(ROW)) bad.push(`${relative(SRC, f)}: ${m[1]}`);
    }
    expect(bad).toEqual([]);
  });
});
