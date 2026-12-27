import { readFileSync } from 'node:fs';
import path from 'node:path';
import { describe, expect, it } from 'vitest';

const src = (p: string) => readFileSync(path.resolve(__dirname, '../..', p), 'utf8');

describe('narrow windows', () => {
  it('keeps the "…" of a site card in the row of its buttons', () => {
    // Measured in Chrome: at 900 px the row is up to 271 px wide, six buttons need 292 px in English.
    expect(src('pages/Sites.tsx')).toContain('@max-[19rem]:gap-1 @max-[19rem]:[&_button[aria-label]]:w-8');
  });

  it('does not squeeze the "Read-only" chip of the file editor', () => {
    const css = src('styles/ssh.css');
    // `.ssh-follow` itself may shrink; in the editor's header it must not.
    expect(css).toMatch(/\.ssh-ed-head > \.ssh-follow \{ flex: none !important; \}/);
    expect(css).toContain('@container edhead (max-width: 520px)');
  });
});

describe('pages kept open', () => {
  it('Dumps reads the capture state again when the settings change elsewhere', () => {
    expect(src('pages/Dumps.tsx')).toMatch(/void refreshStatus\(\), \[refreshStatus, config\]/);
  });
});
