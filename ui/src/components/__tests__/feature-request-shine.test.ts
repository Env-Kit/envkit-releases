import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';

// The top-bar "Request a
// feature" shimmer ran every 6 s forever; later it played once. It is gone now
// (no decorative motion in the shell), and must not come back on a timer.
describe('Request a feature button', () => {
  const src = readFileSync(join(__dirname, '../FeatureRequest.tsx'), 'utf8');
  it('has no shimmer', () => {
    expect(src).not.toMatch(/feature-shine/);
  });
  it('never animates on a timer', () => {
    expect(src).not.toMatch(/setInterval\s*\(/);
  });
});
