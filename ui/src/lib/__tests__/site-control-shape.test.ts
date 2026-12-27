import fs from 'fs';
import path from 'path';
import { describe, expect, it } from 'vitest';

/** What can be pressed on a site card or in the site header has a small
 *  button's shape; the full pill is for badges. They sat right above the card's square buttons. */
const read = (rel: string) => fs.readFileSync(path.join(__dirname, '..', '..', rel), 'utf8');

describe('site controls have the shape of a small button', () => {
  it.each(['components/SiteUsagePill.tsx', 'components/SiteDevControl.tsx'])('%s', (file) => {
    const box = read(file).match(/'inline-flex h-\d[^']*\bborder\b[^']*'/)?.[0] ?? '';
    expect(box).toMatch(/\bh-8\b/);
    expect(box).toMatch(/\brounded-md\b/);
    expect(box).not.toContain('rounded-full');
  });

  it('Wake and the repository link are plain small Buttons', () => {
    expect(read('components/SiteUsagePill.tsx')).not.toContain('h-7');
    expect(read('pages/site-detail/GitStatusBadge.tsx')).not.toMatch(/<button|rounded-full/);
  });
});
