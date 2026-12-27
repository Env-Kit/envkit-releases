import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';

/**
 * React error #310 ("Rendered more hooks than during the previous render"): ServiceDetail
 * returns early while `svc` is undefined (status not loaded yet), so every hook must be
 * called above that first early return.
 */
describe('ServiceDetail hook order', () => {
  it('calls no hook after the first early return of the component', () => {
    const src = readFileSync(join(__dirname, '../ServiceDetail.tsx'), 'utf8');
    const start = src.indexOf('export function ServiceDetail()');
    expect(start).toBeGreaterThan(-1);
    const body = src.slice(start);
    // The component body's own statements are indented exactly two spaces.
    const early = /^ {2}if \(.*\) return\b.*$/m.exec(body);
    expect(early).not.toBeNull();
    const after = body.slice(early!.index + early![0].length);
    const hooks = [...after.matchAll(/^ {2}(?:const|let)?[^\n]*?\b(use[A-Z]\w*)\(/gm)].map((m) => m[1]);
    expect(hooks).toEqual([]);
  });
});
